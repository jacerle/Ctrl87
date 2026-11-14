//! RAM probe: a USB console that the mask ROM's loader runs from SRAM (`tools/xloader.py run`), for Sagitta boards
//! without a verified way back, such as the 2.4 GHz dongle. Nothing here touches the SPI flash, the PMU or any pin
//! other than the USB pads, and the console leaves out the commands that would (`App::KEYBOARD_IMAGE`). The eFuse is
//! only read. `radio` (0.2, 0.3) starts the radio in the vendor's SmartRF mode and receives (src/radio.rs).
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

const VERSION: &str = "RAM probe 0.5";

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

/// For the emulator (`tools/emu-firmware.py --poke`): writing 2 or 4 here runs the radio start (set-up, both
/// calibrations, the SmartRF engine) on channel 24 from the polling loop, without a host, as the vendor's dongle does:
/// 2 = its first start (2 Mbit/s, transmit direction), 4 = its start once paired (4 Mbit/s, receive direction). The
/// probe answers with 0x80.
#[unsafe(no_mangle)]
static RADIO_SELFTEST: AtomicU8 = AtomicU8::new(0);

static mut RADIO: radio::Radio = radio::Radio::new();
static mut RX_BUF: [u8; 256] = [0; 256];
static RADIO_EARLY_DONE: AtomicU8 = AtomicU8::new(0);

/// The radio state. Single-threaded: only the polling loop's tasks use it, never at the same time (no interrupts).
fn radio_state() -> &'static mut radio::Radio {
    // SAFETY: see above; callers do not keep the reference across an await of another radio user.
    unsafe { &mut *&raw mut RADIO }
}

fn radio_start(rate: u32, channel: u8, rx: bool) {
    // The vendor runs this step once at start-up, before its first PHY start.
    if RADIO_EARLY_DONE.swap(1, Ordering::Relaxed) == 0 {
        radio::early_setup();
    }
    radio_state().start(rate, channel, rx);
}

fn parse_hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()
}

/// Measure `mtime` against the USB (micro)frame counter (DWC2 `DSTS.SOFFN`, bits 21:8; 1 ms frames at full speed,
/// 125 µs microframes at high speed) over 100 frames, and use the result. The ROM loader leaves the dongle's clock
/// faster than the 24 MHz the probe assumes (2026-11-14). Returns the rate, or `None` without SOFs (suspended, emulator).
fn calibrate_mtime_sof() -> Option<u32> {
    const DSTS: usize = 0xB200_0808;
    const FRAMES: u32 = 100;
    let frame = || soc::read(DSTS) >> 8 & 0x3FFF;
    let frame_ns: u64 = if soc::read(DSTS) >> 1 & 3 == 0 { 125_000 } else { 1_000_000 };
    // Each wait is bounded by about 50 ms at the assumed rate, so it also ends if the clock is several times faster.
    let next_edge = |from: u32| {
        let limit = rt::mtime() + rt::mtime_hz() as u64 / 20;
        loop {
            let f = frame();
            if f != from {
                return Some((f, rt::mtime()));
            }
            if rt::mtime() > limit {
                return None;
            }
        }
    };
    let (f0, t0) = next_edge(frame())?;
    let mut f = f0;
    let mut t = t0;
    for _ in 0..FRAMES {
        (f, t) = next_edge(f)?;
    }
    let frames = f.wrapping_sub(f0) & 0x3FFF;
    let hz = ((t - t0) * 1_000_000_000 / (frames as u64 * frame_ns)) as u32;
    rt::set_mtime_hz(hz);
    Some(hz)
}

