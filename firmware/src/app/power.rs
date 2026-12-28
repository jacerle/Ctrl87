//! Idle sleep (`power`): on battery the polling loop would spin at 160 MHz without a pause. While no USB host is
//! active, whichever output carries the keys, the loop sleeps in `wfi` (`rt::sleep_until`) at the end of each pass,
//! until the next matrix scan (every millisecond) or until the radio needs it (`srf::Device::next_deadline`),
//! whichever comes first. Interrupts stay off: the machine timer only ends the `wfi`, and the next pass checks
//! everything as before, so a wake-up that comes early (or at once) costs one pass and nothing else. With the `kscan`
//! block scanning (console `scan hw`), there is no millisecond scan: the block's interrupt 45 ends the `wfi` as well,
//! and the loop sleeps until the radio's deadline, a key release that falls due, or `MAX_SLEEP_US` at most. A host
//! plugged in during the sleeps is served like this as well: the USB controller runs from the crystal (also in slow
//! sleeps) and latches the bus reset, which the next pass (`MAX_SLEEP_US` later at most) hands to the USB stack; from
//! then on the host is active and the loop no longer sleeps.
//!
//! - Modes (RAM only; `auto` after a reset). `auto` sleeps when no USB host is active (no bus reset since start-up,
//!   or the bus suspended, as it is once the cable is pulled), with the radio or USB as the key output (USB selected
//!   but unplugged, or no usable SmartRF pairing, must not keep the loop spinning on battery), from `START_WAIT_US`
//!   after start-up on, so that with the cable in, the host has reset the bus before a first sleep could happen (the
//!   emulator's self-test, `SRF_SELFTEST`, skips the wait). `off` never sleeps. `power test N` sleeps for N seconds
//!   even with USB active (a first test with the cable in; the console gets slower), then goes back to the mode by
//!   itself.
//! - Never while the radio is busy (`next_deadline` at or before now), and not on the radio's account before the rate
//!   of the radio's µs timer against `mtime` has been measured (`RATE_BASE_US` after each radio start): the deadline is
//!   converted with the measured rate, 160 `mtime` ticks per µs on the keyboard, but not in the emulator.
//! - Counters for `power`: sleeps, the time in `wfi`, early wake-ups and the latest wake-up after its time, and why the
//!   passes that did not sleep did not.
//! - **Slow sleeps (0.44, `power slow`, `idle` after a reset since 0.53):** a sleep of at least `SLOW_MIN_US` with no active USB host
//!   runs on the 24 MHz crystal (`clock::slow_sleep`), with the PLL off and the core voltage lowered by the mode.
//!   `idle` (0.45) lowers the voltage only after `VOLT_IDLE_S` without a key event, and keeps the PLL off before that.
//!   Counters for `power`: the sleeps, the time they took by `mtime` and by the radio's timer (to check `mtime`'s
//!   adjustment against a clock of its own), and the PLL's relock and the voltage changes.

use core::cell::RefCell;
use core::fmt::Write;
use core::hint::black_box;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::clock::{self, Slow};
#[cfg(feature = "feat-ble")]
use crate::ble_ll;
#[cfg(feature = "feat-radio")]
use crate::radio;
use crate::{kscan, rt};

#[cfg(feature = "feat-radio")]
use super::link::with_link;
use super::link::{BLE_ON, BleSleepState, RADIO_ON, RADIO_OUTPUT, ble_sleep_state};
use super::{SCAN_SELFTEST, SRF_SELFTEST, SUSPENDED, USB_CONFIGURED, USB_RESET};

