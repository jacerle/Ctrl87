//! The tilt (0.32): the two buttons to the right of the display (fw 1.13's vendor functions `0x50` and `0x4F`,
//! `keymap::VENDOR_TILT_*`) run the motor in the left piston (`ctrl87_fw::motor`) while one is held, as fw 1.13 does,
//! but at most `MAX_RUN_MS` per press: there is no end stop, and at the end of travel the motor stalls for as long as
//! it is driven (docs/hardware.md, "Tilt motor"; wishlist T1). Full travel takes about 5 s (the user, by eye).
//!
//! - A run ends when its button is released, at the limit, or when a tilt button goes down while it runs (both
//!   buttons held: fw 1.13 would drive both inputs). After a stop at the limit or by a press, nothing runs until both
//!   buttons are up.
//! - Every run is logged with its direction, length and end, for measuring the travel times (wishlist T2).
//! - Console: `tilt` (state, last run, PWM registers), `tilt 36|41 MS` (a run of MS ms, at most `MAX_RUN_MS`),
//!   `tilt stop`.
//! - A restart stops the motor too: the reset leaves both direction pins undriven, and the TC118S pulls its inputs low
//!   (standby); `soc::safe_pins` then drives them low. If the loop hangs, the watchdog restarts the chip after 5.6 s.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use ctrl87_fw::console::{self, Line};
use ctrl87_fw::keymap::{VENDOR_TILT_PIN36, VENDOR_TILT_PIN41};
use ctrl87_fw::motor::{self, Dir};
use ctrl87_fw::{outln, rt};

/// The longest run: full travel (about 5 s) and a margin, so that one press from either end reaches the other.
pub const MAX_RUN_MS: u32 = 6000;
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
    /// Started by a button (else by the console or the self-test).
    button: bool,
}

struct State {
    run: Option<Run>,
    /// The tilt buttons held: bit 0 pin 36's, bit 1 pin 41's.
    held: u8,
    /// After a stop at the limit or by a press: no run until both buttons are up.
    locked: bool,
    /// The last run: direction, length in ms, how it ended.
    last: Option<(Dir, u32, End)>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State { run: None, held: 0, locked: false, last: None }));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

fn ticks_per_ms() -> u64 {
    (rt::mtime_hz() / 1000) as u64
}

fn bit(dir: Dir) -> u8 {
    match dir {
        Dir::Pin36 => 1,
        Dir::Pin41 => 2,
    }
}

#[inline(never)]
fn start(dir: Dir, limit_ms: u32, button: bool) {
    let now = rt::mtime();
    let until = now + limit_ms as u64 * ticks_per_ms();
    motor::start(dir);
    with_state(|s| s.run = Some(Run { dir, start: now, until, limit_ms, button }));
}

/// End the run (if any) and log it.
#[inline(never)]
fn finish(end: End) {
    motor::stop();
    let now = rt::mtime();
    let Some(r) = with_state(|s| {
        let r = s.run.take()?;
        let ms = ((now - r.start) / ticks_per_ms().max(1)) as u32;
        s.last = Some((r.dir, ms, end));
        if matches!(end, End::Limit | End::Pressed) && s.held != 0 {
            s.locked = true;
        }
        Some((r, ms))
    }) else {
        return;
    };
    let (run, ms) = r;
    let mut l = Line::new();
    let _ = write!(l, "tilt: pin {} ran {ms} ms, ", run.dir.pin());
    let _ = match end {
        End::Released => write!(l, "button released"),
        End::Limit => write!(l, "stopped at its {} ms limit", run.limit_ms),
        End::Pressed => write!(l, "stopped: a tilt button went down"),
        End::Console => write!(l, "stopped from the console"),
    };
    console::log_line(&l);
}

/// A tilt button went down or up (`keymap::VENDOR_TILT_*`; other functions are ignored).
#[inline(never)]
pub fn key(func: u8, down: bool) {
    let dir = match func {
        VENDOR_TILT_PIN36 => Dir::Pin36,
        VENDOR_TILT_PIN41 => Dir::Pin41,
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
        Then::Start => start(dir, MAX_RUN_MS, true),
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

/// For the emulator (`TILT_SELFTEST`): a run on pin 41 as from its button, with a `SELFTEST_MS` limit.
pub fn selftest_start() {
    start(Dir::Pin41, SELFTEST_MS, true);
}

pub fn running() -> bool {
    motor::running().is_some()
}

async fn status() {
    let (run, held, locked, last) = with_state(|s| (s.run, s.held, s.locked, s.last));
    let now = rt::mtime();
    let mut l = Line::new();
    let _ = match run {
        Some(r) => write!(
            l,
            "tilt: running on pin {} for {} ms of {} ms ({})",
            r.dir.pin(),
            (now - r.start) / ticks_per_ms().max(1),
            r.limit_ms,
            if r.button { "button" } else { "console" }
        ),
        None => write!(l, "tilt: stopped"),
    };
    let _ = write!(l, "; buttons held: pin 36 {}, pin 41 {}", held & 1 != 0, held & 2 != 0);
    if locked {
        let _ = write!(l, " (locked until both are up)");
    }
    if let Some((dir, ms, end)) = last {
        let how = match end {
            End::Released => "released",
            End::Limit => "limit",
            End::Pressed => "button pressed",
            End::Console => "console",
        };
        let _ = write!(l, "; last run: pin {} {ms} ms ({how})", dir.pin());
    }
    console::out_line(&l).await;
    match motor::regs() {
        Some((clock, enable, [p36, p41])) => outln!(
            "pwm: clock 0x{clock:08x}, enable 0x{enable:x}; pin 36 ctrl 0x{:x} counter {} compare {} period {}; pin 41 \
             ctrl 0x{:x} counter {} compare {} period {} (expected compare {} period {})",
            p36.ctrl,
            p36.counter,
            p36.compare,
            p36.period,
            p41.ctrl,
            p41.counter,
            p41.compare,
            p41.period,
            motor::COMPARE_TICKS,
            motor::PERIOD_TICKS
        ),
        None => outln!("pwm: not set up yet (no run since start-up)"),
    }
}

/// `tilt [36|41 MS|stop]`.
pub async fn command(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, _, _) => {}
        (Some("stop"), None, _) => finish(End::Console),
        (Some(pin @ ("36" | "41")), Some(ms), None) => match ms.parse::<u32>() {
            Ok(ms @ 1..=MAX_RUN_MS) => {
                finish(End::Console);
                start(if pin == "36" { Dir::Pin36 } else { Dir::Pin41 }, ms, false);
            }
            _ => return outln!("tilt: 1 to {MAX_RUN_MS} ms"),
        },
        _ => return outln!("usage: tilt [36|41 MS|stop]"),
    }
    status().await;
}
