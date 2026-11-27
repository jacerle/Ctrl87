//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), milestone M3 on the NationalChip Sagitta: a wired
//! USB keyboard for daily use.
//! - At start-up: safe pin states, matrix set-up, then 160 MHz and USB high speed (full speed if the switch is refused).
//! - Keys: the vendor's key-scan block `kscan` scans the matrix and wakes the CPU on a change (0.18; `scan gpio` on
//!   the console goes back to the millisecond GPIO scan until the next reset); layers 0 and Fn come from the vendor's
//!   defaults.
//! - USB: a boot keyboard, an NKRO keyboard with consumer control (media keys), and a CDC-ACM console that keeps the
//!   `loader` command, so the next image can be flashed without `JP1`.
//! - 2.4 GHz (0.7–0.9): the SmartRF device role (src/srf.rs) towards the unmodified vendor dongle, with the pairing
//!   record of the vendor firmware. One key output at a time: the radio (boot keyboard and consumer reports; the USB
//!   HID reports stay empty, USB stays up for the console) or USB. At start-up the radio when the pairing record is
//!   there, else USB; Fn+4 / Fn+5 and the console's `radio on` / `radio off` switch until the next reset.
//! - The battery for the host (0.24): the vendor commands that fw 1.13 answers through the dongle (`vendor_reply`), so
//!   a host driver reads the charge as with the vendor firmware.
//!
//! Everything runs in one polling loop without interrupts. A USB session lasts until the console asks for a reboot
//! into the firmware or the ROM loader. With the radio as the key output and no active USB host (on battery), the loop
//! sleeps in `wfi` between its passes until the next matrix scan or the radio's next deadline (`power.rs`). The
//! battery voltage is recorded once a minute into a history in RAM (`battery.rs`).
//! - Crashes (0.17): a trap or panic is recorded (`ctrl87_fw::crash`) and restarts the chip; the watchdog
//!   (`ctrl87_fw::wdt`, fed by the polling loop) restarts it if the loop stops. After such a restart the display shows
//!   `RST` and the cause, then, with USB power, its top-left pixel lights red until dismissed (`alert.rs`).
//! - The display by itself (`screen.rs`): the battery gauge (0.21) for 3 s on Fn+B, at start-up on battery, when the
//!   cable goes in or out, and when the charge falls below 20, 10 and 5 % (0.23); the key output for 2 s after
//!   Fn+4/Fn+5 (0.23); `RST` and the cause for 5 s at start-up after an automatic restart (0.23).
//! - The lighting (`backlight.rs`; 0.25, modes 0.27): fw 1.13's 20 key modes and 4 logo modes on its Fn keys, our own
//!   per-key colours as a custom mode, its Caps Lock indicator, dimming and darkness when idle, all stored in flash.
//! - The tilt (`tilt.rs`, 0.32, 0.33): the two tilt buttons run the motor in the left piston while held, each run
//!   limited by an estimate of the position (no end stop: the motor stalls at the end of travel).

#![no_std]
#![no_main]

mod alert;
mod backlight;
mod battery;
mod dotmatrix;
mod keyboard;
mod power;
mod screen;
mod tilt;

use core::cell::{Cell, RefCell};
use core::fmt::Write;
use core::future::poll_fn;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use core::task::Poll;

use critical_section::Mutex;
use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::radio::{self, Board};
use ctrl87_fw::{USB_ENDPOINTS, afh, clock, crash, kscan, matrix, outln, rt, soc, srf, usb, wdt, xip};
use embassy_futures::block_on;
use embassy_futures::join::{join, join5};
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::class::hid::{self, HidProtocolMode, HidWriter, ReportId};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Config as UsbConfig, Handler};
use embassy_usb_synopsys_otg::StateStorage;
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

use keyboard::Keyboard;
use ctrl87_fw::keymap::{self, Action};

const VERSION: &str = "M3 0.52";

/// The watchdog's timeout: at least this long (the loop never stands still for more than about 1 s, `battery`).
const WATCHDOG_MS: u32 = 4000;
/// The heartbeat, the watchdog feed and the alert run this often from the polling loop.
const BEAT_MS: u64 = 250;

/// One driver state per USB session: the first one, and a full-speed one if the host turns out to be full speed only.
static OTG_STATES: [StateStorage<USB_ENDPOINTS>; 2] = [StateStorage::new(), StateStorage::new()];

/// The host has put the boot keyboard (interface 0) into boot protocol: a BIOS, which reads only that interface.
static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// A host has reset the bus (enumerating or configured) since start-up, the session's start or the loss of its power.
static USB_RESET: AtomicBool = AtomicBool::new(false);
/// The host has set a configuration.
static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);
/// HID reports on (console `hid`).
static HID_ON: AtomicBool = AtomicBool::new(true);
/// NKRO bitmap instead of the 6-key boot report (console `nkro`).
static NKRO_ON: AtomicBool = AtomicBool::new(true);
/// A key was pressed while the bus was suspended: the device task signals a remote wake-up.
static WAKE_REQUEST: AtomicBool = AtomicBool::new(false);
/// The radio is running (engine on, link polled): from `radio_on` until `radio_off`, which may come after the output
/// went back to USB (closing: the releases and the disconnect request still go out).
static RADIO_ON: AtomicBool = AtomicBool::new(false);
/// The key output is the radio: key reports go there, the USB HID reports stay empty.
static RADIO_OUTPUT: AtomicBool = AtomicBool::new(false);
/// At least one key or consumer button is currently held in radio mode (prevents AFH switching mid-hold).
static RADIO_KEYS_HELD: AtomicBool = AtomicBool::new(false);
/// Why the key output is what it is (`Why`).
static OUTPUT_WHY: AtomicU8 = AtomicU8::new(Why::Startup as u8);
/// The host's keyboard LED state from the boot keyboard's output report on USB (bit 1 = Caps Lock).
static USB_LEDS: AtomicU8 = AtomicU8::new(0);

/// The host's keyboard LED state for the key output in effect: over the radio as the dongle forwards it (0 until it
/// has), else from USB.
fn host_leds() -> u8 {
    if RADIO_OUTPUT.load(Ordering::Relaxed) {
        with_link(|l| l.device.host_leds()).unwrap_or(0)
    } else {
        USB_LEDS.load(Ordering::Relaxed)
    }
}

/// What switched the key output.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Why {
    Startup,
    Fn4,
    Fn5,
    Console,
    SelfTest,
}

const WHY: [&str; 5] = ["start-up", "Fn+4", "Fn+5", "console", "self-test"];

/// The radio and the SmartRF device link. Only the polling loop's tasks use it, one at a time (no interrupts).
struct Link {
    radio: radio::Radio,
    device: srf::Device,
    afh: afh::Controller,
    /// The vendor's early step (`radio::early_setup`) has run: once, before the first start.
    early_done: bool,
    /// The host's vendor session (`vendor_reply`), the requests answered since start-up and the last reply.
    vendor_session: bool,
    vendor_requests: u32,
    vendor_last: [u8; srf::VENDOR_LEN],
}

static LINK: Mutex<RefCell<Link>> = Mutex::new(RefCell::new(Link {
    radio: radio::Radio::new(),
    device: srf::Device::new(),
    afh: afh::Controller::new(srf::CHANNEL_MAP_VENDOR),
    early_done: false,
    vendor_session: false,
    vendor_requests: 0,
    vendor_last: [0; srf::VENDOR_LEN],
}));

fn with_link<R>(f: impl FnOnce(&mut Link) -> R) -> R {
    critical_section::with(|cs| f(&mut LINK.borrow_ref_mut(cs)))
}

/// Vendor commands on the dongle's interface 1 (docs/hardware.md, "Battery status to the host"): `AA`, the command,
/// then data; a reply repeats the request with the status in byte 7 (`VENDOR_DONE`, or `VENDOR_REFUSED` as fw 1.13
/// for a command outside a session or one we do not have).
const VENDOR_START: u8 = 0x10;
const VENDOR_STOP: u8 = 0x11;
const VENDOR_BATTERY: u8 = 0x30;
const VENDOR_DONE: u8 = 0x55;
const VENDOR_REFUSED: u8 = 15;

/// The reply to a vendor request, as fw 1.13 gives it (`0x1302564C`): `0x10` starts a session, `0x11` ends it, and
/// within one `0x30` gives the charge (%) in byte 8 and the charger state (0 on battery, 1 charging, 2 full) in byte 9
/// (`charge`, from `battery::status`; refused before the first reading).
fn vendor_reply(l: &mut Link, request: [u8; srf::VENDOR_LEN], charge: Option<(u8, u8)>) -> [u8; srf::VENDOR_LEN] {
    let mut reply = request;
    reply[7] = VENDOR_REFUSED;
    match request[1] {
        VENDOR_START => {
            l.vendor_session = true;
            reply[7] = VENDOR_DONE;
        }
        VENDOR_STOP => {
            l.vendor_session = false;
            reply[7] = VENDOR_DONE;
        }
        VENDOR_BATTERY if l.vendor_session => {
            if let Some((percent, state)) = charge {
                reply[7] = VENDOR_DONE;
                reply[8] = percent;
                reply[9] = state;
            }
        }
        _ => {}
    }
    l.vendor_requests += 1;
    l.vendor_last = reply;
    reply
}