/// `auto` waits this long after start-up before the first sleep (µs).
const START_WAIT_US: u64 = 3_000_000;
/// The radio timer's rate against `mtime` is measured over this many µs after each radio start.
#[cfg(feature = "feat-radio")]
const RATE_BASE_US: u32 = 10_000;
/// Shorter sleeps are not worth it (µs).
const MIN_SLEEP_US: u64 = 20;
/// The longest sleep (µs), so that the loop's other duties (the battery history) still run when nothing else wakes it.
const MAX_SLEEP_US: u64 = 100_000;
/// `power test` accepts up to this many seconds.
const TEST_MAX_S: u32 = 3600;
/// Shorter sleeps stay at 160 MHz in `slow` mode (µs).
const SLOW_MIN_US: u64 = 2_000;
/// `power slow idle`: the voltage is lowered only after this long without a key event (s).
const VOLT_IDLE_S: u64 = 30;
/// Default auto deep sleep timeout (s) when no override is persisted in the settings sector (`0x6F000`).
pub const DEFAULT_DEEP_IDLE_S: u16 = 600;
/// Automatic `AON +0x00 = 2` deep power-down after this long (s) without a key event when not connected to a USB host;
/// default `600 s`, persisted in `0x6F000` via `power deep [off|10..3600]`.
#[cfg(feature = "rmk")]
pub static DEEP_IDLE_S: core::sync::atomic::AtomicU16 = core::sync::atomic::AtomicU16::new(DEFAULT_DEEP_IDLE_S);
/// Consecutive polling passes kept awake at 160 MHz after BLE HCI/LL or key activity so `trouble-host`'s multi-poll
/// async futures (scanner → keyboard → ble_transport → trouble-host → RivieraTransport → BleLl) never stall in `wfi`.
const BLE_ACTIVE_PASSES: u8 = 32;
/// Wake `slow_sleep` this long (µs) before the next BLE RF event so voltage-up + PLL relock (~350 µs) completes
/// well ahead of RX/TX.
const BLE_SLOW_GUARD_US: i32 = 1_500;
/// Cap 160 MHz BLE `wfi` wake time this far (µs) past the scheduled slot so a missed IRQ still recovers promptly.
const BLE_WATCHDOG_MARGIN_US: u64 = 15_000;
/// If the scheduled BLE slot is this far (µs) in the past without `ENDACTINT`, stay awake for `BleLl`'s watchdog.
const BLE_OVERDUE_US: i32 = -15_000;

/// Remaining awake grace passes after BLE HCI/LL or key activity.
static BLE_HOLD_PASSES: AtomicU8 = AtomicU8::new(0);

/// Keep the polling loop awake for `BLE_ACTIVE_PASSES` passes after BLE HCI traffic or mode changes.
pub fn ble_activity() {
    BLE_HOLD_PASSES.store(BLE_ACTIVE_PASSES, Ordering::Relaxed);
}

/// Why a pass of the polling loop did not sleep.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Why {
    Off,
    StartUp,
    UsbActive,
    Radio,
    Short,
    Keys,
}

const WHY: [&str; 6] = [
    "off",
    "start-up wait",
    "USB host active",
    "radio busy",
    "next wake-up too close",
    "kscan reported something",
];

#[derive(Clone, Copy)]
struct Power {
    auto: bool,
    /// `power test`: sleep regardless of USB until this `mtime`.
    test_until: Option<u64>,
    /// `mtime` of the first pass: the counts start there.
    start: Option<u64>,
    /// `mtime` and the radio timer when the rate measurement began, and the measured rate (`mtime` ticks per 1000 µs of
    /// the radio timer; 0 until measured).
    rate_ref: Option<(u64, u32)>,
    ticks_per_ms: u64,
    sleeps: u32,
    /// `mtime` ticks spent in `rt::sleep_until`.
    slept: u64,
    /// Sleeps that ended before their time (another interrupt, a spurious wake-up), and the latest end after it.
    early: u32,
    late_max: u64,
    /// Sleeps that `kscan`'s interrupt ended (pending in the CLIC after the `wfi`).
    key_wakes: u32,
    /// Sleeps that RivieraWaves BLE's interrupt (IRQ 53) ended (pending in the CLIC after the `wfi`).
    ble_wakes: u32,
    /// Passes that did not sleep, by `Why`.
    awake: [u32; 6],
    /// Why the last pass did not sleep; `None` if it slept.
    last: Option<Why>,
    /// `mtime` and `slept` at the last status output.
    shown: Option<(u64, u64)>,
    /// `power slow`: how far sleeps go below 160 MHz; `None` = never. With `slow_idle`, `Slow::PllOff` until
    /// `VOLT_IDLE_S` after the last key event, then `Slow::Voltage`.
    slow: Option<Slow>,
    slow_idle: bool,
    /// `mtime` of the last key event (`key_event`).
    last_key: u64,
    /// `mtime` of the last key event, active PC USB session or held key (restarts the auto deep-sleep countdown).
    #[cfg(feature = "rmk")]
    deep_since: u64,
    slow_stats: SlowStats,
}

