//! Key-matrix scan by GPIO polling (docs/firmware-plan.md, M3).
//!
//! Confirmed on the keyboard with the M2 diag build (2026-11-13): every line is pulled up (pad pull mode 3), a column
//! driven low pulls the rows of its pressed keys low through the diodes. So a scan drives one column low at a time
//! and reads the rows. Lines are only ever driven low, against pulled-up inputs, so no two outputs can fight.
//!
//! While no key is down, a scan first drives all columns low at once and reads the rows once (`rows_closed`): if no
//! row follows, no key is closed, so the per-column pass is skipped. That is the common case, and it busy-waits one
//! settle time instead of 16, so the idle sleep (`power.rs` in M3) gets most of that time.
//!
//! Debounce like the vendor (`0x130223BA`, docs/layout.md): a press is reported at the first scan that sees it; a
//! release only after the key has been seen open for `RELEASE_US`.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;

use crate::console::Line;
use crate::rt;
use crate::soc::{self, Pull};

pub const ROWS: usize = 7;
pub const COLS: usize = 16;
pub const KEYS: usize = ROWS * COLS;
/// Row pads, row 0 first (`kscan` configuration, docs/hardware.md).
pub const ROW_PINS: [usize; ROWS] = [38, 37, 34, 32, 31, 30, 29];
/// Column pads in key-index column order, so that key index = row × 16 + column. This is the order of the vendor's
/// `kscan` pin list (confirmed with the M3 key test, 2026-11-13; docs/layout.md).
pub const COL_PINS: [usize; COLS] = [16, 11, 10, 14, 15, 26, 27, 28, 18, 19, 20, 21, 13, 12, 1, 0];
/// All row bits of a row mask.
const ROW_BITS: u8 = (1 << ROWS) - 1;

/// Time a driven column gets before the rows are read; it also lets the rows recover through their pull-ups
/// before the next column. The M2 diag build used the same value.
const SETTLE_US: u32 = 15;
pub const SCAN_PERIOD_US: u32 = 1000;
/// The vendor reloads its release countdown with `0x38` ticks on every tick a key is seen closed. The tick is
/// probably 125 µs (the debounce runs when its microsecond clock has advanced by more than `0x7C`), so 7 ms.
pub const RELEASE_US: u32 = 7000;
const RELEASE_SCANS: u8 = (RELEASE_US / SCAN_PERIOD_US) as u8;

pub struct Matrix {
    /// Row inputs with no column driven, read at start-up (bit set = high; all set is expected).
    pub idle_rows: u8,
    /// Debounced state, one bit per column, per row.
    pub state: [u16; ROWS],
    release: [[u8; COLS]; ROWS],
    pub scans: u32,
    /// Scans that found no key closed with all columns driven and skipped the per-column pass (`rows_closed`).
    pub quick: u32,
    pub presses: u32,
}

pub static MATRIX: Mutex<RefCell<Matrix>> = Mutex::new(RefCell::new(Matrix {
    idle_rows: 0,
    state: [0; ROWS],
    release: [[0; COLS]; ROWS],
    scans: 0,
    quick: 0,
    presses: 0,
}));

fn row_mask(inputs: u64) -> u8 {
    ROW_PINS.iter().enumerate().fold(0, |m, (i, &p)| m | (((inputs >> p) & 1) as u8) << i)
}

/// Make every matrix line a pulled-up GPIO input, preset the columns' output level to low, and record the rows' idle
/// levels (see `describe`). Part of the start-up that runs before anything in XIP, so it does not format text.
pub fn init() {
    soc::clock_on(soc::CLK_PAD);
    for pin in ROW_PINS.into_iter().chain(COL_PINS) {
        soc::gpio_make_input(pin);
        soc::pinmux(pin, 3);
        soc::pad_config(pin, Pull::Mode3);
    }
    for pin in COL_PINS {
        soc::gpio_set_level(pin, false);
    }
    rt::delay_us(500);
    let idle = row_mask(soc::gpio_inputs());
    critical_section::with(|cs| MATRIX.borrow_ref_mut(cs).idle_rows = idle);
}