/// For the emulator (`tools/emu-vendor.py --poke`, tools/build-firmware.sh): writing 1 here switches the key output to
/// the radio from the polling loop (nothing to do if the start-up already did) and replaces the matrix with test
/// reports: from 95 ms after each connect response (30 ms after the first event) a press every 230 ms, each released
/// 45 ms later, so they fall between connection events; every third press is the consumer usage Volume Up (`0xE9`),
/// the others usages 4–23 in turn. M3 sets 2 while the test runs, 0x80 if the radio could not be turned on. Writing 3
/// switches the output back to USB as Fn+5 does (M3 sets 4).
#[unsafe(no_mangle)]
static SRF_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/emu-vendor.py --kscan`, tools/build-firmware.sh): writing 1 here turns the key event log on
/// (the `kscan` scan is already asked for at start-up); M3 sets 2. Writing 3 asks for the GPIO scan (`scan gpio`); M3
/// sets 4. Writing 5 asks for the `kscan` scan again (`scan hw`); M3 sets 6. Like `SRF_SELFTEST`, it also lifts the
/// idle sleep's start-up wait.
#[unsafe(no_mangle)]
static SCAN_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (tools/build-firmware.sh): writing 1 here sets LED 5 (Esc) to `0x10 0x20 0x30` and LED 280 (the
/// display's last pixel) to `1 2 3` and sends the frame, as `led 5 16 32 48` and `led 280 1 2 3` would; M3 sets 2.
/// Writing 3 draws the text `M3` / `0.20` in `0x10 0 0` (`led text 0x10 0 0 M3 0.20`), writing 5 fw 1.13's image 17
/// in `0 0x10 0` (`led image 17 0 0x10 0`), writing 7 the battery gauge for a cell of 3990 mV on battery with the radio
/// as the key output (`screen::gauge_picture`); M3 sets 4, 6 and 8. Writing 9 draws display mode 2's first frame,
/// 11 mode 4's custom picture, both at level 4 (`dotmatrix::selftest`); M3 sets 10 and 12.
#[unsafe(no_mangle)]
static LED_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (tools/build-firmware.sh): writing 1 here makes the polling loop trap (`crash::test_trap`), 2
/// panic (`crash::test_panic`); both are recorded and reset the chip.
#[unsafe(no_mangle)]
static CRASH_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (tools/build-firmware.sh): writing 1 here turns the keys' lighting on in the custom mode at level 3
/// with LED 5 (Esc) in `0xFF 0x80 0x00` and saves it at once (`backlight::selftest`); M3 sets 2 once it is saved.
#[unsafe(no_mangle)]
static BACKLIGHT_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (tools/build-firmware.sh): writing 1 here runs the tilt motor up (pin 41) for 2 ms
/// (`tilt::selftest_start`); M3 sets 2 once that limit has stopped it.
#[unsafe(no_mangle)]
static TILT_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// `radio on`: the keyboard's radio start as the vendor runs it (fw 1.13: the early step once, then the PHY start at
/// 2 Mbit/s and at 4 Mbit/s, both on channel 24 in the transmit direction), then connect requests with the pairing
/// record from the vendor's KV store. Blocks for the two starts (the calibrations). Without a valid record nothing is
/// started.
#[inline(never)]
fn radio_on() -> Result<srf::PairInfo, srf::KvError> {
    let pair = srf::PairInfo::from_kv()?;
    with_link(|l| {
        if !l.early_done {
            radio::early_setup(Board::Keyboard);
            l.early_done = true;
        }
        l.radio.start(2, 24, false, Board::Keyboard);
        l.radio.start(4, 24, false, Board::Keyboard);
        l.device.start(&l.radio, pair);
    });
    power::radio_started();
    RADIO_ON.store(true, Ordering::Relaxed);
    Ok(pair)
}

#[inline(never)]
fn radio_off() {
    RADIO_ON.store(false, Ordering::Relaxed);
    with_link(|l| {
        l.device.stop();
        let restore = l.afh.on_stop();
        l.device.set_channel_map(restore);
        l.radio.stop();
    });
}

/// Make the radio the key output (a no-op if it is): `radio_on`, restarted if the radio is still closing.
fn output_radio(why: Why) -> Result<srf::PairInfo, srf::KvError> {
    if RADIO_OUTPUT.load(Ordering::Relaxed) {
        return Ok(with_link(|l| l.device.pair()));
    }
    if RADIO_ON.load(Ordering::Relaxed) {
        radio_off();
    }
    let pair = radio_on()?;
    RADIO_OUTPUT.store(true, Ordering::Relaxed);
    OUTPUT_WHY.store(why as u8, Ordering::Relaxed);
    Ok(pair)
}

/// Make USB the key output (a no-op if it is). The radio queues the releases (keyboard and consumer), sends them and
/// the disconnect request, and goes off (`srf::Event::Closed`); from now on new key states go only over USB.
fn output_usb(why: Why) {
    if !RADIO_OUTPUT.swap(false, Ordering::Relaxed) {
        return;
    }
    OUTPUT_WHY.store(why as u8, Ordering::Relaxed);
    with_link(|l| {
        l.device.queue(srf::Report::Keyboard([0; 8]));
        l.device.queue(srf::Report::Consumer(0));
        l.device.close();
    });
}

/// Switch the key output (Fn+4/Fn+5, the console, start-up, self-test); the line to show, if anything changed. Like
/// fw 1.13 (`0x13029DFC`), a request for the current output does nothing.
#[inline(never)]
fn switch_output(radio: bool, why: Why) -> Option<Line> {
    if radio == RADIO_OUTPUT.load(Ordering::Relaxed) {
        return None;
    }
    let mut l = Line::new();
    let why_name = WHY[why as usize];
    let _ = if !radio {
        output_usb(why);
        write!(l, "output: USB ({why_name}); the radio sends the releases and disconnects")
    } else {
        match output_radio(why) {
            Ok(p) => write!(
                l,
                "output: radio ({why_name}), connecting with prefix {:02x}; USB HID reports stay empty",
                p.prefix()
            ),
            Err(e) => write!(l, "output: stays USB ({why_name}): {}", kv_error(e)),
        }
    };
    Some(l)
}

fn kv_error(e: srf::KvError) -> &'static str {
    match e {
        srf::KvError::Flash => "the flash could not be read",
        srf::KvError::NotFound => {
            "no /srf/pair_info record in the vendor's KV store (pair with the vendor firmware first)"
        }
        srf::KvError::Invalid => "the /srf/pair_info record is not valid",
    }
}

fn write_stats(l: &mut Line, s: &srf::Stats) {
    let mean = s.latency_sum_us / s.reports().max(1) as u64;
    let _ = write!(
        l,
        "connects {}, requests {}, events {} ok {} failed ({} skipped), reports {} at events {} between ({} replaced), \
         retries {}, leads {}, link losses {}, windows over {}, engine timeouts {}, latency mean {} us max {} us, host \
         data {}",
        s.connects,
        s.requests,
        s.events_ok,
        s.events_failed,
        s.events_skipped,
        s.reports_at_events,
        s.reports_between,
        s.reports_replaced,
        s.retries,
        s.leads,
        s.link_losses,
        s.windows_over,
        s.engine_timeouts,
        mean,
        s.latency_max_us,
        s.host_data
    );
}

fn log_radio_event(e: srf::Event, s: &srf::Stats) {
    let mut l = Line::new();
    let _ = write!(
        l,
        "radio: {}; ",
        match e {
            srf::Event::Connected => "connected",
            srf::Event::LinkLost => "link lost, connecting again",
            srf::Event::ConnectFailed => "no answer for 20 s, stopped connecting (a key press starts again)",
            srf::Event::Closed { answered: true } => "closed, disconnect answered; radio off",
            srf::Event::Closed { answered: false } => {
                "closed without an answer to the disconnect request (link not up, or 300 ms passed); radio off"
            }
        }
    );
    write_stats(&mut l, s);
    console::log_line(&l);
}

#[inline(never)]
fn write_map_channels(l: &mut Line, map: [u8; 5]) {
    let mut last = 0u8;
    for i in 0..37u8 {
        if map[i as usize / 8] >> (i % 8) & 1 != 0 {
            let rf = radio::rf_channel(i, 4);
            if rf != last {
                let _ = write!(l, " {rf}");
                last = rf;
            }
        }
    }
}

#[inline(never)]
fn log_afh_action(a: &afh::Action) {
    let mut l = Line::new();
    if a.entering_probe {
        let _ = match a.reason {
            afh::Reason::ChannelDegraded { rf, failed, events } => {
                write!(l, "afh: ch {rf} degraded ({failed}/{events} failed), probing wide")
            }
            afh::Reason::WindowDegraded { failed, events } => {
                write!(l, "afh: window degraded ({failed}/{events} failed), probing wide")
            }
            afh::Reason::LinkLost => write!(l, "afh: link lost, probing wide"),
            afh::Reason::ManualProbe => write!(l, "afh: manual probe, switching to wide"),
        };
    } else {
        let _ = write!(
            l,
            "afh: probe done (prev {} -> new {}), switching to:",
            a.prev_mean,
            a.new_mean
        );
        write_map_channels(&mut l, a.map);
    }
    console::log_line(&l);
}

#[inline(never)]
fn log_afh_event(e: afh::LogEvent) {
    let mut l = Line::new();
    match e {
        afh::LogEvent::ProbeStarted => {
            let _ = write!(l, "afh: probe started on wide (18 channels)");
        }
        afh::LogEvent::Applied { map, changed, prev_mean, new_mean } => {
            let _ = write!(
                l,
                "afh: {} (prev {prev_mean} -> new {new_mean}), map:",
                if changed { "applied" } else { "kept" }
            );
            write_map_channels(&mut l, map);
        }
    }
    console::log_line(&l);
}

#[inline(never)]
fn afh_step(event: Option<srf::Event>) {
    let now_ms = rt::mtime() / ((rt::mtime_hz() / 1000).max(1) as u64);
    let idle_ms = power::since_last_key_ms();
    let no_keys_held = !RADIO_KEYS_HELD.load(Ordering::Relaxed);
    let (afh_conn, afh_act) = with_link(|l| {
        if let Some(ev) = l.device.take_outcome() {
            l.afh.on_event(ev, now_ms);
        }
        let conn = match event {
            Some(srf::Event::Connected) => l.afh.on_connected(l.device.channel_map(), now_ms),
            Some(srf::Event::LinkLost) => {
                l.afh.on_link_lost(now_ms);
                None
            }
            _ => None,
        };
        let ctx = afh::PollCtx {
            now_ms,
            connected: l.device.state() == srf::State::Connected,
            switching: l.device.switching(),
            queued: l.device.queued(),
            no_keys_held,
            idle_ms,
            current_map: l.device.channel_map(),
        };
        let act = l.afh.poll(ctx);
        if let Some(a) = act {
            l.device.switch_channel_map(&l.radio, a.map);
        }
        (conn, act)
    });
    if let Some(e) = afh_conn {
        log_afh_event(e);
    }
    if let Some(a) = afh_act {
        log_afh_action(&a);
    }
}

/// The radio's state and counters on the console (`radio`, `info`).
async fn radio_status() {
    let output = if RADIO_OUTPUT.load(Ordering::Relaxed) { "radio" } else { "USB" };
    outln!("output: {output} (since {})", WHY[OUTPUT_WHY.load(Ordering::Relaxed) as usize]);
    if !RADIO_ON.load(Ordering::Relaxed) {
        return outln!("radio off");
    }
    let (state, pair, channel, queued, stats, counts, tries, rate, vendor, afh_info) = with_link(|l| {
        let d = &l.device;
        let vendor = (l.vendor_requests, l.vendor_last);
        let afh_info = (l.afh.enabled(), l.afh.phase(), l.afh.active_map(), l.afh.probes(), l.afh.switches());
        (d.state(), d.pair(), d.channel(), d.queued(), d.stats, *d.channel_counts(), *d.try_stats(), l.radio.rate, vendor, afh_info)
    });
    outln!(
        "radio on: {state:?}, channel {channel}, {queued} reports queued; pairing record: device {:08x}, host {:08x}, \
         base {:08x}, prefix {:02x}",
        pair.device,
        pair.host,
        pair.generator,
        pair.prefix()
    );
    let mut l = Line::new();
    let _ = write!(
        l,
        "  afh: {} ({}), probes {}, switches {}, map:",
        if afh_info.0 { "auto" } else { "off" },
        afh_info.1.name(),
        afh_info.3,
        afh_info.4
    );
    write_map_channels(&mut l, afh_info.2);
    console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "  ");
    write_stats(&mut l, &stats);
    if stats.host_data > 0 {
        let _ = write!(l, "; last host data:");
        for b in &stats.host_last[..stats.host_last_len as usize] {
            let _ = write!(l, " {b:02x}");
        }
    }
    if vendor.0 > 0 {
        let _ = write!(l, "; vendor requests {}, last reply:", vendor.0);
        for b in &vendor.1 {
            let _ = write!(l, " {b:02x}");
        }
    }
    console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "  events per channel (ok/failed):");
    let mut n_ch = 0usize;
    for (i, c) in counts.iter().enumerate().filter(|(_, c)| c.ok + c.failed > 0) {
        if n_ch > 0 && n_ch % 6 == 0 {
            console::out_line(&l).await;
            l = Line::new();
            let _ = write!(l, "   ");
        }
        let _ = write!(l, " ch {} (index {i}) {}/{}", radio::rf_channel(i as u8, rate), c.ok, c.failed);
        n_ch += 1;
    }
    console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "  tries (all/first of an event):");
    for t in srf::Try::ALL {
        let _ = write!(l, " {} {}/{}", t.name(), tries.all[t as usize], tries.first[t as usize]);
    }
    let _ = write!(l, "; pid received minus sent:");
    for d in 1..4 {
        let _ = write!(l, " +{d} {}/{}", tries.pid_all[d], tries.pid_first[d]);
    }
    let _ = write!(l, "; last invalid status {:#x}", tries.invalid_status);
    console::out_line(&l).await;
}

/// `radio log`: the last connection events, oldest first (`srf::LogEntry`). Times on the engine's µs timer; `late` is
/// the first transmission after the event was due, `anchor` which transmission the next event is anchored on (µs after
/// the first), `latch` what `0xA0200094` held after it and `answer` the answer's `0xA02000A4`, both relative to the
/// anchor; `first` what became of the event's first transmission (`srf::Try`).
async fn radio_log() {
    let (n, log) = with_link(|l| {
        let (n, log) = l.device.log();
        (n, *log)
    });
    let shown = (n as usize).min(srf::LOG_ENTRIES);
    outln!(
        "radio log: {n} entries since `radio on`, the last {shown}: E answered, F failed, B answered between events, \
         S skipped"
    );
    for k in n as usize - shown..n as usize {
        let e = &log[k % srf::LOG_ENTRIES];
        let mut l = Line::new();
        let _ = write!(l, "{} {:>10} us ch {:2} pid {}", e.kind as char, e.due, e.channel, e.pid());
        if e.kind != b'S' {
            let _ = write!(
                l,
                " tries {:2} late {:5} anchor +{} latch {:+}",
                e.transmissions(),
                e.late,
                e.anchor.wrapping_sub(e.due.wrapping_add(e.late as u32)),
                e.latch
            );
            if e.answer != 0 {
                let _ = write!(l, " answer +{}", e.answer);
            }
            let _ = match e.first_try() {
                srf::Try::Pid => write!(l, " first: pid(got {})", e.first_pid()),
                t => write!(l, " first: {}", t.name()),
            };
        }
        console::out_line(&l).await;
    }
}

/// `radio timer`: the engine's µs timer (`0xA0200090`) and `mtime` against the USB (micro)frame counter (DWC2
/// `DSTS.SOFFN`, bits 21:8; 125 µs microframes at high speed, 1 ms frames at full speed) over about one second, in ppm.
/// The host's frame clock is the reference: a rate error of the engine's timer against the dongle's makes the two
/// sides drift apart between re-anchorings; an error of the PLL would show in `mtime` as well.
async fn radio_timer() {
    if !RADIO_ON.load(Ordering::Relaxed) {
        return outln!("radio timer: the radio is off (the engine's timer runs while it is on)");
    }
    const DSTS: usize = soc::USB_OTG + 0x808;
    let frame = || soc::read(DSTS) >> 8 & 0x3FFF;
    let frame_ns: u64 = if soc::read(DSTS) >> 1 & 3 == 0 { 125_000 } else { 1_000_000 };
    // The next frame edge, with both timers read right after it; bounded by about 50 ms.
    let edge = || {
        let from = frame();
        let limit = rt::mtime() + rt::mtime_hz() as u64 / 20;
        loop {
            let f = frame();
            if f != from {
                return Some((f, radio::timer(), rt::mtime()));
            }
            if rt::mtime() > limit {
                return None;
            }
        }
    };
    let Some((f0, e0, m0)) = edge() else {
        return outln!("radio timer: no USB frames (suspended?)");
    };
    while rt::mtime() - m0 < rt::mtime_hz() as u64 {
        yield_now().await;
    }
    let Some((f1, e1, m1)) = edge() else {
        return outln!("radio timer: no USB frames (suspended?)");
    };
    let host_ns = (f1.wrapping_sub(f0) & 0x3FFF) as u64 * frame_ns;
    let engine_ns = e1.wrapping_sub(e0) as u64 * 1000;
    let mtime_ns = (m1 - m0) * 1_000_000_000 / rt::mtime_hz() as u64;
    let ppm = |x: u64, reference: u64| (x as i64 - reference as i64) * 1_000_000 / reference.max(1) as i64;
    outln!(
        "radio timer: {} us of USB frames; engine timer {} us ({:+} ppm), mtime {} ticks at {} Hz ({:+} ppm); engine \
         against mtime {:+} ppm",
        host_ns / 1000,
        engine_ns / 1000,
        ppm(engine_ns, host_ns),
        m1 - m0,
        rt::mtime_hz(),
        ppm(mtime_ns, host_ns),
        ppm(engine_ns, mtime_ns)
    );
}

/// `radio delay [US]`: show or set the event delay (`srf::Device::set_event_delay`); not stored, back to
/// `srf::EVENT_DELAY_US` after a reset.
async fn radio_delay(arg: Option<&str>) {
    if let Some(a) = arg {
        let set = a.parse::<u32>().ok().is_some_and(|us| with_link(|l| l.device.set_event_delay(us)));
        if !set {
            return outln!("usage: radio delay [US] (0 to {} us)", srf::EVENT_DELAY_MAX_US);
        }
    }
    let us = with_link(|l| l.device.event_delay());
    outln!("radio delay: {us} us after the anchor plus the interval (default {})", srf::EVENT_DELAY_US);
}

/// `radio tune [on|off]`: show or set tuning ahead (`srf::Device::set_tune_ahead`); not stored, on after a reset.
async fn radio_tune(arg: Option<&str>) {
    match arg {
        Some("on") => with_link(|l| l.device.set_tune_ahead(true)),
        Some("off") => with_link(|l| l.device.set_tune_ahead(false)),
        Some(_) => return outln!("usage: radio tune [on|off]"),
        None => {}
    }
    let on = with_link(|l| l.device.tune_ahead());
    outln!("radio tune: {} (the next event's channel is set ahead of it; default on)", if on { "on" } else { "off" });
}

/// `radio gate [on|off]`: show or set the PHY clock gating between transfers (`radio::Radio::gate`); not stored, off
/// after a reset.
async fn radio_gate(arg: Option<&str>) {
    match arg {
        Some(w @ ("on" | "off")) => with_link(|l| l.radio.set_gate(w == "on")),
        Some(_) => return outln!("usage: radio gate [on|off]"),
        None => {}
    }
    let on = with_link(|l| l.radio.gate);
    outln!("radio gate: {} (the PHY clock off between transfers, as fw 1.13; default off)", if on { "on" } else { "off" });
}

/// `radio lead [off|US]`: show or set the lead (`srf::Device::set_lead`); not stored, `srf::LEAD_GAP_US` after a reset.
async fn radio_lead(arg: Option<&str>) {
    if let Some(a) = arg {
        let gap = if a == "off" { Some(None) } else { a.parse::<u16>().ok().map(Some) };
        if !gap.is_some_and(|g| with_link(|l| l.device.set_lead(g))) {
            return outln!("usage: radio lead [off|US] (gap 0 to {} us)", srf::LEAD_GAP_MAX_US);
        }
    }
    let (lead, sent) = with_link(|l| (l.device.lead(), l.device.stats.leads));
    match lead {
        Some(us) => outln!(
            "radio lead: on, gap {us} us (an event's packet goes once without a receive window, then its first try; \
             default {} us); {sent} sent",
            srf::LEAD_GAP_US
        ),
        None => outln!("radio lead: off (default on, gap {} us); {sent} sent", srf::LEAD_GAP_US),
    }
}

/// `radio map [vendor|wide|CH CH...]`: show or change the SmartRF 5-byte channel map (RAM only; vendor after a reset).
/// Channels are multiples of 4 in 8..=76 (2408–2476 MHz), at least two. Changing it disables automatic AFH and softly
/// disconnects and reconnects so dongle 1.05 picks up the new map.
async fn radio_map(rest: &str) {
    let mut words = rest.split_ascii_whitespace();
    let parsed = match words.next() {
        None => None,
        Some("vendor") if words.next().is_none() => Some(srf::CHANNEL_MAP_VENDOR),
        Some("wide") if words.next().is_none() => Some(srf::CHANNEL_MAP_WIDE),
        Some(first) => {
            let mut map = [0u8; 5];
            let mut count = 0usize;
            for w in core::iter::once(first).chain(words) {
                let Some(ch) = w.parse::<u8>().ok().filter(|&c| (8..=76).contains(&c) && c % 4 == 0) else {
                    return outln!("usage: radio map [vendor|wide|CH CH...] (CH = 8, 12, ..., 76; min 2)");
                };
                let idx = (ch / 4 - 1) * 2;
                let bit = 1u8 << (idx % 8);
                if map[idx as usize / 8] & bit == 0 {
                    map[idx as usize / 8] |= bit;
                    count += 1;
                }
            }
            if count < 2 {
                return outln!("usage: radio map [vendor|wide|CH CH...] (CH = 8, 12, ..., 76; min 2)");
            }
            Some(map)
        }
    };
    if let Some(map) = parsed {
        with_link(|l| {
            l.device.switch_channel_map(&l.radio, map);
            l.afh.on_manual_map(map);
        });
    }
    let map = with_link(|l| l.device.channel_map());
    let name = match map {
        srf::CHANNEL_MAP_VENDOR => "vendor",
        srf::CHANNEL_MAP_WIDE => "wide",
        _ => "custom",
    };
    let mut l = Line::new();
    let _ = write!(
        l,
        "radio map: {name} ({:02x} {:02x} {:02x} {:02x} {:02x}), RF ch:",
        map[0], map[1], map[2], map[3], map[4]
    );
    write_map_channels(&mut l, map);
    console::out_line(&l).await;
}

/// `radio afh [on|off|probe]`: automatic Adaptive Frequency Hopping status and control.
async fn radio_afh(arg: Option<&str>) {
    let now_ms = rt::mtime() / ((rt::mtime_hz() / 1000).max(1) as u64);
    match arg {
        None => {}
        Some("on") => with_link(|l| {
            let m = l.device.channel_map();
            l.afh.set_enabled(true, m);
        }),
        Some("off") => with_link(|l| {
            let m = l.device.channel_map();
            if let Some(restore) = l.afh.set_enabled(false, m) {
                l.device.switch_channel_map(&l.radio, restore);
            }
        }),
        Some("probe") => with_link(|l| {
            let m = l.device.channel_map();
            l.afh.force_probe(now_ms, m);
        }),
        Some(_) => return outln!("usage: radio afh [on|off|probe]"),
    }
    let (enabled, phase, active_map, probes, switches, cooldown_ms, window, last_probe) = with_link(|l| {
        (
            l.afh.enabled(),
            l.afh.phase(),
            l.afh.active_map(),
            l.afh.probes(),
            l.afh.switches(),
            l.afh.cooldown_remaining_ms(now_ms),
            *l.afh.window(),
            l.afh.last_probe().copied(),
        )
    });
    let mut l = Line::new();
    let _ = write!(
        l,
        "radio afh: {}, phase {}, probes {probes}, switches {switches}, cooldown {} s, active map:",
        if enabled { "auto" } else { "off" },
        phase.name(),
        cooldown_ms.div_ceil(1000)
    );
    write_map_channels(&mut l, active_map);
    console::out_line(&l).await;

    let mut l = Line::new();
    let _ = write!(l, "  window (ok/fail +extra):");
    let mut n = 0usize;
    for (s, st) in window.iter().enumerate().filter(|(_, st)| st.events > 0) {
        if n > 0 && n % 4 == 0 {
            console::out_line(&l).await;
            l = Line::new();
            let _ = write!(l, "   ");
        }
        let ok = st.events - st.failed;
        let _ = write!(l, " ch {} {}/{} +{}", afh::slot_to_rf(s), ok, st.failed, st.extra_tries);
        n += 1;
    }
    if n == 0 {
        let _ = write!(l, " (empty)");
    }
    console::out_line(&l).await;

    if let Some(probe) = last_probe {
        let mut l = Line::new();
        let _ = write!(l, "  last probe (score ok/fail):");
        let mut n = 0usize;
        for (s, st) in probe.iter().enumerate().filter(|(_, st)| st.events > 0) {
            if n > 0 && n % 4 == 0 {
                console::out_line(&l).await;
                l = Line::new();
                let _ = write!(l, "   ");
            }
            let ok = st.events - st.failed;
            let _ = write!(l, " ch {} {} ({}/{})", afh::slot_to_rf(s), st.base_score(), ok, st.failed);
            n += 1;
        }
        console::out_line(&l).await;
    }
}

async fn radio_command(args: &str) {
    let trimmed = args.trim_start();
    if let Some(rest) = trimmed.strip_prefix("map").filter(|r| r.is_empty() || r.starts_with(char::is_whitespace)) {
        return xip::cold(radio_map(rest)).await;
    }
    let mut words = trimmed.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(w @ ("on" | "off")), None, _) => {
            if let Some(l) = switch_output(w == "on", Why::Console) {
                console::out_line(&l).await;
            }
        }
        // Their own functions in XIP (as `radio_status`), so the console's command state machine stays small enough to
        // be inlined into its `xip::Cold` poll (in XIP, not SRAM).
        (Some("log"), None, _) => return xip::cold(radio_log()).await,
        (Some("timer"), None, _) => return xip::cold(radio_timer()).await,
        (Some("delay"), us, None) => return xip::cold(radio_delay(us)).await,
        (Some("tune"), w, None) => return xip::cold(radio_tune(w)).await,
        (Some("lead"), w, None) => return xip::cold(radio_lead(w)).await,
        (Some("gate"), w, None) => return xip::cold(radio_gate(w)).await,
        (Some("afh"), w, None) => return xip::cold(radio_afh(w)).await,
        (None, None, _) => {}
        _ => return outln!("usage: radio [on|off|log|timer|delay [US]|tune [on|off]|lead [off|US]|gate [on|off]|map [vendor|wide|CH...]|afh [on|off|probe]]"),
    }
    xip::cold(radio_status()).await;
}

/// A number in decimal or with `0x` in hex.
fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

const LED_USAGE: &str = "usage: led [INDEX[-INDEX]|all|group|keys|display R G B | pixel ROW COL R G B | text R G B LINE \
                         [LINE] | image N R G B | off | delay N]";

/// What a `led` command draws: LEDs `first..=last` in one colour, or a picture on the display.
enum Draw {
    Range(usize, usize),
    Picture(ctrl87_fw::display::Image),
}

/// `led`: the LED chain (`ctrl87_fw::led`) and the display's pictures (`ctrl87_fw::display`). Off until asked; `led
/// off` darkens it and drops its enables again.
async fn led_command(args: &str) {
    use ctrl87_fw::{display, led};
    let mut words = [""; 6];
    let mut n = 0;
    for word in args.split_ascii_whitespace() {
        if n == words.len() {
            return outln!("{LED_USAGE}");
        }
        words[n] = word;
        n += 1;
    }
    let w = &words[..n];
    // What to draw and where its colour (three words) starts in `w`.
    let draw = match w {
        [] => None,
        ["off"] => {
            led::off();
            None
        }
        ["delay", d] => match number(d) {
            Some(d) if d <= led::MAX_DELAY => {
                led::set_delay(d);
                None
            }
            _ => return outln!("led delay: 0 to {:#x} (IODMA clocks per sample minus 1)", led::MAX_DELAY),
        },
        ["all", ..] => Some((Draw::Range(0, led::LEDS - 1), 1)),
        ["group", ..] => Some((Draw::Range(0, led::FIRST_KEY - 1), 1)),
        ["keys", ..] => Some((Draw::Range(led::FIRST_KEY, led::FIRST_PIXEL - 1), 1)),
        ["display", ..] => Some((Draw::Range(led::FIRST_PIXEL, led::LEDS - 1), 1)),
        ["pixel", r, c, ..] => match (number(r), number(c)) {
            (Some(r), Some(c)) if (r as usize) < led::DISPLAY_ROWS && (c as usize) < led::DISPLAY_COLS => {
                let i = led::FIRST_PIXEL + r as usize * led::DISPLAY_COLS + c as usize;
                Some((Draw::Range(i, i), 3))
            }
            _ => return outln!("led pixel: row 0-11, column 0-15"),
        },
        ["text", _, _, _, lines @ ..] if !lines.is_empty() => match display::text(lines) {
            Ok(image) => Some((Draw::Picture(image), 1)),
            Err(e) => return outln!("led text: {e}"),
        },
        ["image", i, _, _, _] => match number(i).map(|i| display::vendor_image(i as usize)) {
            Some(Ok(image)) => Some((Draw::Picture(image), 2)),
            Some(Err(e)) => return outln!("led image: {e}"),
            None => return outln!("{LED_USAGE}"),
        },
        &[spec, ..] => {
            let (a, b) = spec.split_once('-').unwrap_or((spec, spec));
            match (number(a), number(b)) {
                (Some(a), Some(b)) => Some((Draw::Range(a as usize, b as usize), 1)),
                _ => return outln!("{LED_USAGE}"),
            }
        }
    };
    if let Some((draw, at)) = draw {
        let rgb = match w.get(at..at + 3) {
            Some(&[r, g, b]) => match (number(r), number(g), number(b)) {
                (Some(r), Some(g), Some(b)) if r <= 255 && g <= 255 && b <= 255 => [r as u8, g as u8, b as u8],
                _ => return outln!("{LED_USAGE}"),
            },
            _ => return outln!("{LED_USAGE}"),
        };
        let set = match draw {
            // A range takes exactly its colour; text has its lines after the colour.
            Draw::Range(_, _) if w.len() != at + 3 => return outln!("{LED_USAGE}"),
            Draw::Range(first, last) => led::set(first, last, rgb),
            Draw::Picture(image) => led::set_display(&image, rgb),
        };
        if let Err(e) = set {
            return outln!("led: {e}");
        }
        led::show();
    }
    let s = led::status();
    outln!(
        "led: {}; delay {} (+1 clocks of 24 MHz per sample); frames {}, done bit not seen {}",
        if s.on { "on (pins 4 and 17 high)" } else { "off" },
        s.delay,
        s.frames,
        s.timeouts
    );
}