/// Counters of the slow sleeps since the last `power slow` command.
#[derive(Clone, Copy)]
struct SlowStats {
    sleeps: u32,
    /// Of those, with the voltage lowered.
    volt: u32,
    /// Sleeps long enough but not slow because a USB host was active.
    usb: u32,
    /// `mtime` ticks (adjusted) over the slow sleeps that had the radio on, and the radio timer's µs over the same.
    radio_ticks: u64,
    radio_us: u64,
    /// The CLINT's own ticks and `mcycle` over all slow sleeps (at 24 MHz both, if `mtime` counts the CPU clock).
    hw_ticks: u64,
    cycles: u64,
    /// Cycles of the PLL's relock and of the voltage changes down and up: the largest.
    lock_max: u32,
    down_max: u32,
    up_max: u32,
}

const SLOW_ZERO: SlowStats = SlowStats {
    sleeps: 0,
    volt: 0,
    usb: 0,
    radio_ticks: 0,
    radio_us: 0,
    hw_ticks: 0,
    cycles: 0,
    lock_max: 0,
    down_max: 0,
    up_max: 0,
};

static POWER: Mutex<RefCell<Power>> = Mutex::new(RefCell::new(Power {
    auto: true,
    test_until: None,
    start: None,
    rate_ref: None,
    ticks_per_ms: 0,
    sleeps: 0,
    slept: 0,
    early: 0,
    late_max: 0,
    key_wakes: 0,
    ble_wakes: 0,
    awake: [0; 6],
    last: None,
    shown: None,
    slow: Some(Slow::Voltage),
    slow_idle: true,
    last_key: 0,
    #[cfg(feature = "rmk")]
    deep_since: 0,
    slow_stats: SLOW_ZERO,
}));

fn with_power<R>(f: impl FnOnce(&mut Power) -> R) -> R {
    critical_section::with(|cs| f(&mut POWER.borrow_ref_mut(cs)))
}

fn ticks_per_us() -> u64 {
    rt::ticks_per_us()
}

/// Set once charger pin 2 (VBUS) has been observed high; distinguishes a real hardware unplug from the emulator's
/// unmodelled GPIO (where pin 2 always reads low).
static VBUS_SEEN_HIGH: AtomicBool = AtomicBool::new(false);

/// A USB host is active: it has reset the bus (enumerating or configured) and the bus is not suspended.
/// Clearing `USB_RESET` on physical VBUS loss (pin 2 high → low) prevents a later dumb wall charger
/// (`D+/D− = 3.3 V/3.3 V` triggering `Event::Resume`) from keeping `usb_active()` true without a host.
fn usb_active() -> bool {
    if let Some((vbus, _)) = super::battery::pins() {
        if vbus {
            VBUS_SEEN_HIGH.store(true, Ordering::Relaxed);
        } else if VBUS_SEEN_HIGH.load(Ordering::Relaxed) {
            USB_RESET.store(false, Ordering::Relaxed);
            return false;
        }
    }
    USB_RESET.load(Ordering::Relaxed) && !SUSPENDED.load(Ordering::Relaxed)
}

/// The radio has (re)started its timer (`radio_on`): measure its rate again.
pub fn radio_started() {
    with_power(|p| {
        p.rate_ref = None;
        p.ticks_per_ms = 0;
    });
}

/// The end of a pass of the polling loop: sleep until `next_scan` (`mtime`; `u64::MAX` for none) or the radio's
/// deadline, if allowed; with `kscan` scanning, also until its interrupt.
pub fn idle(next_scan: u64) {
    with_power(|p| p.idle(next_scan));
}

