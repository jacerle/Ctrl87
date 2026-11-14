//! RAM probe: a USB console that the mask ROM's loader runs from SRAM (`tools/xloader.py run`), for Sagitta boards
//! without a verified way back, such as the 2.4 GHz dongle. Nothing here touches the SPI flash, the eFuse, the
//! PMU or any pin other than the USB pads, and the console leaves out the commands that would (`App::KEYBOARD_IMAGE`).
//! A power loss (unplugging the bus-powered dongle) ends it and the firmware in flash boots again.
//!
//! Start-up: record the USB-related registers as the ROM left them (`info` shows them), soft-disconnect from the
//! host, then one full-speed USB session with the CDC console only. The clocks stay as the ROM set them.
//! `reboot` and `loader` reset the chip; the boot mode that brought the ROM into the loader (3) is still set, so both
//! lead back into the loader.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::{USB_ENDPOINTS, outln, soc, usb};
use embassy_futures::block_on;
use embassy_futures::join::join4;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::{Builder, Config as UsbConfig};
use embassy_usb_synopsys_otg::StateStorage;

const VERSION: &str = "RAM probe 0.1";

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