/// The emulator's self-test (`SRF_SELFTEST`): test reports on a fixed schedule from each connection.
struct SelfTest {
    active: bool,
    /// The connect counter the schedule belongs to.
    connects: u32,
    /// Engine time of the next press or release.
    next: u32,
    /// The next report due is the release.
    release: bool,
    /// The press (and so its release) is the consumer usage.
    consumer: bool,
    presses: u32,
}

impl SelfTest {
    /// Volume Up, in the dongle's consumer range (usages 1–`0x2A0`).
    const CONSUMER: u16 = 0xE9;

    /// Queue the report that is due, if any; true after every fourth press (time for a progress line).
    fn step(&mut self, d: &mut srf::Device) -> bool {
        if !self.active || d.state() != srf::State::Connected {
            return false;
        }
        if d.stats.connects != self.connects {
            self.connects = d.stats.connects;
            self.next = d.connected_at().wrapping_add(95_000);
            self.release = false;
        }
        if (self.next.wrapping_sub(radio::timer()) as i32) > 0 {
            return false;
        }
        if self.release {
            d.queue(if self.consumer { srf::Report::Consumer(0) } else { srf::Report::Keyboard([0; 8]) });
            self.release = false;
            self.next = self.next.wrapping_add(185_000);
            return false;
        }
        self.consumer = self.presses % 3 == 2;
        d.queue(if self.consumer {
            srf::Report::Consumer(Self::CONSUMER)
        } else {
            srf::Report::Keyboard([0, 0, 4 + (self.presses % 20) as u8, 0, 0, 0, 0, 0])
        });
        self.release = true;
        self.presses += 1;
        self.next = self.next.wrapping_add(45_000);
        self.presses % 4 == 0
    }
}