/// For the battery history: the mode (0 off, 1 auto, 2 a `power test` running) and the `mtime` ticks slept in `wfi`
/// since start-up.
pub fn snapshot() -> (u8, u64) {
    let now = rt::mtime();
    with_power(|p| (if p.test_until.is_some_and(|end| now < end) { 2 } else { p.auto as u8 }, p.slept))
}

impl Power {
    /// What `idle` decides on each pass, without sleeping or counting: whether `kscan` scans, BLE sleep state,
    /// and the wake-up time or why not to sleep.
    fn decide(&mut self, next_scan: u64) -> (bool, BleSleepState, Result<u64, Why>) {
        let now = rt::mtime();
        let start = *self.start.get_or_insert(now);
        if self.ticks_per_ms == 0 && RADIO_ON.load(Ordering::Relaxed) {
            self.measure(now);
        }
        let keys = kscan::is_on();
        let ble = ble_sleep_state();
        (keys, ble, self.wake_time(now, start, next_scan, keys, ble))
    }

    fn idle(&mut self, next_scan: u64) {
        let (keys, ble, decision) = self.decide(next_scan);
        #[cfg(feature = "rmk")]
        if self.deep_due() {
            console::request_deep_sleep();
            return;
        }
        let hold = BLE_HOLD_PASSES.load(Ordering::Relaxed);
        if hold > 0 {
            BLE_HOLD_PASSES.store(hold - 1, Ordering::Relaxed);
        }
        match decision {
            Ok(at) => {
                let before = rt::mtime();
                #[cfg(feature = "feat-ble")]
                let ble_irq = ble.active.then_some(ble_ll::hw::IRQ);
                #[cfg(not(feature = "feat-ble"))]
                let ble_irq: Option<usize> = None;
                let wake = [keys.then_some(kscan::IRQ), ble_irq];
                let slow_at = if ble.active {
                    ble.deadline_us
                        .filter(|&us| us >= SLOW_MIN_US as i32 + BLE_SLOW_GUARD_US)
                        .map(|us| at.min(before + (us - BLE_SLOW_GUARD_US) as u64 * ticks_per_us()))
                        .filter(|&sat| sat.saturating_sub(before) >= SLOW_MIN_US * ticks_per_us())
                } else if at - before >= SLOW_MIN_US * ticks_per_us() {
                    Some(at)
                } else {
                    None
                };
                let sleep_at = match (self.slow, slow_at) {
                    (Some(_), Some(_)) if usb_active() => {
                        self.slow_stats.usb = self.slow_stats.usb.wrapping_add(1);
                        rt::sleep_until(at, wake);
                        at
                    }
                    (Some(how), Some(sat)) => {
                        let how = if self.slow_idle && before - self.last_key < VOLT_IDLE_S * rt::mtime_hz() as u64 {
                            Slow::PllOff
                        } else {
                            how
                        };
                        self.slow_sleep(sat, wake, how);
                        sat
                    }
                    _ => {
                        rt::sleep_until(at, wake);
                        at
                    }
                };
                let after = rt::mtime();
                self.sleeps = self.sleeps.wrapping_add(1);
                self.slept += after - before;
                if after < sleep_at {
                    self.early = self.early.wrapping_add(1);
                } else {
                    self.late_max = self.late_max.max(after - sleep_at);
                }
                if keys && rt::clic_ip(kscan::IRQ) & 1 != 0 {
                    self.key_wakes = self.key_wakes.wrapping_add(1);
                }
                #[cfg(feature = "feat-ble")]
                if ble.active && rt::clic_ip(ble_ll::hw::IRQ) & 1 != 0 {
                    self.ble_wakes = self.ble_wakes.wrapping_add(1);
                }
                self.last = None;
            }
            Err(why) => {
                self.awake[why as usize] = self.awake[why as usize].wrapping_add(1);
                self.last = Some(why);
            }
        }
    }

