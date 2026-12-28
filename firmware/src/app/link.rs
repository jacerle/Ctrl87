//! 2.4 GHz SmartRF wireless link, AFH controller integration, host battery replies, and `radio` console commands,
//! shared between `ctrl87-m3` and `ctrl87-rmk`.

#[cfg(any(feature = "feat-radio", feature = "feat-ble"))]
use core::cell::RefCell;
#[cfg(feature = "feat-radio")]
use core::fmt::Write;
#[cfg(feature = "feat-radio")]
use core::sync::atomic::AtomicU8;
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(any(feature = "feat-radio", feature = "feat-ble"))]
use critical_section::Mutex;
#[cfg(any(feature = "feat-radio", feature = "feat-ble"))]
use embassy_futures::yield_now;

#[cfg(feature = "feat-radio")]
use super::{SRF_SELFTEST, battery, power};
#[cfg(feature = "feat-radio")]
use crate::console::{self, Line};
#[cfg(all(not(feature = "feat-radio"), feature = "feat-ble", feature = "rmk"))]
use crate::console;
#[cfg(any(feature = "feat-radio", feature = "feat-ble"))]
use crate::radio::{self, Board};
#[cfg(feature = "feat-ble")]
use crate::ble_ll;
#[cfg(feature = "feat-radio")]
use crate::{afh, rt, srf, xip};

/// The radio is running (engine on, link polled): from `radio_on` until `radio_off`, which may come after the output
/// went back to USB (closing: the releases and the disconnect request still go out).
pub static RADIO_ON: AtomicBool = AtomicBool::new(false);
/// The BLE baseband is active (mutually exclusive with SmartRF `RADIO_ON`).
pub static BLE_ON: AtomicBool = AtomicBool::new(false);
/// A graceful BLE terminate (`LL_TERMINATE_IND`) is draining before `ble_off()` stops the baseband.
pub static BLE_CLOSING: AtomicBool = AtomicBool::new(false);
/// The key output is the radio: key reports go there, USB HID reports stay empty.
pub static RADIO_OUTPUT: AtomicBool = AtomicBool::new(false);
/// At least one key or consumer button is currently held in radio mode (prevents AFH switching mid-hold).
pub static RADIO_KEYS_HELD: AtomicBool = AtomicBool::new(false);
/// Why the key output is what it is (`Why`).
#[cfg(feature = "feat-radio")]
static OUTPUT_WHY: AtomicU8 = AtomicU8::new(Why::Startup as u8);

/// What switched the key output.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Why {
    Startup,
    Fn4,
    Fn5,
    Console,
    SelfTest,
}

#[cfg(feature = "feat-radio")]
const WHY: [&str; 5] = ["start-up", "Fn+4", "Fn+5", "console", "self-test"];

/// The radio and the SmartRF device link. Only the polling loop's tasks use it, one at a time (no interrupts).
#[cfg(feature = "feat-radio")]
pub(super) struct Link {
    pub(super) radio: radio::Radio,
    pub(super) device: srf::Device,
    afh: afh::Controller,
    /// Runtime defaults have been populated (keeps `LINK` in `.bss`, saving ~3.1 KiB of Bank A flash LMA).
    inited: bool,
    /// The vendor's early step (`radio::early_setup`) has run: once, before the first start.
    early_done: bool,
    /// The host's vendor session (`vendor_reply`), the requests answered since start-up and the last reply.
    vendor_session: bool,
    vendor_requests: u32,
    vendor_last: [u8; 10],
}

#[cfg(feature = "feat-ble")]
struct BlePair {
    ble: ble_ll::BleLl,
    hci: ble_ll::HciBridge,
    #[cfg(not(feature = "feat-radio"))]
    radio: radio::Radio,
    #[cfg(not(feature = "feat-radio"))]
    early_done: bool,
}

// Placed in `.bss` (zeroed by `_start` before `main`, `RefCell` borrow flag `0` = unused, `Mode::Off` = `0`,
// `Option` discriminant `0` = `None`), saving 9.6 KiB of flash LMA in bank A!
#[cfg(feature = "feat-ble")]
static BLE: Mutex<RefCell<BlePair>> = Mutex::new(RefCell::new(BlePair {
    ble: ble_ll::BleLl::new(),
    hci: ble_ll::HciBridge::new(),
    #[cfg(not(feature = "feat-radio"))]
    radio: radio::Radio::zeroed(),
    #[cfg(not(feature = "feat-radio"))]
    early_done: false,
}));

#[cfg(feature = "feat-radio")]
static LINK: Mutex<RefCell<Link>> = Mutex::new(RefCell::new(Link {
    radio: radio::Radio::zeroed(),
    device: srf::Device::zeroed(),
    afh: afh::Controller::zeroed(),
    inited: false,
    early_done: false,
    vendor_session: false,
    vendor_requests: 0,
    vendor_last: [0; 10],
}));

#[cfg(feature = "feat-radio")]
#[inline(never)]
fn init_link(l: &mut Link) {
    l.radio.init_defaults(true, true);
    l.device.init_defaults();
    l.afh.init_defaults(srf::CHANNEL_MAP_VENDOR);
    l.inited = true;
}

