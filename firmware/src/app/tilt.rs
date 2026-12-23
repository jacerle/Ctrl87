//! The tilt (0.32, position estimate 0.33): the two buttons to the right of the display (fw 1.13's vendor functions
//! `0x4F` up and `0x50` down, `keymap::VENDOR_TILT_*`) run the motor in the left piston (`ctrl87_fw::motor`) while one
//! is held, as fw 1.13 does. There is no end stop and no sensor: at the end of travel the motor stalls for as long as
//! it is driven (docs/hardware.md, "Tilt motor"; wishlist T1). So each run is limited by an estimate of the position.
//!
//! - **Position estimate:** an interval `lo..=hi` in millionths of the travel (0 flat, `FULL` the top) that surely holds
//!   the piston, moved by the run times at the travel times `up_ms`/`down_ms` (full travel each way, about 15 s on
//!   silicon, 2026-11-17). After a power-on it is the whole travel.
//! - **Limit per run:** the time to the end from the far side of the interval (up: from `lo`, down: from `hi`), plus
//!   `MARGIN_MS`. A run that uses its whole limit has reached the end, so the interval collapses there: the estimate is
//!   re-zeroed at every end. Between end hits the stall at an end is at most the estimate's error plus the margin.
//! - **Kept across restarts** in `.noinit` (with a check word; not across a power loss): at the start of a run the
//!   interval as it could be at the run's end, at the end of a run the interval after it, so that a restart in the
//!   middle (a hang, then the watchdog) leaves a safe interval.
//! - A run ends when its button is released, at its limit, or when a tilt button goes down while it runs (both
//!   buttons: fw 1.13 would drive both inputs). After a stop at the limit or by a press, nothing runs until both
//!   buttons are up.
//! - Every run is logged with its direction, length, end and the interval after it.
//! - Console: `tilt` (state, estimate, limits, last run, PWM registers), `tilt up|down [MS]` (a run of MS ms or to the
//!   estimated end, never past the limit), `tilt stop`, `tilt travel UP_MS DOWN_MS` (RAM only), `tilt forget`.
//! - A restart stops the motor too: the reset leaves both direction pins undriven, and the TC118S pulls its inputs low
//!   (standby); `soc::safe_pins` then drives them low. If the loop hangs, the watchdog restarts the chip after 5.6 s.

use core::cell::{RefCell, UnsafeCell};
use core::fmt::Write;
use core::mem::MaybeUninit;

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::keymap::{VENDOR_TILT_DOWN, VENDOR_TILT_UP};
use crate::motor::{self, Dir};
use crate::rt;

/// The position scale: 0 is flat, `FULL` the top.
const FULL: u32 = 1_000_000;
/// Full travel up and down at fw 1.13's drive (ms), measured on silicon (2026-11-17, M3 0.32/0.33, held from one end
/// to the other, release times by the user): up 17000 + 851, and 17789 + 72 + 399 with about 0.3 s of strain at the
/// top; down 6000 + 6000 + 2672, 14879 and 15191, released at flat.
const UP_MS: u32 = 18_000;
const DOWN_MS: u32 = 15_000;
/// Added to each run's limit: the stall at an end when the estimate is right (the user's choice, 2026-11-17).
const MARGIN_MS: u32 = 1_000;
/// `tilt travel` accepts this range (ms).
const TRAVEL_MS: core::ops::RangeInclusive<u32> = 1_000..=60_000;
/// The emulator's run (`TILT_SELFTEST`).
const SELFTEST_MS: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Released,
    Limit,
    Pressed,
    Console,
}

#[derive(Clone, Copy)]
struct Run {
    dir: Dir,
    start: u64,
    until: u64,
    limit_ms: u32,
    /// The limit is the whole time to the end (plus the margin), so reaching it means the end is reached.
    to_end: bool,
    /// Started by a button (else by the console or the self-test).
    button: bool,
}