    /// Auto deep sleep: `DEEP_IDLE_S` without a key event or an active PC USB session, outside `power off`/`test` and
    /// the self-tests. A held key restarts the countdown: its row would already hold its wake pin active, and a 2.4G
    /// host would keep the key down (the radio stops without sending releases).
    #[cfg(feature = "rmk")]
    fn deep_due(&mut self) -> bool {
        let now = rt::mtime();
        if USB_RESET.load(Ordering::Relaxed) {
            self.deep_since = now;
            return false;
        }
        let idle_s = DEEP_IDLE_S.load(Ordering::Relaxed);
        if idle_s == 0
            || !self.auto
            || self.test_until.is_some()
            || SRF_SELFTEST.load(Ordering::Relaxed) != 0
            || SCAN_SELFTEST.load(Ordering::Relaxed) != 0
            || now.saturating_sub(self.deep_since) < idle_s as u64 * rt::mtime_hz() as u64
        {
            return false;
        }
        if crate::matrix::state().iter().any(|&row| row != 0) {
            self.deep_since = now;
            return false;
        }
        true
    }

    /// One sleep through `clock::slow_sleep`, counted; the radio timer read around it if the radio runs.
    fn slow_sleep(&mut self, at: u64, wake: [Option<usize>; 2], how: Slow) {
        #[cfg(feature = "feat-radio")]
        let (radio, m0, r0) = {
            let radio = RADIO_ON.load(Ordering::Relaxed);
            (radio, rt::mtime(), if radio { radio::timer() } else { 0 })
        };
        let Some(r) = clock::slow_sleep(at, wake, how) else {
            return rt::sleep_until(at, wake);
        };
        let s = &mut self.slow_stats;
        #[cfg(feature = "feat-radio")]
        if radio {
            s.radio_ticks += rt::mtime() - m0;
            s.radio_us += radio::timer().wrapping_sub(r0) as u64;
        }
        s.sleeps = s.sleeps.wrapping_add(1);
        s.hw_ticks += r.hw_ticks;
        s.cycles += r.cycles as u64;
        s.lock_max = s.lock_max.max(r.lock_cycles);
        s.down_max = s.down_max.max(r.volt_down_cycles);
        s.up_max = s.up_max.max(r.volt_up_cycles);
        if r.volt_up_cycles != 0 {
            s.volt = s.volt.wrapping_add(1);
        }
    }

    /// The radio timer's rate against `mtime`, from a reference pair to one `RATE_BASE_US` later. If the timer does
    /// not run, the rate stays unmeasured and the radio's deadlines keep the loop awake.
    #[cfg(feature = "feat-radio")]
    fn measure(&mut self, now: u64) {
        let t = radio::timer();
        match self.rate_ref {
            None => self.rate_ref = Some((now, t)),
            Some((m0, t0)) => {
                let dt = t.wrapping_sub(t0);
                if dt >= RATE_BASE_US {
                    self.ticks_per_ms = (now - m0) * 1000 / dt as u64;
                }
            }
        }
    }

    #[cfg(not(feature = "feat-radio"))]
    fn measure(&mut self, _now: u64) {}