/// Accepts both protocols on the boot keyboard and records its LED output report (`USB_LEDS`).
struct BootKeyboardRequests;

impl hid::RequestHandler for BootKeyboardRequests {
    fn set_report(&mut self, _id: ReportId, data: &[u8]) -> OutResponse {
        if let Some(&leds) = data.first() {
            USB_LEDS.store(leds, Ordering::Relaxed);
        }
        OutResponse::Accepted
    }

    fn get_protocol(&self) -> HidProtocolMode {
        if BOOT_PROTOCOL.load(Ordering::Relaxed) { HidProtocolMode::Boot } else { HidProtocolMode::Report }
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        BOOT_PROTOCOL.store(protocol == HidProtocolMode::Boot, Ordering::Relaxed);
        OutResponse::Accepted
    }
}

/// Bus events: a bus reset returns the boot keyboard to report protocol (USB HID 1.11, 7.2.6), and the suspend state
/// decides whether a key press triggers a remote wake-up. The host's state also decides whether the polling loop may
/// sleep (`power.rs`).
struct DeviceEvents;

impl Handler for DeviceEvents {
    fn enabled(&mut self, enabled: bool) {
        if !enabled {
            USB_RESET.store(false, Ordering::Relaxed);
            USB_CONFIGURED.store(false, Ordering::Relaxed);
        }
    }