#[derive(Clone, Copy)]
struct State {
    run: Option<Run>,
    /// The piston is somewhere in `lo..=hi` (millionths of the travel).
    lo: u32,
    hi: u32,
    up_ms: u32,
    down_ms: u32,
    /// The tilt buttons held: bit 0 up's, bit 1 down's.
    held: u8,
    /// After a stop at the limit or by a press: no run until both buttons are up.
    locked: bool,
    /// The last run: direction, length in ms, how it ended.
    last: Option<(Dir, u32, End)>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    run: None,
    lo: 0,
    hi: FULL,
    up_ms: UP_MS,
    down_ms: DOWN_MS,
    held: 0,
    locked: false,
    last: None,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

impl State {
    fn travel_ms(&self, dir: Dir) -> u32 {
        match dir {
            Dir::Up => self.up_ms,
            Dir::Down => self.down_ms,
        }
    }

    /// The longest run in `dir` now: to the end from the far side of the interval, plus the margin.
    fn limit_ms(&self, dir: Dir) -> u32 {
        let distance = match dir {
            Dir::Up => FULL - self.lo,
            Dir::Down => self.hi,
        };
        (distance as u64 * self.travel_ms(dir) as u64).div_ceil(FULL as u64) as u32 + MARGIN_MS
    }

    /// Move the interval by `ms` of running in `dir`; at the end if `at_end`.
    fn moved(&mut self, dir: Dir, ms: u32, at_end: bool) {
        let d = (ms as u64 * FULL as u64 / self.travel_ms(dir).max(1) as u64).min(FULL as u64) as u32;
        match dir {
            Dir::Up if at_end => (self.lo, self.hi) = (FULL, FULL),
            Dir::Up => (self.lo, self.hi) = ((self.lo + d).min(FULL), (self.hi + d).min(FULL)),
            Dir::Down if at_end => (self.lo, self.hi) = (0, 0),
            Dir::Down => (self.lo, self.hi) = (self.lo.saturating_sub(d), self.hi.saturating_sub(d)),
        }
    }
}

/// The interval kept across restarts.
#[derive(Clone, Copy)]
#[repr(C)]
struct Saved {
    magic: u32,
    lo: u32,
    hi: u32,
    check: u32,
}

const MAGIC: u32 = 0x544C_5431; // "TLT1"

impl Saved {
    fn check(magic: u32, lo: u32, hi: u32) -> u32 {
        (magic ^ lo.rotate_left(7) ^ hi.rotate_left(19)).wrapping_mul(0x0100_0193) ^ 0x811C_9DC5
    }
}

struct Slot(UnsafeCell<MaybeUninit<Saved>>);

// SAFETY: one hart; only the polling loop and the console task (same loop) touch it.
unsafe impl Sync for Slot {}

/// After the crash record (`link.x` places `.noinit.*` after `.noinit`).
#[unsafe(link_section = ".noinit.tilt")]
static SAVED: Slot = Slot(UnsafeCell::new(MaybeUninit::uninit()));

fn save(lo: u32, hi: u32) {
    let s = Saved { magic: MAGIC, lo, hi, check: Saved::check(MAGIC, lo, hi) };
    // SAFETY: the slot is ours; a volatile write followed by a D-cache clean so it is in SRAM before a WDT reset.
    unsafe { SAVED.0.get().cast::<Saved>().write_volatile(s) };
    crate::soc::dcache_clean(SAVED.0.get() as usize, core::mem::size_of::<Saved>());
}

/// At start-up: the interval kept across the restart, if valid (else the whole travel). Logged.
pub fn load() {
    // SAFETY: any bit pattern is a valid `Saved`; the check word tells a kept record from leftovers.
    let s = unsafe { SAVED.0.get().cast::<Saved>().read_volatile() };
    let kept = s.magic == MAGIC && s.lo <= s.hi && s.hi <= FULL && s.check == Saved::check(s.magic, s.lo, s.hi);
    let (lo, hi) = if kept { (s.lo, s.hi) } else { (0, FULL) };
    with_state(|st| (st.lo, st.hi) = (lo, hi));
    save(lo, hi);
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = write!(l, "tilt: position ");
        percent(&mut l, lo, hi);
        let _ = write!(
            l,
            "{}",
            if kept { ", kept across the restart" } else { " (not known: no record from before)" }
        );
        console::log_line(&l);
    }
}