    /// When to wake up (`mtime`), or why not to sleep. `keys`: `kscan` scans, so its interrupt may end the sleep.
    fn wake_time(&mut self, now: u64, start: u64, next_scan: u64, keys: bool, ble: BleSleepState) -> Result<u64, Why> {
        let test = match self.test_until {
            Some(end) if now < end => true,
            Some(_) => {
                self.test_until = None;
                console::log(if self.auto { b"power: test over, back to auto\r\n" } else { b"power: test over, back to off\r\n" });
                false
            }
            None => false,
        };
        if !test {
            if !self.auto {
                return Err(Why::Off);
            }
            if now - start < START_WAIT_US * ticks_per_us()
                && SRF_SELFTEST.load(Ordering::Relaxed) == 0
                && SCAN_SELFTEST.load(Ordering::Relaxed) == 0
            {
                return Err(Why::StartUp);
            }
            if usb_active() {
                return Err(Why::UsbActive);
            }
        }
        let mut at = next_scan.min(now + MAX_SLEEP_US * ticks_per_us());
        if BLE_ON.load(Ordering::Relaxed) {
            if BLE_HOLD_PASSES.load(Ordering::Relaxed) > 0 || ble.busy {
                return Err(Why::Radio);
            }
            if let Some(us) = ble.deadline_us {
                if us <= BLE_OVERDUE_US {
                    return Err(Why::Radio);
                }
                at = at.min(now + (us.max(0) as u64 + BLE_WATCHDOG_MARGIN_US) * ticks_per_us());
            }
        }
        #[cfg(feature = "feat-radio")]
        if RADIO_ON.load(Ordering::Relaxed) {
            if let Some(us) = with_link(|l| l.device.next_deadline().map(|t| t.wrapping_sub(radio::timer()) as i32)) {
                if us <= 0 || self.ticks_per_ms == 0 {
                    return Err(Why::Radio);
                }
                at = at.min(now + us as u64 * self.ticks_per_ms / 1000);
            }
        }
        if at <= now + MIN_SLEEP_US * ticks_per_us() {
            return Err(Why::Short);
        }
        if keys {
            // An old request must not end the sleep at once; one that came since the last `matrix::scan` must not be
            // slept through.
            rt::clic_clear_pending(kscan::IRQ);
            if kscan::pending() {
                return Err(Why::Keys);
            }
        }
        #[cfg(feature = "feat-ble")]
        if ble.active {
            // Same race-free check for RivieraWaves BLE IRQ 53.
            rt::clic_clear_pending(ble_ll::hw::IRQ);
            if ble_ll::hw::irq_pending() {
                return Err(Why::Radio);
            }
        }
        Ok(at)
    }
}

fn mode(p: &Power) -> &'static str {
    if p.auto { "auto" } else { "off" }
}

/// Tenths of a percent of `part` in `whole`.
fn permille(part: u64, whole: u64) -> u64 {
    part * 1000 / whole.max(1)
}

/// `power`: mode, counters, USB and radio state.
pub async fn status() {
    let now = rt::mtime();
    let (p, shown) = with_power(|p| {
        let shown = p.shown.unwrap_or((p.start.unwrap_or(now), 0));
        p.shown = Some((now, p.slept));
        (*p, shown)
    });
    let tpu = ticks_per_us();
    let mut l = Line::new();
    let _ = write!(l, "power: {}", mode(&p));
    if let Some(end) = p.test_until.filter(|&end| now < end) {
        let _ = write!(l, ", test for {} s more", (end - now) / tpu / 1_000_000 + 1);
    }
    let _ = match p.last {
        None => write!(l, "; the last pass slept"),
        Some(w) => write!(l, "; the last pass did not sleep: {}", WHY[w as usize]),
    };
    console::out_line(&l).await;
    let total = now - p.start.unwrap_or(now);
    let since = now - shown.0;
    let (a, b) = (permille(p.slept, total), permille(p.slept - shown.1, since));
    outln!(
        "sleeps {}; in wfi {}.{} % of the {} s since start-up, {}.{} % of the {} ms since the last status; early \
         wake-ups {} (kscan {}, ble {}), latest wake-up {} us after its time",
        p.sleeps,
        a / 10,
        a % 10,
        total / tpu / 1_000_000,
        b / 10,
        b % 10,
        since / tpu / 1000,
        p.early,
        p.key_wakes,
        p.ble_wakes,
        p.late_max / tpu
    );
    let w = &p.awake;
    outln!(
        "passes awake: off {}, start-up wait {}, USB host active {}, radio busy {}, next wake-up too close {}, kscan \
         reported something {}",
        w[0],
        w[1],
        w[2],
        w[3],
        w[4],
        w[5]
    );
    let host = if !USB_RESET.load(Ordering::Relaxed) {
        "no bus reset (no host)"
    } else if USB_CONFIGURED.load(Ordering::Relaxed) {
        "configured"
    } else {
        "reset, not configured"
    };
    let suspended = if SUSPENDED.load(Ordering::Relaxed) { "suspended" } else { "not suspended" };
    let nominal = rt::mtime_hz() as u64 / 1000;
    if p.ticks_per_ms != 0 {
        outln!("usb: {host}, {suspended}; radio timer: {} mtime ticks per ms (nominal {nominal})", p.ticks_per_ms);
    } else {
        outln!("usb: {host}, {suspended}; radio timer: rate not measured (radio off or just started)");
    }
    // Any of these ends a sleep early while it is pending.
    let mut l = Line::new();
    let _ = write!(l, "CLIC interrupts enabled now:");
    for irq in 0..64 {
        // SAFETY: CLIC enable byte of an interrupt below 64.
        if unsafe { rt::clic_ie(irq).read_volatile() } & 1 != 0 {
            let _ = write!(l, " {irq}");
        }
    }
    console::out_line(&l).await;
    let s = &p.slow_stats;
    let ms = |ticks: u64| ticks / tpu / 1000;
    outln!(
        "slow: {}; {} sleeps, {} with the voltage lowered (not slow with a USB host active: {}); CLINT {} ticks per {} \
         cycles; with the radio on {} ms by mtime, {} ms by the radio timer; max cycles at 24 MHz: PLL relock {}, \
         voltage down {}, up {}",
        slow_name(p.slow, p.slow_idle),
        s.sleeps,
        s.volt,
        s.usb,
        s.hw_ticks,
        s.cycles,
        ms(s.radio_ticks),
        s.radio_us / 1000,
        s.lock_max,
        s.down_max,
        s.up_max
    );
}