#[cfg(feature = "feat-radio")]
pub(super) fn with_link<R>(f: impl FnOnce(&mut Link) -> R) -> R {
    critical_section::with(|cs| {
        let mut l = LINK.borrow_ref_mut(cs);
        if !l.inited {
            init_link(&mut l);
        }
        f(&mut l)
    })
}

#[cfg(feature = "feat-ble")]
fn with_ble<R>(f: impl FnOnce(&mut BlePair) -> R) -> R {
    critical_section::with(|cs| f(&mut BLE.borrow_ref_mut(cs)))
}
pub fn radio_output() -> bool {
    RADIO_OUTPUT.load(Ordering::Relaxed)
}

pub fn radio_on_flag() -> bool {
    RADIO_ON.load(Ordering::Relaxed)
}

pub fn host_leds() -> Option<u8> {
    #[cfg(feature = "feat-radio")]
    { with_link(|l| l.device.host_leds()) }
    #[cfg(not(feature = "feat-radio"))]
    { None }
}

pub fn set_keys_held(held: bool) {
    RADIO_KEYS_HELD.store(held, Ordering::Relaxed);
}

pub fn wake() {
    #[cfg(feature = "feat-radio")]
    with_link(|l| l.device.wake(&l.radio));
}

#[cfg(feature = "feat-radio")]
pub fn wake_and_queue(pressed: bool, kbd: Option<[u8; 8]>, consumer: Option<u16>) {
    with_link(|l| {
        if pressed {
            l.device.wake(&l.radio);
        }
        if let Some(report) = kbd {
            l.device.queue(srf::Report::Keyboard(report));
        }
        if let Some(usage) = consumer {
            l.device.queue(srf::Report::Consumer(usage));
        }
    });
}

#[cfg(feature = "feat-radio")]
pub fn queue_report(report: srf::Report) {
    with_link(|l| l.device.queue(report));
}

/// Vendor commands on the dongle's interface 1 (docs/hardware.md, "Battery status to the host"): `AA`, the command,
/// then data; a reply repeats the request with the status in byte 7 (`VENDOR_DONE`, or `VENDOR_REFUSED` as fw 1.13
/// for a command outside a session or one we do not have).
#[cfg(feature = "feat-radio")]
const VENDOR_START: u8 = 0x10;
#[cfg(feature = "feat-radio")]
const VENDOR_STOP: u8 = 0x11;
#[cfg(feature = "feat-radio")]
const VENDOR_BATTERY: u8 = 0x30;
#[cfg(feature = "feat-radio")]
const VENDOR_DONE: u8 = 0x55;
#[cfg(feature = "feat-radio")]
const VENDOR_REFUSED: u8 = 15;

/// The reply to a vendor request, as fw 1.13 gives it (`0x1302564C`): `0x10` starts a session, `0x11` ends it, and
/// within one `0x30` gives the charge (%) in byte 8 and the charger state (0 on battery, 1 charging, 2 full) in byte 9
/// (`charge`, from `battery::status`; refused before the first reading).
#[cfg(feature = "feat-radio")]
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
    l.vendor_last.copy_from_slice(&reply[..10]);
    reply
}

/// `radio on`: the keyboard's radio start as the vendor runs it (fw 1.13: the early step once, then the PHY start at
/// 2 Mbit/s and at 4 Mbit/s, both on channel 24 in the transmit direction), then connect requests with the pairing
/// record from the vendor's KV store. Blocks for the two starts (the calibrations). Without a valid record nothing is
/// started.
#[cfg(feature = "feat-radio")]
#[inline(never)]
fn radio_on() -> Result<srf::PairInfo, srf::KvError> {
    if BLE_ON.load(Ordering::Relaxed) {
        ble_off();
    }
    let pair = srf::PairInfo::load()?;
    with_link(|l| {
        if !l.early_done {
            radio::early_setup(Board::Keyboard);
            l.early_done = true;
        }
        l.radio.start(2, 24, false, Board::Keyboard);
        l.radio.start(4, 24, false, Board::Keyboard);
        l.device.start(&l.radio, pair);
    });
    #[cfg(feature = "rmk")]
    console::reset_rf_tunnel();
    power::radio_started();
    RADIO_ON.store(true, Ordering::Relaxed);
    Ok(pair)
}

/// Start 2.4 GHz dongle pairing on pipe 6 (`PAIR_BASE` / `0xF4`), switching key output to 2.4 GHz.
#[cfg(feature = "feat-radio")]
#[inline(never)]
pub fn start_pairing(why: Why) -> Line {
    let mut l = Line::new();
    let Some(addr) = srf::PairInfo::device_addr() else {
        let _ = write!(l, "radio pair: eFuse read failed");
        return l;
    };
    if BLE_ON.load(Ordering::Relaxed) {
        ble_off();
    }
    let was_on = RADIO_ON.load(Ordering::Relaxed);
    with_link(|lnk| {
        if !was_on {
            if !lnk.early_done {
                radio::early_setup(Board::Keyboard);
                lnk.early_done = true;
            }
            lnk.radio.start(2, 24, false, Board::Keyboard);
            lnk.radio.start(4, 24, false, Board::Keyboard);
        }
        lnk.device.start_pairing(&lnk.radio, addr);
    });
    if !was_on {
        power::radio_started();
    }
    RADIO_ON.store(true, Ordering::Relaxed);
    RADIO_OUTPUT.store(true, Ordering::Relaxed);
    OUTPUT_WHY.store(why as u8, Ordering::Relaxed);
    let _ = write!(l, "radio: pairing ({}, addr {addr:08x}; unplug & replug dongle)", WHY[why as usize]);
    l
}

