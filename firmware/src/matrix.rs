//! Milestone M2: key-matrix scan by GPIO polling (docs/firmware-plan.md).
//!
//! The diode direction and the pad pull polarity are not known yet, so the scan measures both: at start-up it reads
//! the idle level of every matrix line with each pull setting and picks one that holds all lines at the same level;
//! then every scan drives each row in turn and reads the columns, and drives each column in turn and reads the rows.
//! Only one line is ever an output, and it drives against pulled inputs, so nothing can be shorted.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;

use crate::console::Line;
use crate::rt;
use crate::soc::{self, Pull};

pub const ROWS: usize = 7;
pub const COLS: usize = 16;
/// Row pads, row 0 first (`kscan` configuration, docs/hardware.md).
pub const ROW_PINS: [usize; ROWS] = [38, 37, 34, 32, 31, 30, 29];
/// Column pads in key-index column order (docs/layout.md), so that key index = row × 16 + column.
pub const COL_PINS: [usize; COLS] = [16, 11, 10, 14, 15, 26, 27, 28, 13, 12, 1, 0, 21, 20, 19, 18];

/// Scans with no key seen before a release is reported (eager press, delayed release).
const RELEASE_SCANS: u8 = 5;
/// More keys than this at once looks like a wiring or configuration fault, not typing: no HID report then.
pub const MAX_PLAUSIBLE_KEYS: u32 = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    RowsDrive = 0,
    ColsDrive = 1,
}

#[derive(Clone, Copy)]
pub struct Calibration {
    pub pull: Pull,
    /// The level the pulls hold the lines at; the scan drives the opposite level.
    pub idle_high: bool,
    /// Idle input masks (bit = line, rows first, then columns) with pull mode 3, mode 4 and no pull.
    pub idle: [u32; 3],
}

pub struct Matrix {
    pub cal: Option<Calibration>,
    /// Debounced state, one bit per column, per row.
    pub state: [u16; ROWS],
    release: [[u8; COLS]; ROWS],
    /// Key-down events seen per drive direction since start.
    pub downs: [u32; 2],
    pub scans: u32,
}

pub static MATRIX: Mutex<RefCell<Matrix>> = Mutex::new(RefCell::new(Matrix {
    cal: None,
    state: [0; ROWS],
    release: [[0; COLS]; ROWS],
    downs: [0; 2],
    scans: 0,
}));

fn all_pins() -> impl Iterator<Item = usize> {
    ROW_PINS.into_iter().chain(COL_PINS)
}

fn line_mask(inputs: u64) -> u32 {
    all_pins().enumerate().fold(0, |m, (i, p)| m | (((inputs >> p) & 1) as u32) << i)
}

/// Make every matrix line a GPIO input with the given pull.
fn set_inputs(pull: Pull) {
    for pin in all_pins() {
        soc::gpio_make_input(pin);
        soc::pad_config(pin, pull);
    }
}

/// Configure the matrix lines as GPIO inputs, measure their idle levels and choose the pull. Returns a log line.
pub fn init(log: &mut Line) {
    soc::clock_on(soc::CLK_PAD);
    for pin in all_pins() {
        soc::gpio_make_input(pin);
        soc::pinmux(pin, 3);
    }
    let all = (1u32 << (ROWS + COLS)) - 1;
    let mut idle = [0u32; 3];
    for (i, pull) in [Pull::Mode3, Pull::Mode4, Pull::None].into_iter().enumerate() {
        set_inputs(pull);
        rt::delay_us(500);
        idle[i] = line_mask(soc::gpio_inputs());
    }
    let pick = [(Pull::Mode3, idle[0]), (Pull::Mode4, idle[1])]
        .into_iter()
        .find_map(|(pull, m)| (m == all).then_some((pull, true)))
        .or_else(|| {
            [(Pull::Mode3, idle[0]), (Pull::Mode4, idle[1])].into_iter().find_map(|(pull, m)| (m == 0).then_some((pull, false)))
        });
    let _ = write!(log, "matrix idle: mode3 {:#08x} mode4 {:#08x} none {:#08x}; ", idle[0], idle[1], idle[2]);
    let cal = pick.map(|(pull, idle_high)| {
        set_inputs(pull);
        for pin in all_pins() {
            soc::gpio_set_level(pin, !idle_high);
        }
        let _ = write!(
            log,
            "scan with pull mode {}, drive {}",
            if pull == Pull::Mode3 { 3 } else { 4 },
            if idle_high { "low" } else { "high" }
        );
        Calibration { pull, idle_high, idle }
    });
    if cal.is_none() {
        set_inputs(Pull::None);
        let _ = write!(log, "no pull setting gives a uniform idle level: scan disabled");
    }
    critical_section::with(|cs| MATRIX.borrow_ref_mut(cs).cal = cal);
}

/// Drive each line of `drive` in turn and return, per drive line, the sense lines that followed it.
fn scan_dir<const D: usize, const S: usize>(drive: &[usize; D], sense: &[usize; S], idle_high: bool) -> [u16; D] {
    let mut hits = [0u16; D];
    for (d, &pin) in drive.iter().enumerate() {
        soc::gpio_make_output(pin);
        rt::delay_us(15);
        let inputs = soc::gpio_inputs();
        soc::gpio_make_input(pin);
        for (s, &sp) in sense.iter().enumerate() {
            let high = (inputs >> sp) & 1 != 0;
            if high != idle_high {
                hits[d] |= 1 << s;
            }
        }
    }
    hits
}

pub struct Event {
    pub row: u8,
    pub col: u8,
    pub down: bool,
    /// Which drive directions saw the key in this scan (bit 0 rows drive, bit 1 columns drive).
    pub seen_by: u8,
}

/// One scan in both directions with debouncing. Calls `on_event` for every debounced change and returns the number of
/// keys currently down, or `None` if the matrix is not calibrated.
pub fn scan(mut on_event: impl FnMut(Event)) -> Option<u32> {
    let cal = critical_section::with(|cs| MATRIX.borrow_ref(cs).cal)?;
    let by_rows = scan_dir(&ROW_PINS, &COL_PINS, cal.idle_high);
    let by_cols = scan_dir(&COL_PINS, &ROW_PINS, cal.idle_high);
    critical_section::with(|cs| {
        let mut m = MATRIX.borrow_ref_mut(cs);
        m.scans = m.scans.wrapping_add(1);
        let mut down = 0;
        for r in 0..ROWS {
            for c in 0..COLS {
                let a = by_rows[r] >> c & 1 != 0;
                let b = by_cols[c] >> r & 1 != 0;
                let raw = a || b;
                let was = m.state[r] >> c & 1 != 0;
                if raw {
                    m.release[r][c] = 0;
                    if !was {
                        m.state[r] |= 1 << c;
                        if a {
                            m.downs[Dir::RowsDrive as usize] += 1;
                        }
                        if b {
                            m.downs[Dir::ColsDrive as usize] += 1;
                        }
                        on_event(Event { row: r as u8, col: c as u8, down: true, seen_by: a as u8 | (b as u8) << 1 });
                    }
                } else if was {
                    m.release[r][c] += 1;
                    if m.release[r][c] >= RELEASE_SCANS {
                        m.release[r][c] = 0;
                        m.state[r] &= !(1 << c);
                        on_event(Event { row: r as u8, col: c as u8, down: false, seen_by: 0 });
                    }
                }
                down += (m.state[r] >> c & 1) as u32;
            }
        }
        Some(down)
    })
}

/// The current debounced state.
pub fn state() -> [u16; ROWS] {
    critical_section::with(|cs| MATRIX.borrow_ref(cs).state)
}