/// Append the idle row levels found by `init` to `log`.
pub fn describe(log: &mut Line) {
    let idle = critical_section::with(|cs| MATRIX.borrow_ref(cs).idle_rows);
    let _ = write!(log, "matrix: rows idle {idle:#04x}{}", if idle == ROW_BITS { "" } else { " (expected 0x7f: a row is held low)" });
}

/// Drive each column low in turn and return, per column, the rows that followed it (bit set = key closed).
fn scan_raw() -> [u8; COLS] {
    let mut hits = [0u8; COLS];
    for (c, &pin) in COL_PINS.iter().enumerate() {
        soc::gpio_make_output(pin);
        rt::delay_us(SETTLE_US);
        let inputs = soc::gpio_inputs();
        soc::gpio_make_input(pin);
        hits[c] = !row_mask(inputs) & ROW_BITS;
    }
    hits
}

/// Drive all columns low at once, for the same settle time as one column, and return the rows that followed (bit set
/// = a key closed somewhere in that row). Any closed key pulls its row low through its diode, whichever other keys
/// are closed, so 0 means that no key is closed: the per-column pass would return all zeros.
fn rows_closed() -> u8 {
    for pin in COL_PINS {
        soc::gpio_make_output(pin);
    }
    rt::delay_us(SETTLE_US);
    let inputs = soc::gpio_inputs();
    for pin in COL_PINS {
        soc::gpio_make_input(pin);
    }
    !row_mask(inputs) & ROW_BITS
}

pub struct Event {
    pub row: u8,
    pub col: u8,
    pub down: bool,
}

/// Whether a key is closed right now (one scan, no debounce).
pub fn key_closed(row: usize, col: usize) -> bool {
    scan_raw()[col] >> row & 1 != 0
}

/// Esc held while the firmware starts: reboot into the ROM USB loader, like QMK's "bootmagic lite". A way to flash
/// without `JP1` that does not depend on the USB console. Call after `init`.
pub fn loader_if_esc_held() {
    if key_closed(0, 0) {
        soc::system_reset(Some(3));
    }
}

impl Event {
    pub fn index(&self) -> usize {
        self.row as usize * COLS + self.col as usize
    }
}

/// One scan with debouncing. Calls `on_event` for every debounced change and returns the number of keys down.
///
/// While no key is down (debounced), `rows_closed` comes first: if it finds no key closed, the per-column pass would
/// find none either and the debounce would change nothing (a release countdown runs only for a key that is down), so
/// both are skipped. While a key is down, the scan is the per-column pass alone, so its timing is unchanged then.
pub fn scan(mut on_event: impl FnMut(Event)) -> u32 {
    let none_down = critical_section::with(|cs| MATRIX.borrow_ref(cs).state == [0; ROWS]);
    if none_down && rows_closed() == 0 {
        critical_section::with(|cs| {
            let mut m = MATRIX.borrow_ref_mut(cs);
            m.scans = m.scans.wrapping_add(1);
            m.quick = m.quick.wrapping_add(1);
        });
        return 0;
    }
    let raw = scan_raw();
    critical_section::with(|cs| {
        let mut m = MATRIX.borrow_ref_mut(cs);
        m.scans = m.scans.wrapping_add(1);
        let mut down = 0;
        for r in 0..ROWS {
            for c in 0..COLS {
                let closed = raw[c] >> r & 1 != 0;
                let was = m.state[r] >> c & 1 != 0;
                if closed {
                    m.release[r][c] = 0;
                    if !was {
                        m.state[r] |= 1 << c;
                        m.presses = m.presses.wrapping_add(1);
                        on_event(Event { row: r as u8, col: c as u8, down: true });
                    }
                } else if was {
                    m.release[r][c] += 1;
                    if m.release[r][c] >= RELEASE_SCANS {
                        m.release[r][c] = 0;
                        m.state[r] &= !(1 << c);
                        on_event(Event { row: r as u8, col: c as u8, down: false });
                    }
                }
                down += (m.state[r] >> c & 1) as u32;
            }
        }
        down
    })
}