#[cfg(feature = "feat-ble")]
#[inline(never)]
pub fn ble_on() {
    BLE_CLOSING.store(false, Ordering::Relaxed);
    if BLE_ON.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(feature = "feat-radio")]
    if RADIO_ON.load(Ordering::Relaxed) || RADIO_OUTPUT.load(Ordering::Relaxed) {
        RADIO_OUTPUT.store(false, Ordering::Relaxed);
        radio_off();
    }
    critical_section::with(|cs| {
        let b = &mut *BLE.borrow_ref_mut(cs);
        #[cfg(feature = "feat-radio")]
        {
            let mut l = LINK.borrow_ref_mut(cs);
            if !l.early_done {
                radio::early_setup(Board::Keyboard);
                l.early_done = true;
            }
            b.ble.start_baseband(&mut l.radio);
        }
        #[cfg(not(feature = "feat-radio"))]
        {
            if !b.early_done {
                b.radio.init_defaults(true, true);
                radio::early_setup(Board::Keyboard);
                b.early_done = true;
            }
            b.ble.start_baseband(&mut b.radio);
        }
        b.hci.drain_ll_events(&mut b.ble);
    });
    BLE_ON.store(true, Ordering::Relaxed);
    super::power::ble_activity();
}

#[cfg(not(feature = "feat-ble"))]
pub fn ble_on() {}

/// Request a graceful BLE shutdown: if connected, queue `LL_TERMINATE_IND(0x13)` so the host sees an immediate
/// clean disconnect on the next connection event (`poll_step` finishes `ble_off()` once `Mode::Connected` exits).
#[cfg(feature = "feat-ble")]
#[inline(never)]
pub fn ble_close() {
    if !BLE_ON.load(Ordering::Relaxed) {
        return;
    }
    let closing = with_ble(|b| {
        b.ble.set_adv_enable(false);
        let conn = b.ble.disconnect(0x13);
        b.hci.drain_ll_events(&mut b.ble);
        conn
    });
    if closing {
        BLE_CLOSING.store(true, Ordering::Relaxed);
        super::power::ble_activity();
    } else {
        ble_off();
    }
}

#[cfg(not(feature = "feat-ble"))]
pub fn ble_close() {}

#[cfg(feature = "feat-ble")]
#[inline(never)]
pub fn ble_off() {
    BLE_CLOSING.store(false, Ordering::Relaxed);
    if !BLE_ON.swap(false, Ordering::Relaxed) {
        return;
    }
    with_ble(|b| {
        b.ble.stop();
        b.hci.drain_ll_events(&mut b.ble);
    });
}

#[cfg(not(feature = "feat-ble"))]
pub fn ble_off() {}

pub fn ble_on_flag() -> bool {
    BLE_ON.load(Ordering::Relaxed)
}

#[cfg(feature = "feat-ble")]
pub fn set_ble_slot_addr(slot: u8) -> [u8; 6] {
    let addr = ble_ll::addr_for_slot(slot.min(2));
    with_ble(|b| b.ble.set_random_addr(addr));
    addr
}

pub fn ble_next_deadline_us() -> Option<i32> {
    #[cfg(feature = "feat-ble")]
    {
        if !BLE_ON.load(Ordering::Relaxed) {
            return None;
        }
        with_ble(|b| b.ble.next_deadline_us())
    }
    #[cfg(not(feature = "feat-ble"))]
    { None }
}

/// Snapshot of BLE baseband & HCI state for `power::idle`.
#[derive(Clone, Copy)]
pub struct BleSleepState {
    /// True if BLE is in Advertising or Connected mode (IRQ 53 wake applies).
    pub active: bool,
    /// True if BLE has pending HCI/LL work, is closing, or has no ET armed yet (do not sleep).
    pub busy: bool,
    /// Microseconds until the next scheduled BLE RF event (`None` in Off/Idle or when busy).
    pub deadline_us: Option<i32>,
}

pub fn ble_sleep_state() -> BleSleepState {
    #[cfg(feature = "feat-ble")]
    {
        if !BLE_ON.load(Ordering::Relaxed) {
            return BleSleepState { active: false, busy: false, deadline_us: None };
        }
        if BLE_CLOSING.load(Ordering::Relaxed) {
            return BleSleepState { active: true, busy: true, deadline_us: None };
        }
        with_ble(|b| {
            let active = matches!(b.ble.mode, ble_ll::Mode::Advertising | ble_ll::Mode::Connected);
            let has_work = b.hci.has_c2h() || b.ble.has_pending_c2h();
            let busy = has_work || (active && !b.ble.is_et_armed());
            let deadline_us = if active && !busy { b.ble.next_deadline_us() } else { None };
            BleSleepState { active, busy, deadline_us }
        })
    }
    #[cfg(not(feature = "feat-ble"))]
    {
        BleSleepState { active: false, busy: false, deadline_us: None }
    }
}
#[cfg(feature = "feat-radio")]
#[inline(never)]
fn radio_off() {
    RADIO_ON.store(false, Ordering::Relaxed);
    #[cfg(feature = "rmk")]
    console::reset_rf_tunnel();
    with_link(|l| {
        l.device.stop();
        let restore = l.afh.on_stop();
        l.device.set_channel_map(restore);
        l.radio.stop();
    });
}

