//! The tilt motor (docs/hardware.md, "Tilt motor"): one brushed DC motor in the left piston (the right one is passive),
//! driven by the H-bridge `U6` (TC118S) on the daughterboard. Its direction inputs are pins 36 and 41, and pins 40 and
//! 43 are enables (perhaps the motor's supply). Started and stopped the way fw 1.13 does it (`0x13021D0E`,
//! `0x13021D3A`): both enables high, then a PWM on one direction pin; to stop, the PWM off, then both enables low.
//!
//! - **PWM:** fw 1.13's values, a 1 µs period and the compare at 900 ns (`0x13029080`), here from a 24 MHz input
//!   (`clock::pwm_clock_on`): period 24, compare 21. Channel 1 drives pin 41 (up), channel 2 pin 36 (down) (fw 1.13
//!   takes the first free ones; its channel 0 is a 1 µs time base). The speed matches fw 1.13's (the user, 2026-11-17).
//! - **Stopped,** both direction pins are GPIO outputs driving low, the TC118S's standby (both outputs open), as
//!   `soc::safe_pins` leaves them at start-up. fw 1.13 leaves them on their stopped PWM channels instead.
//! - There is no end stop and no position sensor: the motor stalls at the end of travel for as long as it is driven.
//!   Limiting the run time is the caller's job (M3's `tilt.rs`).

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::clock;
use crate::soc::{self, modify, read, write};

/// The enables, both high while the motor runs; fw 1.13 sets them in this order and clears them in this order.
const ENABLE_PINS: [usize; 2] = [40, 43];

/// Channel n of the eight PWM/timer channels is at `PWM_BASE + 0x1000 · n`.
const PWM_BASE: usize = 0xB010_1000;
/// Bit n set: channel n runs in PWM mode.
const PWM_ENABLE: usize = 0xB010_0004;
const CTRL: usize = 0x00;
const CTRL_RUN: u32 = 1 << 1;
const CTRL_PWM: u32 = 1 << 2;
/// Written 1 at start and 0 at stop by fw 1.13 (an interrupt enable, hypothesis).
const START: usize = 0x08;
const PRESCALE: usize = 0x0C;
const COMPARE: usize = 0x10;
const COUNTER: usize = 0x14;
const CLEAR: usize = 0x1C;
const PERIOD: usize = 0x20;
/// The pin function of channel n is `PWM_FUNC + n` (`0x13029D0A`).
const PWM_FUNC: u32 = 0x18;

const INPUT_HZ: u64 = 24_000_000;
pub const PERIOD_TICKS: u32 = (INPUT_HZ * 1000 / 1_000_000_000) as u32;
pub const COMPARE_TICKS: u32 = (INPUT_HZ * 900 / 1_000_000_000) as u32;

/// The two directions (on silicon, M3 0.32, 2026-11-17): the PWM on pin 41 raises the back of the keyboard, on pin 36
/// it lowers it. fw 1.13's tilt buttons: the upper one, vendor function `0x4F`, is up; the lower one, `0x50`, down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Up,
    Down,
}

impl Dir {
    pub const ALL: [Dir; 2] = [Dir::Up, Dir::Down];

    pub fn pin(self) -> usize {
        match self {
            Dir::Up => 41,
            Dir::Down => 36,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Dir::Up => "up",
            Dir::Down => "down",
        }
    }

    fn channel(self) -> usize {
        match self {
            Dir::Up => 1,
            Dir::Down => 2,
        }
    }

    fn base(self) -> usize {
        PWM_BASE + 0x1000 * self.channel()
    }
}

static READY: AtomicBool = AtomicBool::new(false);
/// 0 stopped, else the running `Dir` + 1.
static RUNNING: AtomicU8 = AtomicU8::new(0);

/// The channels' set-up as fw 1.13's `0x130103F4` does it, once: control 8, then 1, no prescaler.
fn ready() {
    if READY.swap(true, Ordering::Relaxed) {
        return;
    }
    clock::pwm_clock_on();
    for d in Dir::ALL {
        let b = d.base();
        write(b + CTRL, 8);
        write(b + CTRL, 1);
        write(b + PRESCALE, 0);
    }
}

/// Drive the motor in `dir` until `stop`. Stops first if it runs.
pub fn start(dir: Dir) {
    stop();
    ready();
    for pin in ENABLE_PINS {
        soc::gpio_set_level(pin, true);
    }
    let b = dir.base();
    write(b + COMPARE, COMPARE_TICKS);
    write(b + CLEAR, 0);
    write(b + PERIOD, PERIOD_TICKS);
    modify(b + CTRL, |v| v | CTRL_PWM);
    write(b + START, 1);
    modify(b + CTRL, |v| v | CTRL_RUN);
    modify(PWM_ENABLE, |v| v | 1 << dir.channel());
    soc::pinmux(dir.pin(), PWM_FUNC + dir.channel() as u32);
    RUNNING.store(dir as u8 + 1, Ordering::Relaxed);
}

/// Stop the motor: both direction pins low (the TC118S's standby) at once, then the PWM channels off, then the enables
/// low. Safe to call at any time.
pub fn stop() {
    for d in Dir::ALL {
        soc::gpio_output_low(d.pin());
    }
    if READY.load(Ordering::Relaxed) {
        for d in Dir::ALL {
            let b = d.base();
            write(b + START, 0);
            modify(b + CTRL, |v| v & !CTRL_RUN);
            modify(PWM_ENABLE, |v| v & !(1 << d.channel()));
        }
    }
    for pin in ENABLE_PINS {
        soc::gpio_set_level(pin, false);
    }
    RUNNING.store(0, Ordering::Relaxed);
}

pub fn running() -> Option<Dir> {
    match RUNNING.load(Ordering::Relaxed) {
        0 => None,
        n => Some(Dir::ALL[n as usize - 1]),
    }
}

/// A channel's registers, for the console.
pub struct Regs {
    pub ctrl: u32,
    pub counter: u32,
    pub compare: u32,
    pub period: u32,
}

/// The input clock's register (`0xB06000A0`), the PWM enable bits and both channels' registers (`Dir::ALL` order);
/// `None` before the first start (the clock may be off).
pub fn regs() -> Option<(u32, u32, [Regs; 2])> {
    if !READY.load(Ordering::Relaxed) {
        return None;
    }
    let ch = |d: Dir| {
        let b = d.base();
        Regs { ctrl: read(b + CTRL), counter: read(b + COUNTER), compare: read(b + COMPARE), period: read(b + PERIOD) }
    };
    Some((read(soc::CLOCK_BASE + 0xA0), read(PWM_ENABLE), Dir::ALL.map(ch)))
}