fn percent(l: &mut Line, lo: u32, hi: u32) {
    let (a, b) = (lo / (FULL / 100), hi.div_ceil(FULL / 100));
    let _ = if a == b { write!(l, "{a} %") } else { write!(l, "{a}-{b} %") };
}

fn ticks_per_ms() -> u64 {
    (rt::mtime_hz() / 1000) as u64
}

fn bit(dir: Dir) -> u8 {
    match dir {
        Dir::Up => 1,
        Dir::Down => 2,
    }
}

/// Run in `dir` for at most `ms` (`None`: to the estimated end), never past the limit.
#[inline(never)]
fn start(dir: Dir, ms: Option<u32>, button: bool) {
    let now = rt::mtime();
    let (limit_ms, to_end, lo, hi) = with_state(|s| {
        let limit = s.limit_ms(dir);
        let ms = ms.map_or(limit, |m| m.min(limit));
        (ms, ms == limit, s.lo, s.hi)
    });
    // Where it could be once this run ends, in case the chip restarts before `finish`.
    match dir {
        Dir::Up => save(lo, FULL),
        Dir::Down => save(0, hi),
    }
    motor::start(dir);
    let until = now + limit_ms as u64 * ticks_per_ms();
    with_state(|s| s.run = Some(Run { dir, start: now, until, limit_ms, to_end, button }));
}

/// End the run (if any), move the estimate and log it.
#[inline(never)]
fn finish(end: End) {
    motor::stop();
    let now = rt::mtime();
    let Some((run, ms, lo, hi)) = with_state(|s| {
        let r = s.run.take()?;
        let ms = (((now - r.start) / ticks_per_ms().max(1)) as u32).min(r.limit_ms);
        s.moved(r.dir, ms, end == End::Limit && r.to_end);
        s.last = Some((r.dir, ms, end));
        if matches!(end, End::Limit | End::Pressed) && s.held != 0 {
            s.locked = true;
        }
        Some((r, ms, s.lo, s.hi))
    }) else {
        return;
    };
    save(lo, hi);
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = write!(l, "tilt: {} ran {ms} ms, ", run.dir.name());
        let _ = match end {
            End::Released => write!(l, "button released"),
            End::Limit if run.to_end => write!(l, "stopped at its {} ms limit (the end)", run.limit_ms),
            End::Limit => write!(l, "stopped after its {} ms", run.limit_ms),
            End::Pressed => write!(l, "stopped: a tilt button went down"),
            End::Console => write!(l, "stopped from the console"),
        };
        let _ = write!(l, "; position ");
        percent(&mut l, lo, hi);
        console::log_line(&l);
    }
    #[cfg(not(feature = "diag-logs"))]
    let _ = (run, ms, end);
}

/// A tilt button went down or up (`keymap::VENDOR_TILT_*`; other functions are ignored).
#[inline(never)]
pub fn key(func: u8, down: bool) {
    let dir = match func {
        VENDOR_TILT_UP => Dir::Up,
        VENDOR_TILT_DOWN => Dir::Down,
        _ => return,
    };
    enum Then {
        Start,
        Finish(End),
        Nothing,
    }
    let then = with_state(|s| {
        if down {
            s.held |= bit(dir);
        } else {
            s.held &= !bit(dir);
        }
        let then = match (s.run, down) {
            (Some(_), true) => Then::Finish(End::Pressed),
            (None, true) if !s.locked => Then::Start,
            (Some(r), false) if r.button && r.dir == dir => Then::Finish(End::Released),
            _ => Then::Nothing,
        };
        if s.held == 0 {
            s.locked = false;
        }
        then
    });
    match then {
        Then::Start => start(dir, None, true),
        // Stays locked until both buttons are up (`finish` sees one held).
        Then::Finish(end) => finish(end),
        Then::Nothing => {}
    }
}

/// On every pass: end a run whose time is up.
pub fn poll() {
    if motor::running().is_none() {
        return;
    }
    let now = rt::mtime();
    if with_state(|s| s.run.is_some_and(|r| now >= r.until)) {
        finish(End::Limit);
    }
}