#[cfg(feature = "feat-radio")]
pub fn set_initial_afh_map(map: [u8; 5]) {
    with_link(|l| {
        l.afh.set_initial_map(map);
        l.device.set_channel_map(map);
    });
}

pub fn afh_active_map() -> [u8; 5] {
    #[cfg(feature = "feat-radio")]
    { with_link(|l| l.afh.active_map()) }
    #[cfg(not(feature = "feat-radio"))]
    { [0; 5] }
}

/// Make the radio the key output (a no-op if it is): `radio_on`, restarted if the radio is still closing.
#[cfg(feature = "feat-radio")]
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
#[cfg(feature = "feat-radio")]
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
#[cfg(feature = "feat-radio")]
#[inline(never)]
pub fn switch_output(radio: bool, why: Why) -> Option<Line> {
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

#[cfg(feature = "feat-radio")]
fn kv_error(e: srf::KvError) -> &'static str {
    match e {
        srf::KvError::Flash => "the flash could not be read",
        srf::KvError::NotFound => "no pairing record (hold Fn+4 for 3 s or run 'radio pair')",
        srf::KvError::Invalid => "the /srf/pair_info record is not valid",
    }
}

#[inline(never)]
#[cfg(feature = "feat-radio")]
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

#[cfg(all(feature = "feat-radio", feature = "diag-logs"))]
fn log_radio_event(e: srf::Event, s: &srf::Stats) {
    let mut l = Line::new();
    let _ = write!(
        l,
        "radio: {}; ",
        match e {
            srf::Event::Paired(_) => "paired, connecting",
            srf::Event::PairFailed => "no pair response for 60 s",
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

#[cfg(all(feature = "feat-radio", not(feature = "diag-logs")))]
#[inline]
fn log_radio_event(_e: srf::Event, _s: &srf::Stats) {}

#[cfg(feature = "feat-radio")]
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

#[cfg(all(feature = "feat-radio", feature = "diag-logs"))]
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
            afh::Reason::BurstStall { consec } => {
                write!(l, "afh: {consec} consecutive failed events, probing wide")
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

#[cfg(all(feature = "feat-radio", not(feature = "diag-logs")))]
#[inline]
fn log_afh_action(_a: &afh::Action) {}

#[cfg(all(feature = "feat-radio", feature = "diag-logs"))]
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

#[cfg(all(feature = "feat-radio", not(feature = "diag-logs")))]
#[inline]
fn log_afh_event(_e: afh::LogEvent) {}

#[cfg(feature = "feat-radio")]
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

/// [M3 only] The radio's state and counters on the console (`radio`, `info`); RMK uses `radio_status_rmk`.
#[cfg(feature = "feat-radio")]
pub async fn radio_status() {
    let output = if RADIO_OUTPUT.load(Ordering::Relaxed) { "radio" } else { "USB" };
    outln!("output: {output} (since {})", WHY[OUTPUT_WHY.load(Ordering::Relaxed) as usize]);
    if !RADIO_ON.load(Ordering::Relaxed) {
        return outln!("radio off");
    }
    let (state, pair, channel, queued, stats, counts, tries, rate, vendor, afh_info) = with_link(|l| {
        let d = &l.device;
        let vendor = (l.vendor_requests, l.vendor_last);
        let afh_info = (l.afh.enabled(), l.afh.phase(), l.afh.active_map(), l.afh.probes(), l.afh.switches());
        (
            d.state(),
            d.pair(),
            d.channel(),
            d.queued(),
            d.stats,
            *d.channel_counts(),
            *d.try_stats(),
            l.radio.rate,
            vendor,
            afh_info,
        )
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

/// `radio log`: the last connection events, oldest first (`srf::LogEntry`).
#[cfg(feature = "feat-radio")]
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

/// `radio timer`: the engine's µs timer (`0xA0200090`) and `mtime` against USB (micro)frames over ~1 s, in ppm.
#[cfg(feature = "feat-radio")]
async fn radio_timer() {
    if !RADIO_ON.load(Ordering::Relaxed) {
        return outln!("radio timer: the radio is off (the engine's timer runs while it is on)");
    }
    const DSTS: usize = crate::soc::USB_OTG + 0x808;
    let frame = || crate::soc::read(DSTS) >> 8 & 0x3FFF;
    let frame_ns: u64 = if crate::soc::read(DSTS) >> 1 & 3 == 0 { 125_000 } else { 1_000_000 };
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

/// `radio delay [US]`: show or set the event delay (`srf::Device::set_event_delay`).
#[cfg(feature = "feat-radio")]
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

/// `radio tune [on|off]`: show or set tuning ahead (`srf::Device::set_tune_ahead`).
#[cfg(feature = "feat-radio")]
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

/// `radio gate [on|off]`: show or set the PHY clock gating between transfers (`radio::Radio::gate`); not stored, on
/// after a reset.
#[cfg(feature = "feat-radio")]
async fn radio_gate(arg: Option<&str>) {
    match arg {
        Some(w @ ("on" | "off")) => with_link(|l| l.radio.set_gate(w == "on")),
        Some(_) => return outln!("usage: radio gate [on|off]"),
        None => {}
    }
    let on = with_link(|l| l.radio.gate);
    outln!("radio gate: {} (the PHY clock off between transfers, as fw 1.13; default on)", if on { "on" } else { "off" });
}

/// `radio lead [off|US]`: show or set the lead (`srf::Device::set_lead`).
#[cfg(feature = "feat-radio")]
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

/// `radio map [vendor|wide|CH CH...]`: show or change the SmartRF 5-byte channel map.
#[cfg(feature = "feat-radio")]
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

/// [M3 only] `radio afh [on|off|probe]`: automatic Adaptive Frequency Hopping status and control.
#[cfg(feature = "feat-radio")]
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

/// [M3 only] Full `radio` console command handler; RMK uses `radio_command_rmk`.
#[cfg(feature = "feat-radio")]
pub async fn radio_command(args: &str) {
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
        (Some("pair"), None, _) => {
            let l = start_pairing(Why::Console);
            console::out_line(&l).await;
        }
        (Some("log"), None, _) => return xip::cold(radio_log()).await,
        (Some("timer"), None, _) => return xip::cold(radio_timer()).await,
        (Some("delay"), us, None) => return xip::cold(radio_delay(us)).await,
        (Some("tune"), w, None) => return xip::cold(radio_tune(w)).await,
        (Some("lead"), w, None) => return xip::cold(radio_lead(w)).await,
        (Some("gate"), w, None) => return xip::cold(radio_gate(w)).await,
        (Some("afh"), w, None) => return xip::cold(radio_afh(w)).await,
        (None, None, _) => {}
        _ => return outln!("usage: radio [on|off|pair|log|timer|delay [US]|tune [on|off]|lead [off|US]|gate [on|off]|map [vendor|wide|CH...]|afh [on|off|probe]]"),
    }
    xip::cold(radio_status()).await;
}

#[cfg(not(feature = "feat-radio"))]
pub async fn radio_command(_args: &str) {
    outln!("radio: disabled");
}

/// Compact radio status for `ctrl87-rmk`.
/// Immediately stop the SmartRF radio hardware (used before `AON +0x00 = 2` deep power-down).
pub fn stop_radio() {
    #[cfg(feature = "feat-radio")]
    with_link(|l| l.radio.stop());
}

pub async fn radio_status_rmk() {
    let out = if RADIO_OUTPUT.load(Ordering::Relaxed) {
        "2.4G"
    } else if BLE_ON.load(Ordering::Relaxed) {
        "BLE"
    } else {
        "USB"
    };
    #[cfg(feature = "feat-radio")]
    {
        let (ch, s) = with_link(|l| (l.device.channel(), l.device.stats));
        let mut l = Line::new();
        let _ = write!(l, "output: {out}; radio: ");
        if RADIO_ON.load(Ordering::Relaxed) {
            let _ = write!(l, "ch {ch} ok={} loss={}", s.events_ok, s.link_losses);
        } else {
            let _ = l.write_str("off");
        }
        if s.connects > 0 || s.requests > 0 {
            let _ = l.write_str("\r\nradio: stats; ");
            write_stats(&mut l, &s);
        }
        console::out_line(&l).await;
    }
    #[cfg(not(feature = "feat-radio"))]
    outln!("output: {out}; radio: disabled");
}

/// Compact `radio [on|off|pair|synth [on|off|US]|reset]` handler for `ctrl87-rmk`.
#[cfg(feature = "feat-radio")]
pub async fn radio_command_rmk(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(w @ ("on" | "off")), None, _) => {
            if let Some(l) = switch_output(w == "on", Why::Console) {
                console::out_line(&l).await;
            }
        }
        (Some("pair"), None, _) => {
            let l = start_pairing(Why::Console);
            console::out_line(&l).await;
        }
        #[cfg(feature = "diag-console")]
        (Some("reset"), None, _) => with_link(|l| l.device.reset_stats()),
        #[cfg(feature = "diag-console")]
        (Some("synth"), None, _) => {}
        #[cfg(feature = "diag-console")]
        (Some("synth"), Some(w @ ("on" | "off")), None) => with_link(|l| l.radio.set_synth_gate(w == "on")),
        #[cfg(feature = "diag-console")]
        (Some("synth"), Some(n), None) => match n.parse::<u16>() {
            Ok(us @ 0..=1000) => with_link(|l| {
                l.radio.set_synth_settle(us);
                l.radio.set_synth_gate(true);
            }),
            _ => return outln!("synth: on|off|0..1000"),
        },
        (None, _, _) => {}
        _ => return outln!("radio [on|off|pair|synth [on|off|US]|reset]"),
    }
    radio_status_rmk().await;
}

#[cfg(not(feature = "feat-radio"))]
pub async fn radio_command_rmk(_args: &str) {
    outln!("radio: disabled");
}

/// The emulator's self-test (`SRF_SELFTEST`): test reports on a fixed schedule from each connection.
pub struct SelfTest {
    pub active: bool,
    #[cfg(feature = "feat-radio")]
    connects: u32,
    #[cfg(feature = "feat-radio")]
    next: u32,
    #[cfg(feature = "feat-radio")]
    release: bool,
    #[cfg(feature = "feat-radio")]
    consumer: bool,
    #[cfg(feature = "feat-radio")]
    presses: u32,
}

impl SelfTest {
    #[cfg(feature = "feat-radio")]
    const CONSUMER: u16 = 0xE9;

    pub const fn new() -> Self {
        Self {
            active: false,
            #[cfg(feature = "feat-radio")]
            connects: 0,
            #[cfg(feature = "feat-radio")]
            next: 0,
            #[cfg(feature = "feat-radio")]
            release: false,
            #[cfg(feature = "feat-radio")]
            consumer: false,
            #[cfg(feature = "feat-radio")]
            presses: 0,
        }
    }

    #[cfg(feature = "feat-radio")]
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

/// One pass of the radio task: handles `SRF_SELFTEST`, polls the SmartRF link, steps AFH, and answers host vendor
/// battery requests.
pub fn poll_step(test: &mut SelfTest) {
    #[cfg(not(feature = "feat-radio"))]
    let _ = test;
    #[cfg(feature = "feat-radio")]
    {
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
        5 => {
            let l = start_pairing(Why::SelfTest);
            console::log_line(&l);
            test.active = true;
            SRF_SELFTEST.store(2, Ordering::Relaxed);
        }
        _ => {}
    }
    if RADIO_ON.load(Ordering::Relaxed) {
        let (event, progress, stats) = with_link(|l| {
            let progress = test.step(&mut l.device);
            (l.device.poll(&l.radio), progress, l.device.stats)
        });
        if let Some(e) = event {
            if let srf::Event::Paired(p) = e {
                let res = match p.save_append() {
                    Ok(true) => Ok(()),
                    Ok(false) => super::backlight::rewrite_sector(Some(p), None, None),
                    Err(err) => Err(err),
                };
                #[cfg(feature = "diag-logs")]
                {
                    let mut l = Line::new();
                    let _ = match res {
                        Ok(()) => write!(l, "radio: pair saved (host {:08x}, prefix {:02x})", p.host, p.prefix()),
                        Err(err) => write!(l, "radio: pair save failed ({err})"),
                    };
                    console::log_line(&l);
                }
                #[cfg(not(feature = "diag-logs"))]
                let _ = res;
            }
            if let srf::Event::Closed { .. } = e {
                radio_off();
            }
            log_radio_event(e, &stats);
        }
        if RADIO_ON.load(Ordering::Relaxed) && SRF_SELFTEST.load(Ordering::Relaxed) == 0 {
            afh_step(event);
        }
        if let Some(request) = with_link(|l| l.device.take_vendor_request()) {
            #[cfg(feature = "rmk")]
            if let Some(reply) = handle_rmk_vendor_frame(&request) {
                if let Some(reply) = reply {
                    with_link(|l| l.device.queue(srf::Report::Vendor(reply)));
                }
            } else {
                let charge = battery::status();
                with_link(|l| {
                    let reply = vendor_reply(l, request, charge);
                    l.device.queue(srf::Report::Vendor(reply));
                });
            }
            #[cfg(not(feature = "rmk"))]
            {
                let charge = battery::status();
                with_link(|l| {
                    let reply = vendor_reply(l, request, charge);
                    l.device.queue(srf::Report::Vendor(reply));
                });
            }
        }
        #[cfg(feature = "rmk")]
        if let Some(reply) = console::take_rf_reply() {
            with_link(|l| l.device.queue(srf::Report::Vendor(reply)));
        }
        if progress {
            let mut l = Line::new();
            let _ = write!(l, "srf selftest: ");
            write_stats(&mut l, &stats);
            console::log_line(&l);
        }
    }
    }
    #[cfg(feature = "feat-ble")]
    if BLE_ON.load(Ordering::Relaxed) {
        let done_closing = with_ble(|b| {
            let c2h_busy = b.hci.is_nearly_full();
            b.ble.poll(c2h_busy);
            b.hci.drain_ll_events(&mut b.ble);
            BLE_CLOSING.load(Ordering::Relaxed) && b.ble.mode != ble_ll::Mode::Connected
        });
        #[cfg(all(feature = "rmk", target_arch = "riscv32"))]
        {
            if let Some(request) = rmk::ble::BLE_VENDOR_RX.try_take() {
                if let Some(Some(reply)) = handle_rmk_vendor_frame(&request) {
                    rmk::ble::BLE_VENDOR_TX.signal(reply);
                }
            }
            if let Some(reply) = console::take_rf_reply() {
                rmk::ble::BLE_VENDOR_TX.signal(reply);
            }
        }
        if done_closing {
            ble_off();
        }
    }
}

#[cfg(all(feature = "rmk", any(feature = "feat-radio", feature = "feat-ble")))]
#[inline(never)]
fn handle_rmk_vendor_frame(request: &[u8; 32]) -> Option<Option<[u8; 32]>> {
    if request[0] != 0xAA {
        return None;
    }
    if request[1] == console::RF_CMD_TUNNEL {
        Some(console::on_rf_vendor_request(*request))
    } else if request[1] == 0xC1 {
        #[cfg(feature = "feat-spectrum")]
        {
            let (clear, disp, keys) = super::spectrum_fx::decode_flags(request[3]);
            let theme = super::spectrum_fx::decode_theme(request[3]);
            if clear {
                super::dotmatrix::clear_spectrum();
                super::backlight::clear_spectrum();
            } else if request[2] <= super::spectrum_fx::MAX_STYLE {
                if let Ok(bars) = request[4..20].try_into() {
                    let meta: [u8; 4] = request[20..24].try_into().unwrap_or([0; 4]);
                    if disp {
                        super::dotmatrix::set_spectrum(request[2], theme, &bars, meta);
                    } else {
                        super::dotmatrix::clear_spectrum();
                    }
                    if keys {
                        super::backlight::set_spectrum(request[2], theme, &bars, meta);
                    } else {
                        super::backlight::clear_spectrum();
                    }
                }
            }
        }
        Some(None)
    } else {
        None
    }
}

/// `bt-hci` `Transport` bridging `trouble-host` / `ExternalController` to `ble_ll::HciBridge` + `ble_ll::BleLl`.
#[cfg(all(feature = "rmk", feature = "feat-ble"))]
pub struct RivieraTransport;

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
#[derive(Debug)]
pub struct RivieraHciError;

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl core::fmt::Display for RivieraHciError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("riviera-hci")
    }
}

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl core::error::Error for RivieraHciError {}

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl embedded_io::Error for RivieraHciError {
    fn kind(&self) -> embedded_io::ErrorKind {
        embedded_io::ErrorKind::Other
    }
}

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl From<bt_hci::ReadHciError<core::convert::Infallible>> for RivieraHciError {
    fn from(_: bt_hci::ReadHciError<core::convert::Infallible>) -> Self {
        RivieraHciError
    }
}

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl embedded_io::ErrorType for RivieraTransport {
    type Error = RivieraHciError;
}

#[cfg(all(feature = "rmk", feature = "feat-ble"))]
impl bt_hci::transport::Transport for RivieraTransport {
    async fn read<'a, P: bt_hci::transport::PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, Self::Error> {
        let mut pkt = [0u8; 260];
        let n = loop {
            if let Some(n) = with_ble(|b| {
                b.hci.drain_ll_events(&mut b.ble);
                b.hci.pop_c2h(&mut pkt)
            }) {
                super::power::ble_activity();
                break n;
            }
            yield_now().await;
        };
        let kind = match pkt[0] {
            1 => bt_hci::transport::PacketKind::Cmd,
            2 => bt_hci::transport::PacketKind::AclData,
            3 => bt_hci::transport::PacketKind::SyncData,
            4 => bt_hci::transport::PacketKind::Event,
            5 => bt_hci::transport::PacketKind::IsoData,
            _ => return Err(RivieraHciError),
        };
        let mut slice = &pkt[1..n];
        P::read_hci(kind, &mut slice, rx).map_err(|_| RivieraHciError)
    }

    async fn write<P: bt_hci::transport::PacketToController>(&self, tx: &P) -> Result<(), Self::Error> {
        struct BufWriter<'a> {
            buf: &'a mut [u8],
            pos: usize,
        }
        impl embedded_io::ErrorType for BufWriter<'_> {
            type Error = RivieraHciError;
        }
        impl embedded_io::Write for BufWriter<'_> {
            fn write(&mut self, data: &[u8]) -> Result<usize, Self::Error> {
                let avail = self.buf.len().saturating_sub(self.pos);
                let n = data.len().min(avail);
                self.buf[self.pos..self.pos + n].copy_from_slice(&data[..n]);
                self.pos += n;
                Ok(n)
            }
            fn flush(&mut self) -> Result<(), Self::Error> {
                Ok(())
            }
        }
        let mut pkt = [0u8; 260];
        pkt[0] = P::KIND as u8;
        let written = {
            let mut w = BufWriter { buf: &mut pkt[1..], pos: 0 };
            tx.write_hci(&mut w)?;
            w.pos
        };
        with_ble(|b| {
            b.hci.handle_h2c(&mut b.ble, &pkt[..1 + written]);
            b.hci.drain_ll_events(&mut b.ble);
        });
        super::power::ble_activity();
        Ok(())
    }
}