    fn reset(&mut self) {
        BOOT_PROTOCOL.store(false, Ordering::Relaxed);
        // `embassy-usb` leaves the suspend state on a bus reset without calling `suspended(false)`, and the
        // configuration without calling `configured(false)`.
        SUSPENDED.store(false, Ordering::Relaxed);
        USB_RESET.store(true, Ordering::Relaxed);
        USB_CONFIGURED.store(false, Ordering::Relaxed);
    }

    fn configured(&mut self, configured: bool) {
        USB_CONFIGURED.store(configured, Ordering::Relaxed);
    }

    fn suspended(&mut self, suspended: bool) {
        SUSPENDED.store(suspended, Ordering::Relaxed);
        WAKE_REQUEST.store(false, Ordering::Relaxed);
    }
}

/// The M3 part of the console: HID, radio and power state in `info`, the `hid`, `nkro`, `radio`, `power`, `battery`,
/// `led`, `backlight` and `tilt` commands.
struct M3;

impl App for M3 {
    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        outln!(
            "hid: {} protocol, nkro {}, {}",
            if BOOT_PROTOCOL.load(Ordering::Relaxed) { "boot" } else { "report" },
            if NKRO_ON.load(Ordering::Relaxed) { "on" } else { "off" },
            if SUSPENDED.load(Ordering::Relaxed) { "suspended" } else { "not suspended" }
        );
        xip::cold(radio_status()).await;
        xip::cold(power::status()).await;
    }

    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        match cmd {
            "radio" => radio_command(args).await,
            "power" => xip::cold(power::command(args)).await,
            "battery" => xip::cold(battery::command(args)).await,
            "led" => xip::cold(led_command(args)).await,
            "backlight" => xip::cold(backlight::command(args)).await,
            "display" => xip::cold(dotmatrix::command(args)).await,
            "tilt" => xip::cold(tilt::command(args)).await,
            _ => return self.command(cmd, args.split_ascii_whitespace().next()).await,
        }
        true
    }

    async fn command(&self, cmd: &str, arg: Option<&str>) -> bool {
        let flag = match cmd {
            "hid" => &HID_ON,
            "nkro" => &NKRO_ON,
            _ => return false,
        };
        match arg {
            Some("on") => flag.store(true, Ordering::SeqCst),
            Some("off") => flag.store(false, Ordering::SeqCst),
            _ => {}
        }
        outln!("{cmd} {}", if flag.load(Ordering::SeqCst) { "on" } else { "off" });
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  hid on|off       HID reports (default on)\r\n\
  nkro on|off      NKRO bitmap instead of the 6-key boot report (default on)\r\n\
  radio [on|off]   key output: on = 2.4 GHz through the vendor dongle (pairing record of the vendor firmware; USB HID\r\n\
                   reports stay empty), off = USB; as Fn+4 / Fn+5, until the next reset (start-up: radio if\r\n\
                   paired); without an argument: output, state and counters\r\n\
  radio log        the last 64 connection events (time, channel, tries, anchor, PID, first try's result)\r\n\
  radio timer      the radio's timer and mtime against the USB frames over 1 s (ppm)\r\n\
  radio delay [US] the connection events' delay after anchor + interval (default 850 us, 0 to 20000; not stored)\r\n\
  radio tune [on|off] tune to the next event's channel ahead of the event (default on; not stored)\r\n\
  radio lead [off|US] an event's packet once more, US before its first try (default 0, 0 to 200; not stored)\r\n\
  radio gate [on|off] the radio's PHY clock off between transfers, as fw 1.13 (default off; not stored)\r\n\
  radio map [vendor|wide|CH...]  channel map (vendor 16/44/68, wide 8..76, or RF chs; disables AFH)\r\n\
  radio afh [on|off|probe]  automatic Adaptive Frequency Hopping (default on; probe now)\r\n\
  power [auto|off] idle sleep in wfi between the polling loop's passes: auto (default) = when the radio is the key\r\n\
                   output and no USB host is active, off = never (not stored); without an argument: counters\r\n\
  power test N     sleep for N seconds even with USB active (the console gets slower), then back to the mode\r\n\
  power cost       cycles of the loop's per-pass pieces (mtime read, critical section, battery poll, power decision)\r\n\
  power slow off|xtal|pll|volt|idle  sleeps of 2 ms or more without a USB host on the 24 MHz crystal: xtal = CPU\r\n\
                   only, pll = also the PLL off, volt = also core voltage level 6, idle = volt after 30 s without a\r\n\
                   key event, pll before (default off; not stored)\r\n\
  battery          one battery reading now (mV, codes, vendor %), ADC calibration, charger pins 2/25, history state\r\n\
  battery history [clear] the battery history: one entry a minute since start-up (mean of 4 readings, power mode,\r\n\
                   time in wfi, USB state, key output, pins), the last 1024 kept (17 h); clear empties it\r\n\
  led I[-J]|all|group|keys|display R G B   LEDs I..J (0-4 next to Esc, 5-88 keys, 89-280 display) to a colour\r\n\
                   (each 0 to 0x50) and send the chain; led pixel ROW COL R G B (display 12 x 16); led off: dark,\r\n\
                   enables low; led delay N: IODMA clocks per sample - 1 (default 3); led: state. Off until asked,\r\n\
                   RAM only\r\n\
  led text R G B LINE [LINE] up to 2 lines of 4 characters on the display (A-Z, 0-9, . - : % / + ! ? = _ < >)\r\n\
  led image N R G B fw 1.13's display image N (0 to 95), read from bank B\r\n\
  backlight [on|off]  the key lighting (default off; as Fn+Backspace); without an argument the state of both zones,\r\n\
                   idle, Caps Lock and the saves\r\n\
  backlight level N|mode N|custom|speed N|colour N|rainbow   level 0-5 (Fn+Up/Down), mode 0 (dark) to 20 or\r\n\
                   custom (Fn+\\), speed 0 (fastest) to 4 (Fn+Right/Left), colour 0-7 or rainbow (Fn+Enter)\r\n\
  backlight logo on|off|level N|mode N|speed N|colour N|rainbow   the five lights next to Esc (modes 0-4, 5 = Esc's\r\n\
                   colour; Fn+RShift, Fn+;, Fn+=/-, Fn+]/[, Fn+')\r\n\
  backlight I[-J]|all R G B   the custom mode's colour of key LEDs I..J (5-88), each 0 to 255 at full brightness\r\n\
  backlight paint R G B   the custom mode on; every key pressed takes this colour (not typed) until Esc or 60 s\r\n\
                   without a key; paint off ends it. Settings are saved in flash 5 s after the last change\r\n\
  tilt [up|down [MS]]  the tilt motor: a run for MS ms or to the estimated end, never past its limit (the time to\r\n\
                   the end from the position estimate, plus 1 s); tilt stop; without an argument: state, estimate,\r\n\
                   limits, last run and PWM registers. The tilt buttons run it while held, within the same limit\r\n\
  tilt travel UP_MS DOWN_MS  full travel times for the estimate (RAM only); tilt forget: position unknown\r\n"
    }
}