fn slow_name(s: Option<Slow>, idle: bool) -> &'static str {
    match s {
        None => "off",
        Some(Slow::Crystal) => "xtal",
        Some(Slow::PllOff) => "pll",
        Some(Slow::Voltage) if idle => "idle (volt after 30 s without a key event, pll before)",
        Some(Slow::Voltage) => "volt",
    }
}

/// A key event (pressed or released): `power slow idle` keeps the voltage up for `VOLT_IDLE_S` after it.
pub fn key_event() {
    let now = rt::mtime();
    with_power(|p| {
        p.last_key = now;
        #[cfg(feature = "rmk")]
        {
            p.deep_since = now;
        }
    });
    if BLE_ON.load(Ordering::Relaxed) {
        ble_activity();
    }
}

/// Milliseconds since the last key event (or since boot if no key was pressed yet).
pub fn since_last_key_ms() -> u64 {
    let now = rt::mtime();
    let last = with_power(|p| p.last_key);
    let ticks_per_ms = ticks_per_us() * 1000;
    now.wrapping_sub(last) / ticks_per_ms.max(1)
}

/// Calls per piece in `power cost`.
const COST_RUNS: u32 = 1000;

/// Mean cycles of one call of `f` over `COST_RUNS` calls, the cost of an empty run (`empty`) taken off.
fn cycles(empty: u32, mut f: impl FnMut()) -> u32 {
    let t0 = rt::mcycle();
    for _ in 0..COST_RUNS {
        f();
    }
    (rt::mcycle().wrapping_sub(t0) / COST_RUNS).saturating_sub(empty)
}

/// `power cost`: the cycles of the pieces the polling loop runs on every pass since the idle sleep and the battery
/// history came (the loop slowed from about 5074 to 5665 cycles per pass with `power off`). Runs in the console task,
/// so the loop stands still for a few ms (a radio event may be missed).
async fn cost() {
    let empty = cycles(0, || black_box(()));
    let mtime = cycles(empty, || {
        black_box(rt::mtime());
    });
    let section = cycles(empty, || critical_section::with(|_| black_box(())));
    let load = cycles(empty, || {
        black_box(black_box(&RADIO_OUTPUT).load(Ordering::Relaxed));
    });
    let division = cycles(empty, || {
        black_box(black_box(rt::mtime_hz()) / 1_000_000);
    });
    let battery = cycles(empty, super::battery::poll);
    let mut why = None;
    let decision = cycles(empty, || {
        why = with_power(|p| p.decide(0)).2.err();
    });
    outln!(
        "power cost: cycles per call, mean of {COST_RUNS}, the loop's {empty} taken off: mtime read {mtime}, critical \
         section {section}, atomic load {load}, 32-bit division {division}, battery poll {battery}, power decision \
         {decision} ({})",
        why.map_or("would sleep", |w| WHY[w as usize])
    );
}