/// Handle `ble [probe|adv [NAME]|off]` console commands (RivieraWaves BLE bring-up).
#[cfg(feature = "feat-ble")]
pub async fn ble_command(args: &str) {
    let mut parts = args.split_ascii_whitespace();
    match parts.next() {
        None => {
            let (mode, addr, sched, adv_ev, conn_ev, rx, tx, s1, s0, err, fifo, rx_hdr) = with_ble(|b| {
                (
                    b.ble.mode,
                    b.ble.addr,
                    b.ble.adv_scheduled,
                    b.ble.adv_events,
                    b.ble.conn_events,
                    b.ble.rx_packets,
                    b.ble.tx_packets,
                    b.ble.last_intstat1,
                    b.ble.last_intstat0,
                    b.ble.last_errstat,
                    b.ble.last_fifostat,
                    b.ble.last_rx_hdr,
                )
            });
            if mode == ble_ll::Mode::Off {
                outln!("ble: off (em_base {:#010x})", ble_ll::em_base());
            } else {
                let m = match mode {
                    ble_ll::Mode::Idle => "idle",
                    ble_ll::Mode::Advertising => "adv",
                    ble_ll::Mode::Connected => "connected",
                    ble_ll::Mode::Off => "off",
                };
                let (slot, fine) = ble_ll::read_slot_clock();
                outln!(
                    "ble: {}, addr {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, slot {}+{}",
                    m, addr[5], addr[4], addr[3], addr[2], addr[1], addr[0], slot, fine
                );
                outln!(
                    "ble: sched {}, adv_ev {}, conn_ev {}, rx {}, tx {}, int1 {:#x}, int0 {:#x} (err {:#x}), fifo {:#x}, last_rx {:#06x}",
                    sched, adv_ev, conn_ev, rx, tx, s1, s0, err, fifo, rx_hdr
                );
            }
        }
        Some("probe") => {
            if RADIO_ON.load(Ordering::Relaxed) || BLE_ON.load(Ordering::Relaxed) {
                outln!("ble probe: stop radio/ble first (radio off / ble off)");
                return;
            }
            let r = ble_ll::probe();
            outln!(
                "ble probe: IP_VERSION {:#010x}, BLE_VERSION {:#010x}, RWBLECNTL {:#010x}",
                r.ip_version, r.ble_version, r.rwblecntl
            );
            outln!(
                "ble probe: EM_BASE wrote {:#010x} read {:#010x}, SLOTCLK {}+{} -> {}+{} (~2.5 ms)",
                r.em_base_written, r.em_base_readback, r.slot0, r.fine0, r.slot1, r.fine1
            );
            outln!(
                "ble probe: default static addr {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                r.addr[5], r.addr[4], r.addr[3], r.addr[2], r.addr[1], r.addr[0]
            );
        }
        Some("adv") => {
            #[cfg(feature = "feat-radio")]
            if RADIO_ON.load(Ordering::Relaxed) || RADIO_OUTPUT.load(Ordering::Relaxed) {
                RADIO_OUTPUT.store(false, Ordering::Relaxed);
                radio_off();
            }
            let name = parts.next().unwrap_or("CTRL87-BLE");
            let (addr, synth_to, iq_to, slot) = critical_section::with(|cs| {
                let mut b = BLE.borrow_ref_mut(cs);
                #[cfg(feature = "feat-radio")]
                {
                    let mut l = LINK.borrow_ref_mut(cs);
                    if !l.early_done {
                        radio::early_setup(Board::Keyboard);
                        l.early_done = true;
                    }
                    b.ble.start_console_adv(&mut l.radio, name.as_bytes());
                    (b.ble.addr, l.radio.synth.timeouts, l.radio.iq_timeouts, b.ble.next_slot)
                }
                #[cfg(not(feature = "feat-radio"))]
                {
                    let b = &mut *b;
                    if !b.early_done {
                        b.radio.init_defaults(true, true);
                        radio::early_setup(Board::Keyboard);
                        b.early_done = true;
                    }
                    b.ble.start_console_adv(&mut b.radio, name.as_bytes());
                    (b.ble.addr, b.radio.synth.timeouts, b.radio.iq_timeouts, b.ble.next_slot)
                }
            });
            BLE_ON.store(true, Ordering::Relaxed);
            outln!(
                "ble: advertising \"{}\" addr {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} (em {:#010x}, synth_to {}, iq_to {}, slot {})",
                name,
                addr[5], addr[4], addr[3], addr[2], addr[1], addr[0],
                ble_ll::em_base(),
                synth_to,
                iq_to,
                slot
            );
        }
        Some("off") => {
            ble_off();
            outln!("ble: off");
        }
        Some(_) => outln!("usage: ble [probe|adv [NAME]|off]"),
    }
}