async fn radio_command(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match words.next() {
        Some("cal") => {
            let rate = match words.next() {
                None | Some("4") => 4,
                Some("2") => 2,
                _ => return outln!("usage: radio cal [4|2] [rx|tx]"),
            };
            let rx = words.next() != Some("tx");
            match calibrate_mtime_sof() {
                Some(hz) => outln!("mtime {hz} Hz (measured against USB frames)"),
                None => outln!("mtime {} Hz (assumed; no USB frames to measure against)", rt::mtime_hz()),
            }
            let t0 = rt::mtime();
            radio_start(rate, 24, rx);
            let us = (rt::mtime() - t0) / (rt::mtime_hz() as u64 / 1_000_000).max(1);
            let r = radio_state();
            outln!(
                "radio: started at {rate} Mbit/s, {} direction, on channel 24 in {us} us; synthesizer: {} timeouts, {} repeats, {} given up; I/Q: {} timeouts",
                if rx { "receive" } else { "transmit" },
                r.synth.timeouts,
                r.synth.repeats,
                r.synth.given_up,
                r.iq_timeouts
            );
            for (i, row) in r.synth.table.chunks(16).enumerate() {
                let mut l = Line::new();
                let _ = write!(l, "  synth ch {:2}:", i * 16);
                for v in row {
                    let _ = write!(l, " {v:3}");
                }
                console::out_line(&l).await;
            }
            for (i, row) in r.iq.chunks(16).enumerate() {
                let mut l = Line::new();
                let _ = write!(l, "  iq {i}:");
                for v in row {
                    let _ = write!(l, " {v:04x}");
                }
                console::out_line(&l).await;
            }
        }
        Some("rx") => {
            // radio rx CHANNEL BASE PIPE:PREFIX... [SECONDS]
            let Some(ch) = words.next().and_then(|w| w.parse::<u8>().ok()) else {
                return outln!("usage: radio rx CHANNEL BASE PIPE:PREFIX... [SECONDS] (after radio cal; hex BASE, PREFIX)");
            };
            let Some(base) = words.next().and_then(parse_hex) else { return outln!("radio rx: BASE missing") };
            let mut pipes = [(0u8, 0u8); 8];
            let mut n = 0;
            let mut seconds = 10u64;
            for w in words {
                if let Some((p, x)) = w.split_once(':') {
                    if let (Ok(p), Some(x)) = (p.parse::<u8>(), parse_hex(x)) {
                        if n < 8 {
                            pipes[n] = (p, x as u8);
                            n += 1;
                        }
                    }
                } else if let Ok(s) = w.parse::<u64>() {
                    seconds = s.min(600);
                }
            }
            if radio_state().rate == 0 {
                return outln!("radio rx: run radio cal first");
            }
            radio_rx(ch, base, &pipes[..n], seconds).await;
        }
        Some("off") => {
            radio_state().stop();
            outln!("radio stopped, clock off (b06000c0 = 0xff, b0600104 = 0)");
        }
        Some("regs") => {
            outln!(
                "clk b06000c0 {:#010x} b0600104 {:#010x}; aon b07100cc {:#010x}",
                soc::read(0xB060_00C0),
                soc::read(0xB060_0104),
                soc::read(0xB071_00CC)
            );
            for (base, len) in [(0xA020_0000, 0x1A0), (0xA020_8000, 0x20), (0xB403_0000, 0x140), (0xB404_0000, 0x2A0),
                (0xB406_0000, 0x60)]
            {
                outln!("-- {base:#010x}");
                console::hexdump(base, len).await;
            }
        }
        _ => outln!("usage: radio cal [4|2] [rx|tx] | rx CHANNEL BASE PIPE:PREFIX... [SECONDS] | off | regs"),
    }
}

/// Receive on one channel for a while and print every reception the engine reports: the time (mtime in µs and the
/// engine's timer), the decoded engine fields and the payload.
async fn radio_rx(ch: u8, base: u32, pipes: &[(u8, u8)], seconds: u64) {
    let r = radio_state();
    r.set_address(base, pipes);
    r.set_channel(ch);
    radio::timer_start();
    let hz = rt::mtime_hz() as u64;
    let t0 = rt::mtime();
    let e0 = radio::timer();
    outln!("radio rx: channel {ch}, base {base:#010x}, {} pipes, {seconds} s; timer {e0:#010x}", pipes.len());
    let end = t0 + seconds * hz;
    // SAFETY: the DMA buffer is only used here, one reception at a time.
    let buf = unsafe { &mut *&raw mut RX_BUF };
    let mut count = 0u32;
    let mut valid = 0u32;
    while rt::mtime() < end {
        buf.fill(0);
        r.rx_start(buf);
        let info = loop {
            if let Some(i) = r.rx_poll() {
                break Some(i);
            }
            if rt::mtime() >= end {
                break None;
            }
            yield_now().await;
        };
        let Some(i) = info else { break };
        let us = (rt::mtime() - t0) * 1_000_000 / hz;
        count += 1;
        valid += i.valid() as u32;
        let mut l = Line::new();
        let _ = write!(
            l,
            "rx {count}: {us} us timer {:#010x} status {:#x}{} len {} pipe {} pid {} flag {} crc {:#08x}:",
            i.time,
            i.status,
            if i.valid() { "" } else { " (invalid)" },
            i.len(),
            i.pipe(),
            i.pid(),
            i.pid_crc & 1,
            i.crc
        );
        for b in &buf[..i.len().clamp(1, 64)] {
            let _ = write!(l, " {b:02x}");
        }
        console::out_line(&l).await;
    }
    let us = (rt::mtime() - t0) * 1_000_000 / hz;
    let e1 = radio::timer();
    outln!("radio rx: {count} receptions, {valid} valid; timer {e1:#010x}, {} ticks in {us} us", e1.wrapping_sub(e0));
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

    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        if cmd != "radio" {
            return false;
        }
        radio_command(args).await;
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  radio cal [4|2] [rx|tx]  radio start (default 4 Mbit/s, receive): RF set-up, calibrations, SmartRF engine\r\n\
  radio rx CH BASE P:X.. [S]  receive on channel CH, base address BASE, pipe P with prefix X (hex), for S s\r\n\
  radio off        stop the engine, radio clock off\r\n\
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
                radio_start(rate as u32, 24, rate == 4);
                let r = radio_state();
                let mut l = Line::new();
                let _ = write!(l, "radio selftest: synthesizer {} timeouts, {} repeats, {} given up; I/Q {} timeouts",
                    r.synth.timeouts, r.synth.repeats, r.synth.given_up, r.iq_timeouts);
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