/// When the idle sleep must end at the latest (`mtime`; `u64::MAX` for no run).
pub fn wake_at() -> u64 {
    if motor::running().is_none() {
        return u64::MAX;
    }
    with_state(|s| s.run.map_or(u64::MAX, |r| r.until))
}

/// For the emulator (`TILT_SELFTEST`): a run up as from its button, for `SELFTEST_MS`.
pub fn selftest_start() {
    start(Dir::Up, Some(SELFTEST_MS), true);
}

pub fn running() -> bool {
    motor::running().is_some()
}

async fn status() {
    let s = with_state(|s| *s);
    let now = rt::mtime();
    let mut l = Line::new();
    let _ = match s.run {
        Some(r) => write!(
            l,
            "tilt: running {} for {} ms of {} ms ({})",
            r.dir.name(),
            (now - r.start) / ticks_per_ms().max(1),
            r.limit_ms,
            if r.button { "button" } else { "console" }
        ),
        None => write!(l, "tilt: stopped"),
    };
    let _ = write!(l, "; position ");
    percent(&mut l, s.lo, s.hi);
    let _ = write!(
        l,
        "; travel up {} ms, down {} ms, margin {MARGIN_MS} ms; limits now up {} ms, down {} ms",
        s.up_ms,
        s.down_ms,
        s.limit_ms(Dir::Up),
        s.limit_ms(Dir::Down)
    );
    console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "tilt: buttons held: up {}, down {}", s.held & 1 != 0, s.held & 2 != 0);
    if s.locked {
        let _ = write!(l, " (locked until both are up)");
    }
    if let Some((dir, ms, end)) = s.last {
        let how = match end {
            End::Released => "released",
            End::Limit => "limit",
            End::Pressed => "button pressed",
            End::Console => "console",
        };
        let _ = write!(l, "; last run: {} {ms} ms ({how})", dir.name());
    }
    console::out_line(&l).await;
    match motor::regs() {
        Some((clock, enable, [up, down])) => outln!(
            "pwm: clock 0x{clock:08x}, enable 0x{enable:x}; up (pin 41) ctrl 0x{:x} counter {} compare {} period {}; \
             down (pin 36) ctrl 0x{:x} counter {} compare {} period {} (expected compare {} period {})",
            up.ctrl,
            up.counter,
            up.compare,
            up.period,
            down.ctrl,
            down.counter,
            down.compare,
            down.period,
            motor::COMPARE_TICKS,
            motor::PERIOD_TICKS
        ),
        None => outln!("pwm: not set up yet (no run since start-up)"),
    }
}

/// `tilt [up|down [MS]|stop|travel UP_MS DOWN_MS|forget]`.
pub async fn command(args: &str) {
    const USAGE: &str = "usage: tilt [up|down [MS]|stop|travel UP_MS DOWN_MS|forget]";
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next(), words.next()) {
        (None, ..) => {}
        (Some("stop"), None, ..) => finish(End::Console),
        (Some(d @ ("up" | "down")), ms, None, _) => {
            let ms = match ms.map(str::parse::<u32>) {
                None => None,
                Some(Ok(ms @ 1..)) => Some(ms),
                Some(_) => return outln!("tilt: MS from 1 (the run never passes its limit)"),
            };
            finish(End::Console);
            start(if d == "up" { Dir::Up } else { Dir::Down }, ms, false);
        }
        (Some("travel"), Some(up), Some(down), None) => match (up.parse::<u32>(), down.parse::<u32>()) {
            (Ok(up), Ok(down)) if TRAVEL_MS.contains(&up) && TRAVEL_MS.contains(&down) => {
                with_state(|s| (s.up_ms, s.down_ms) = (up, down));
            }
            _ => return outln!("tilt travel: {} to {} ms each", TRAVEL_MS.start(), TRAVEL_MS.end()),
        },
        (Some("forget"), None, ..) => {
            if with_state(|s| s.run.is_some()) {
                return outln!("tilt: running; stop it first");
            }
            with_state(|s| (s.lo, s.hi) = (0, FULL));
            save(0, FULL);
        }
        _ => return outln!("{USAGE}"),
    }
    status().await;
}
