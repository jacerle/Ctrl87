//! RAM probe: a USB console that the mask ROM's loader runs from SRAM (`tools/xloader.py run`), for Sagitta boards
//! without a verified way back, such as the 2.4 GHz dongle. Nothing here touches the SPI flash, the PMU or any pin
//! other than the USB pads, and the console leaves out the commands that would (`App::KEYBOARD_IMAGE`). The eFuse is
//! only read. `radio` (0.2) switches the radio clock on and sets up and calibrates the RF blocks (src/radio.rs).
//! A power loss (unplugging the bus-powered dongle) ends it and the firmware in flash boots again.
//!
//! Start-up: record the USB-related registers as the ROM left them (`info` shows them), soft-disconnect from the
//! host, then one full-speed USB session with the CDC console only. The clocks stay as the ROM set them.
//! `reboot` and `loader` reset the chip; the boot mode that brought the ROM into the loader (3) is still set, so both
//! lead back into the loader.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::{USB_ENDPOINTS, outln, radio, rt, soc, usb};
use embassy_futures::block_on;
use embassy_futures::join::join4;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::{Builder, Config as UsbConfig};
use embassy_usb_synopsys_otg::StateStorage;

const VERSION: &str = "RAM probe 0.2";

static OTG_STATE: StateStorage<USB_ENDPOINTS> = StateStorage::new();

/// Registers read before the probe changes anything, with the values the ROM left.
const BEFORE: [(&str, usize); 12] = [
    ("boot mode b0700008", soc::BOOT_MODE),
    ("sys pad b0700010", soc::SYS_BASE + 0x10),
    ("clk usb b06000c4", soc::CLOCK_BASE + 0xC4),
    ("pinmux 22 b0910058", 0xB091_0058),
    ("pinmux 23 b091005c", 0xB091_005C),
    ("usb phy b220000c", 0xB220_000C),
    ("usb wrapper b2100004", 0xB210_0004),
    ("gahbcfg b2000008", soc::USB_OTG + 0x08),
    ("gusbcfg b200000c", soc::USB_OTG + 0x0C),
    ("gccfg b2000038", soc::USB_OTG + 0x38),
    ("dcfg b2000800", soc::USB_OTG + 0x800),
    ("dctl b2000804", soc::USB_OTG + 0x804),
];
static BEFORE_VALUES: [AtomicU32; BEFORE.len()] = [const { AtomicU32::new(0) }; BEFORE.len()];

struct Probe;

/// For the emulator (`tools/emu-firmware.py --poke`): writing 2 or 4 here runs the radio set-up and the synthesizer
/// calibration at that rate from the polling loop, without a host; the probe answers with 0x80.
#[unsafe(no_mangle)]
static RADIO_SELFTEST: AtomicU8 = AtomicU8::new(0);

fn radio_calibrate(rate: u32) -> radio::SynthCal {
    radio::clock_on();
    radio::early_setup();
    radio::init_and_calibrate(rate)
}

async fn radio_command(arg: Option<&str>) {
    let rate = match arg {
        Some("cal") => 2,
        Some("cal4") => 4,
        Some("off") => {
            radio::clock_off();
            outln!("radio clock off (b06000c0 = 0xff, b0600104 = 0)");
            return;
        }
        Some("regs") => {
            outln!("clk b06000c0 {:#010x} b0600104 {:#010x}; aon b07100cc {:#010x}", soc::read(0xB060_00C0),
                soc::read(0xB060_0104), soc::read(0xB071_00CC));
            for (base, len) in [(0xA020_0000, 0x1A0), (0xA020_8000, 0x20), (0xB403_0000, 0x140), (0xB404_0000, 0x2A0),
                (0xB406_0000, 0x60)]
            {
                outln!("-- {base:#010x}");
                console::hexdump(base, len).await;
            }
            return;
        }
        _ => {
            outln!("usage: radio cal|cal4|off|regs");
            return;
        }
    };
    let t0 = rt::mtime();
    let cal = radio_calibrate(rate);
    let us = (rt::mtime() - t0) / (rt::mtime_hz() as u64 / 1_000_000).max(1);
    outln!(
        "radio: clock on, set-up for {rate} Mbit/s, synthesizer calibrated in {us} us: {} timeouts, {} repeats, {} given up",
        cal.timeouts,
        cal.repeats,
        cal.given_up
    );
    for (i, row) in cal.table.chunks(16).enumerate() {
        let mut l = Line::new();
        let _ = write!(l, "  ch {:2}:", i * 16);
        for v in row {
            let _ = write!(l, " {v:3}");
        }
        console::out_line(&l).await;
    }
}

impl App for Probe {
    const KEYBOARD_IMAGE: bool = false;

    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        outln!("probe: started by the ROM loader's stage 1; registers as the ROM left them:");
        for ((name, _), value) in BEFORE.iter().zip(&BEFORE_VALUES) {
            outln!("  {name}: {:#010x}", value.load(Ordering::Relaxed));
        }
    }

    async fn command(&self, cmd: &str, arg: Option<&str>) -> bool {
        if cmd != "radio" {
            return false;
        }
        radio_command(arg).await;
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  radio cal|cal4   radio clock on, RF set-up for 2 or 4 Mbit/s, synthesizer calibration of channels 0-80\r\n\
  radio off        radio clock off\r\n\
  radio regs       radio clock and register blocks (read only)\r\n"
    }
}

fn run_session() -> Request {
    let mut ep_out_buffer = [0u8; 256];
    // Full speed: high speed needs the AHB clock at 30 MHz or more, and the probe keeps the ROM's clocks.
    let driver = usb::Driver::new(&OTG_STATE, &mut ep_out_buffer, false);
    let mut config = UsbConfig::new(0x1209, 0x0001);
    config.manufacturer = Some("ctrl87 open firmware");
    config.product = Some("Sagitta RAM probe (test)");
    config.serial_number = Some("probe");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 64];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut cdc_state = cdc_acm::State::new();
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    let cdc = CdcAcmClass::new(&mut builder, &mut cdc_state, 64);
    let mut device = builder.build();

    let count_loops = async {
        loop {
            console::LOOPS.fetch_add(1, Ordering::Relaxed);
            let rate = RADIO_SELFTEST.load(Ordering::Relaxed);
            if rate == 2 || rate == 4 {
                let cal = radio_calibrate(rate as u32);
                let mut l = Line::new();
                let _ = write!(l, "radio selftest: {} timeouts, {} repeats, {} given up", cal.timeouts, cal.repeats,
                    cal.given_up);
                console::log_line(&l);
                RADIO_SELFTEST.store(0x80, Ordering::Relaxed);
            }
            yield_now().await;
        }
    };
    let session = join4(device.run(), console::serve(cdc, &Probe), usb::poll_interrupts(&OTG_STATE), count_loops);
    match block_on(select(session, console::wait_request())) {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    for ((_, addr), value) in BEFORE.iter().zip(&BEFORE_VALUES) {
        value.store(soc::read(*addr), Ordering::Relaxed);
    }
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: started from the ROM loader");
    console::log_line(&l);

    // The ROM's loader is still attached to the host as a700:0002: let the host see it leave.
    soc::usb_disconnect();
    loop {
        let request = run_session();
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            Request::FullSpeed | Request::None => {}
        }
    }
}