fn log_key_event(e: &matrix::Event, a: Action) {
    if !console::LOG_KEYS.load(Ordering::Relaxed) {
        return;
    }
    let mut l = Line::new();
    let _ = write!(l, "key ({},{}) {} {:?}", e.row, e.col, if e.down { "down" } else { "up" }, a);
    console::log_line(&l);
}

/// Run one USB session until the console requests a reboot, or until a high-speed session finds itself on a full-speed
/// link.
fn run_session(state: &'static StateStorage<USB_ENDPOINTS>, high_speed: bool) -> Request {
    let mut ep_out_buffer = [0u8; 1024];
    let driver = usb::Driver::new(state, &mut ep_out_buffer, high_speed);
    // A new session's host has yet to reset the bus.
    USB_RESET.store(false, Ordering::Relaxed);
    USB_CONFIGURED.store(false, Ordering::Relaxed);

    let mut config = UsbConfig::new(0x1209, 0x0001);
    config.manufacturer = Some("ctrl87 open firmware");
    config.product = Some("CTRL87 M3 (test)");
    config.serial_number = Some("M3");
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    config.supports_remote_wakeup = true;

    let mut config_descriptor = [0u8; 512];
    let mut bos_descriptor = [0u8; 256];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut boot_state = hid::State::new();
    let mut shared_state = hid::State::new();
    let mut cdc_state = cdc_acm::State::new();
    let mut boot_requests = BootKeyboardRequests;
    let mut device_events = DeviceEvents;
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    builder.handler(&mut device_events);
    let boot_config = hid::Config {
        report_descriptor: KeyboardReport::desc(),
        request_handler: Some(&mut boot_requests),
        poll_ms: 1,
        max_packet_size: 8,
        hid_subclass: hid::HidSubclass::Boot,
        hid_boot_protocol: hid::HidBootProtocol::Keyboard,
    };
    let mut boot_kbd = HidWriter::<_, 8>::new(&mut builder, &mut boot_state, boot_config);
    let shared_config = hid::Config {
        report_descriptor: keyboard::SHARED_REPORT_DESCRIPTOR,
        request_handler: None,
        poll_ms: 1,
        max_packet_size: 32,
        hid_subclass: hid::HidSubclass::No,
        hid_boot_protocol: hid::HidBootProtocol::None,
    };
    let mut shared = HidWriter::<_, 32>::new(&mut builder, &mut shared_state, shared_config);
    let cdc = CdcAcmClass::new(&mut builder, &mut cdc_state, if high_speed { 512 } else { 64 });
    let mut device = builder.build();

    let run_device = async {
        loop {
            device.run_until_suspend().await;
            let wake = poll_fn(|cx| {
                if WAKE_REQUEST.swap(false, Ordering::Relaxed) {
                    Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            });
            if let Either::Second(()) = select(device.wait_resume(), wake).await {
                // Fails if the host has not enabled remote wake-up; the key press is then dropped.
                let _ = device.remote_wakeup().await;
            }
        }
    };

    let keys = RefCell::new(Keyboard::new());
    // `mtime` of the next matrix scan, for the idle sleep (`u64::MAX`: none due).
    let next_scan = Cell::new(0u64);

    // GPIO mode: a scan every `SCAN_PERIOD_US`. Hardware mode (`kscan`): `matrix::scan` only reads what the block
    // reported, on every pass; the idle sleep wakes for it on the block's interrupt or when a release falls due.
    let scan = async {
        let period = (rt::mtime_hz() / 1_000_000 * matrix::SCAN_PERIOD_US) as u64;
        let mut last_tick = rt::mtime();
        next_scan.set(last_tick + period);
        // The boot report and consumer usage last queued for the radio.
        let mut radio_report = [0u8; 8];
        let mut radio_consumer = 0u16;
        loop {
            console::LOOPS.fetch_add(1, Ordering::Relaxed);
            match SCAN_SELFTEST.load(Ordering::Relaxed) {
                1 => {
                    console::LOG_KEYS.store(true, Ordering::Relaxed);
                    SCAN_SELFTEST.store(2, Ordering::Relaxed);
                }
                3 => {
                    matrix::request_mode(None, None);
                    SCAN_SELFTEST.store(4, Ordering::Relaxed);
                }
                5 => {
                    matrix::request_mode(Some(kscan::Pads::Vendor), None);
                    SCAN_SELFTEST.store(6, Ordering::Relaxed);
                }
                _ => {}
            }
            match LED_SELFTEST.load(Ordering::Relaxed) {
                1 => {
                    use ctrl87_fw::led;
                    let _ = led::set(5, 5, [0x10, 0x20, 0x30]);
                    let _ = led::set(280, 280, [1, 2, 3]);
                    led::show();
                    LED_SELFTEST.store(2, Ordering::Relaxed);
                }
                v @ (3 | 5) => {
                    use ctrl87_fw::{display, led};
                    let (image, rgb) = if v == 3 {
                        (display::text(&["M3", "0.20"]), [0x10, 0, 0])
                    } else {
                        (display::vendor_image(17), [0, 0x10, 0])
                    };
                    if let Ok(image) = image {
                        let _ = led::set_display(&image, rgb);
                        led::show();
                    }
                    LED_SELFTEST.store(v + 1, Ordering::Relaxed);
                }
                7 => {
                    use ctrl87_fw::led;
                    let sample = battery::Sample { power: false, full: false, cell_mv: Some(3990) };
                    let (image, rgb) = screen::gauge_picture(&sample, true);
                    let _ = led::set_display(&image, rgb);
                    led::show();
                    LED_SELFTEST.store(8, Ordering::Relaxed);
                }
                v @ (9 | 11) => {
                    // The display's modes (dotmatrix.rs): mode 2's first frame, or mode 4's custom picture.
                    dotmatrix::selftest(if v == 9 { 2 } else { 4 });
                    LED_SELFTEST.store(v + 1, Ordering::Relaxed);
                }
                _ => {}
            }
            let hw = matrix::hw();
            if !hw && rt::mtime().wrapping_sub(last_tick) < period {
                yield_now().await;
                continue;
            }
            last_tick = rt::mtime();
            next_scan.set(last_tick + period);
            let radio_output = RADIO_OUTPUT.load(Ordering::Relaxed);
            let mut pressed = false;
            // Fn+4 / Fn+5 pressed: the key output requested (true = the radio).
            let mut request = None;
            let mut kb = keys.borrow_mut();
            matrix::scan(|e| {
                backlight::key_event(&e);
                power::key_event();
                dotmatrix::key_event(&e);
                if backlight::paint_key(&e) {
                    return;
                }
                let a = kb.event(&e);
                if e.down && SUSPENDED.load(Ordering::Relaxed) && !radio_output {
                    WAKE_REQUEST.store(true, Ordering::Relaxed);
                }
                match a {
                    Action::Vendor(f, _) => {
                        match f {
                            keymap::VENDOR_OUTPUT_RADIO if e.down => request = Some(true),
                            keymap::VENDOR_OUTPUT_USB if e.down => request = Some(false),
                            keymap::VENDOR_ALERT_DISMISS => alert::key(e.down),
                            _ => {}
                        }
                        backlight::vendor_key(f, e.down);
                        dotmatrix::vendor_key(f, e.down);
                        tilt::key(f, e.down);
                    }
                    Action::Battery if e.down => screen::gauge(),
                    _ => {}
                }
                pressed |= e.down;
                log_key_event(&e, a);
            });
            if matrix::hw() {
                next_scan.set(match matrix::next_release() {
                    // The release is due `us` from now (0 if already due: scan again on the next pass).
                    Some(due) => {
                        let us = (due.wrapping_sub(matrix::now_us()) as i32).max(0) as u64;
                        rt::mtime() + us * (rt::mtime_hz() / 1_000_000).max(1) as u64
                    }
                    None if matrix::mode_pending() => last_tick + period,
                    None => u64::MAX,
                });
            }
            // Over the radio: the boot report (independent of `nkro`) and the consumer usage on every change, and a
            // key press restarts connecting after the connect window ended. The self-test sends its own reports.
            let (report, consumer) = if radio_output { (kb.boot_report(), kb.consumer()) } else { ([0; 8], 0) };
            drop(kb);
            RADIO_KEYS_HELD.store(report != [0; 8] || consumer != 0, Ordering::Relaxed);
            let changed = report != radio_report || consumer != radio_consumer;
            if radio_output && SRF_SELFTEST.load(Ordering::Relaxed) == 0 && (pressed || changed) {
                with_link(|l| {
                    if pressed {
                        l.device.wake(&l.radio);
                    }
                    if report != radio_report {
                        l.device.queue(srf::Report::Keyboard(report));
                    }
                    if consumer != radio_consumer {
                        l.device.queue(srf::Report::Consumer(consumer));
                    }
                });
            }
            radio_report = report;
            radio_consumer = consumer;
            if let Some(radio) = request {
                if let Some(l) = switch_output(radio, if radio { Why::Fn4 } else { Why::Fn5 }) {
                    console::log_line(&l);
                }
                screen::output();
            }
            yield_now().await;
        }
    };

    // The radio link: one step per pass (at most one exchange of about 0.3 ms), and the emulator's self-test.
    let radio_link = async {
        let mut test = SelfTest { active: false, connects: 0, next: 0, release: false, consumer: false, presses: 0 };
        loop {
            match SRF_SELFTEST.load(Ordering::Relaxed) {
                1 => {
                    let mut l = Line::new();
                    match output_radio(Why::SelfTest) {
                        Ok(p) => {
                            let _ = write!(l, "srf selftest: radio on, prefix {:02x}", p.prefix());
                            test.active = true;
                            SRF_SELFTEST.store(2, Ordering::Relaxed);
                        }
                        Err(e) => {
                            let _ = write!(l, "srf selftest: radio stays off: {}", kv_error(e));
                            SRF_SELFTEST.store(0x80, Ordering::Relaxed);
                        }
                    }
                    console::log_line(&l);
                }
                3 => {
                    test.active = false;
                    SRF_SELFTEST.store(4, Ordering::Relaxed);
                    if let Some(l) = switch_output(false, Why::SelfTest) {
                        console::log_line(&l);
                    }
                }
                _ => {}
            }
            if RADIO_ON.load(Ordering::Relaxed) {
                let (event, progress, stats) = with_link(|l| {
                    let progress = test.step(&mut l.device);
                    (l.device.poll(&l.radio), progress, l.device.stats)
                });
                if let Some(e) = event {
                    if let srf::Event::Closed { .. } = e {
                        radio_off();
                    }
                    log_radio_event(e, &stats);
                }
                if RADIO_ON.load(Ordering::Relaxed) && SRF_SELFTEST.load(Ordering::Relaxed) == 0 {
                    afh_step(event);
                }
                // The host's vendor request, if one came with the last answer: the reply goes out like a report.
                if let Some(request) = with_link(|l| l.device.take_vendor_request()) {
                    let charge = battery::status();
                    with_link(|l| {
                        let reply = vendor_reply(l, request, charge);
                        l.device.queue(srf::Report::Vendor(reply));
                    });
                }
                if progress {
                    let mut l = Line::new();
                    let _ = write!(l, "srf selftest: ");
                    write_stats(&mut l, &stats);
                    console::log_line(&l);
                }
            }
            yield_now().await;
        }
    };

    let nkro_active = || NKRO_ON.load(Ordering::Relaxed) && !BOOT_PROTOCOL.load(Ordering::Relaxed);
    let hid_on = || HID_ON.load(Ordering::Relaxed) && !RADIO_OUTPUT.load(Ordering::Relaxed);

    // Each interface has its own writer, so that a host that never polls one of them (a BIOS ignores interface 1)
    // does not hold up the other. A report is rebuilt only when its inputs moved (the key state, the key output, HID
    // on/off, NKRO, the protocol): building one walks every key, which took about 2500 cycles per pass when done on
    // every pass.
    let report_inputs = || (keys.borrow().changes(), hid_on(), nkro_active());
    let boot_reports = async {
        loop {
            boot_kbd.ready().await;
            let mut last = [0u8; 8];
            let mut seen = None;
            loop {
                let inputs = report_inputs();
                if seen != Some(inputs) {
                    let (_, hid, nkro) = inputs;
                    let report = if hid && !nkro { keys.borrow().boot_report() } else { [0u8; 8] };
                    if report != last {
                        if boot_kbd.write(&report).await.is_err() {
                            break;
                        }
                        last = report;
                    }
                    seen = Some(inputs);
                }
                yield_now().await;
            }
        }
    };

    let shared_reports = async {
        loop {
            shared.ready().await;
            let mut last_nkro = keyboard::NKRO_EMPTY;
            let mut last_consumer = [keyboard::CONSUMER_REPORT_ID, 0, 0];
            let mut seen = None;
            loop {
                let inputs = report_inputs();
                if seen != Some(inputs) {
                    let (_, hid, nkro_on) = inputs;
                    let (nkro, consumer) = {
                        let kb = keys.borrow();
                        let nkro = if hid && nkro_on { kb.nkro_report() } else { keyboard::NKRO_EMPTY };
                        let consumer = if hid { kb.consumer_report() } else { [keyboard::CONSUMER_REPORT_ID, 0, 0] };
                        (nkro, consumer)
                    };
                    if nkro != last_nkro {
                        if shared.write(&nkro).await.is_err() {
                            break;
                        }
                        last_nkro = nkro;
                    }
                    if consumer != last_consumer {
                        if shared.write(&consumer).await.is_err() {
                            break;
                        }
                        last_consumer = consumer;
                    }
                    seen = Some(inputs);
                }
                yield_now().await;
            }
        }
    };

    // Last in each pass, after every task has run: a battery history entry when one is due and the radio is clear;
    // every `BEAT_MS` the crash record's heartbeat, the watchdog and the alert; then the idle sleep, up to the next
    // matrix scan, lighting frame or end of a tilt run at most.
    let idle = async {
        let mut next_beat = 0u64;
        let mut tilt_test = false;
        loop {
            battery::poll();
            screen::poll();
            if BACKLIGHT_SELFTEST.load(Ordering::Relaxed) == 1 && backlight::selftest() {
                BACKLIGHT_SELFTEST.store(2, Ordering::Relaxed);
            }
            backlight::poll();
            dotmatrix::poll();
            tilt::poll();
            if TILT_SELFTEST.load(Ordering::Relaxed) == 1 {
                if !tilt_test {
                    tilt::selftest_start();
                    tilt_test = true;
                } else if !tilt::running() {
                    TILT_SELFTEST.store(2, Ordering::Relaxed);
                }
            }
            let now = rt::mtime();
            if now >= next_beat {
                next_beat = now + BEAT_MS * rt::mtime_hz() as u64 / 1000;
                crash::heartbeat();
                wdt::feed();
                alert::poll();
                match CRASH_SELFTEST.load(Ordering::Relaxed) {
                    1 => crash::test_trap(),
                    2 => crash::test_panic(),
                    _ => {}
                }
            }
            let wake = backlight::wake_at().min(dotmatrix::wake_at()).min(tilt::wake_at());
            power::idle(next_scan.get().min(wake));
            yield_now().await;
        }
    };

    let keyboard = join(scan, join(radio_link, join(boot_reports, shared_reports)));
    let session = join5(run_device, console::serve(cdc, &M3), keyboard, usb::poll_interrupts(state), idle);
    // The session is polled on every pass: its state machine goes into xip::Hot's poll in SRAM, not into `run_session`'s in XIP.
    match block_on(xip::hot(select(session, console::wait_request()))) {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".sram.text.main")]
extern "C" fn main() -> ! {
    // First: how the previous run ended (the crash record), and a watchdog that the reset left running stopped.
    crash::start();
    xip::early_start();
    main_xip()
}

/// Everything after the SRAM-only start-up; runs from XIP by default (`link.x`).
#[inline(never)]
fn main_xip() -> ! {
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: ");
    matrix::describe(&mut l);
    console::log_line(&l);
    crash::report(console::log_line);

    // The vendor's early init clears the USB clock register before anything else; the switch refuses to run while a
    // clock it does not handle runs from the PLL.
    soc::usb_clock_reset();
    let mut l = Line::new();
    let _ = write!(l, "160 MHz:");
    let mut high_speed = clock::switch_to_160mhz(&mut l).is_ok();
    if !high_speed {
        let _ = write!(l, "; staying at 24 MHz, USB full speed");
    }
    console::log_line(&l);

    // The key output at start-up, after the Esc check (`xip::early_start`): the radio when the vendor firmware's
    // pairing record is there (as fw 1.13 in 2.4 GHz mode), else USB. Before the USB pull-up (`run_session`), so the
    // radio's start (two calibrations) does not delay the enumeration.
    if let Some(l) = switch_output(true, Why::Startup) {
        console::log_line(&l);
    }

    let mut l = Line::new();
    let _ = match wdt::start(WATCHDOG_MS) {
        Ok(s) => write!(l, "watchdog: on, timeout {} ms (top {}, clock {} Hz as measured)", s.timeout_ms, s.top, s.rate_hz),
        Err(e) => write!(l, "watchdog: off ({e:?})"),
    };
    console::log_line(&l);

    // The key scan: the `kscan` block, which the polling loop's first scans switch to once no key is closed (the Esc
    // check in `xip::early_start` scanned by GPIO). `scan gpio` on the console goes back until the next reset.
    matrix::request_mode(Some(kscan::Pads::Vendor), None);

    backlight::load();
    tilt::load();
    battery::load();

    let mut session = 0;
    loop {
        let request = run_session(&OTG_STATES[session], high_speed);
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            // Until the next reset: a later move to a high-speed port does not reset the chip (it runs on battery).
            // The flag is cleared, or the full-speed session would end at once and the loop would build it again
            // on a driver state whose endpoints are taken: a panic in `endpoint_in` (seen on 2026-11-17 when the
            // PC restarted). The full-speed session never sets it (`usb.rs`), so each state is used once.
            Request::FullSpeed if session == 0 => {
                console::log(b"full-speed link: reconnecting with full-speed descriptors\r\n");
                usb::FULL_SPEED_LINK.store(false, Ordering::Relaxed);
                high_speed = false;
                session = 1;
            }
            Request::FullSpeed | Request::None => {}
        }
    }
}