#[cfg(not(feature = "feat-ble"))]
pub async fn ble_command(_args: &str) {
    outln!("ble: disabled");
}

/// Compact `ble [off]` status/control handler for `ctrl87-rmk` (`on|slot|pair` handled in `rmk/main.rs`).
#[cfg(all(feature = "rmk", feature = "feat-ble"))]
pub async fn ble_command_rmk(args: &str) {
    match args.split_ascii_whitespace().next() {
        None => {
            let (mode, adv_ev, conn_ev, rx, tx, disc) = with_ble(|b| {
                (b.ble.mode, b.ble.adv_events, b.ble.conn_events, b.ble.rx_packets, b.ble.tx_packets, b.ble.last_disc_reason)
            });
            let m = match mode {
                ble_ll::Mode::Off => "off",
                ble_ll::Mode::Idle => "idle",
                ble_ll::Mode::Advertising => "adv",
                ble_ll::Mode::Connected => "conn",
            };
            let ble_st = rmk::state::current_ble_status();
            let gatt_disc = rmk::ble::BLE_LAST_DISC_REASON.load(Ordering::Relaxed);
            outln!(
                "ble: {m} p{} adv={adv_ev} conn={conn_ev} rx={rx} tx={tx} disc={disc:#x}/{gatt_disc:#x}",
                ble_st.profile
            );
        }
        Some("off") => {
            ble_off();
            outln!("ble: off");
        }
        Some(_) => outln!("usage: ble [on|off|slot 1-3|pair [1-3]]"),
    }
}

#[cfg(all(feature = "rmk", not(feature = "feat-ble")))]
pub async fn ble_command_rmk(_args: &str) {
    outln!("ble: disabled");
}