/// `power [auto|off|test SECONDS|cost|slow off|xtal|pll|volt|idle]`.
pub async fn command(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, _, _) => {}
        (Some(w @ ("auto" | "off")), None, _) => with_power(|p| {
            p.auto = w == "auto";
            p.test_until = None;
        }),
        (Some("test"), Some(n), None) => match n.parse::<u32>() {
            Ok(s @ 1..=TEST_MAX_S) => {
                let m = with_power(|p| {
                    p.test_until = Some(rt::mtime() + s as u64 * rt::mtime_hz() as u64);
                    mode(p)
                });
                outln!("power: sleeping for {s} s even with USB active (the console is slower), then back to {m}");
            }
            _ => return outln!("power test: 1 to {TEST_MAX_S} seconds"),
        },
        (Some("cost"), None, _) => return cost().await,
        (Some("slow"), Some(w), None) => {
            let slow = match w {
                "off" => None,
                "xtal" => Some(Slow::Crystal),
                "pll" => Some(Slow::PllOff),
                "volt" | "idle" => Some(Slow::Voltage),
                _ => return outln!("power slow: off, xtal, pll, volt or idle"),
            };
            with_power(|p| {
                p.slow = slow;
                p.slow_idle = w == "idle";
                p.slow_stats = SLOW_ZERO;
            });
        }
        _ => return outln!("usage: power [auto|off|test SECONDS|cost|slow off|xtal|pll|volt|idle]"),
    }
    status().await;
}

/// Compact `power [auto|off|test SECONDS|slow off|pll|idle]` command for `ctrl87-rmk`.
#[cfg(feature = "rmk")]
pub async fn command_rmk(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, _, _) => {}
        (Some(w @ ("auto" | "off")), None, _) => with_power(|p| {
            p.auto = w == "auto";
            p.test_until = None;
        }),
        #[cfg(feature = "diag-console")]
        (Some("test"), Some(n), None) => match n.parse::<u32>() {
            Ok(s @ 1..=TEST_MAX_S) => with_power(|p| {
                p.test_until = Some(rt::mtime() + s as u64 * rt::mtime_hz() as u64);
            }),
            _ => return outln!("1..{TEST_MAX_S}"),
        },
        (Some("slow"), Some(w), None) => {
            let slow = match w {
                "off" => None,
                "pll" => Some(Slow::PllOff),
                "idle" => Some(Slow::Voltage),
                _ => return outln!("off|pll|idle"),
            };
            with_power(|p| {
                p.slow = slow;
                p.slow_idle = w == "idle";
                p.slow_stats = SLOW_ZERO;
            });
        }
        (Some("deep"), Some("off"), None) => {
            DEEP_IDLE_S.store(0, Ordering::Relaxed);
            super::backlight::save_soon();
        }
        (Some("deep"), Some(n), None) => match n.parse::<u32>() {
            Ok(s @ 10..=3600) => {
                DEEP_IDLE_S.store(s as u16, Ordering::Relaxed);
                with_power(|p| p.deep_since = rt::mtime());
                super::backlight::save_soon();
            }
            _ => return outln!("off|10..3600"),
        },
        _ => return outln!("power [auto|off|test|slow|deep]"),
    }
    let p = with_power(|p| *p);
    let slow_tag = match p.slow {
        None => "off",
        Some(Slow::PllOff) => "pll",
        _ => "idle",
    };
    outln!(
        "power: {} slow={slow_tag} deep={}s sleeps={}",
        mode(&p),
        DEEP_IDLE_S.load(Ordering::Relaxed),
        p.sleeps,
    );
}
