//! Key matrix: the scan, in one of two modes, and the debounce they share (docs/firmware-plan.md, M3).
//!
//! **GPIO mode (RMK's mode after every reset; M3 asks for hardware mode at start-up, and the Esc check at start-up
//! always scans by GPIO).** Confirmed on the keyboard with the M2 diag build (2026-11-13): every line is pulled up (pad
//! pull mode 3), a column driven low pulls the rows of its pressed keys low through the diodes. So a scan drives one
//! column low at a time and reads the rows. Lines are only ever driven low, against pulled-up inputs, so no two outputs
//! can fight. While no key is down, a scan first drives all columns low at once and reads the rows once
//! (`rows_closed`): if no row follows, no key is closed, so the per-column pass is skipped. That is the common case,
//! and it busy-waits one settle time instead of 16, so the idle sleep (`power.rs` in M3) gets most of that time. The
//! caller scans every `SCAN_PERIOD_US`.
//!
//! **Hardware mode (`hw`, console `scan hw`; M3's default since 0.18).** The `kscan` block scans and reports key
//! changes (`kscan.rs`); `scan` only reads what it reported, so the caller may call it on every pass, and a sleeping CPU
//! wakes on interrupt 45 instead of every millisecond (`next_release` tells it when a release falls due). Works on
//! silicon (2026-11-16, M3 0.14). The switch (either way) waits until no key is down, so the block starts from all
//! keys open, as its events (toggles) assume, and the Enter of the console command is not cut off; from GPIO mode it
//! also waits until a quick scan finds no key closed (at start-up nothing has been debounced yet).
//!
//! **Debounce** like the vendor (`0x130223BA`, docs/layout.md): a press is reported as soon as the key is seen closed;
//! a release once the key has been open since it was last seen closed `RELEASE_US` ago. With the GPIO scan "last seen
//! closed" is the last scan that saw it closed; with `kscan`, the event that opened it.
//!
//! **`kscan` bounces (0.38):** as fw 1.13 (`0x3000B4FA`, docs/hardware.md "How fw 1.13 rides out a bounce"), an event
//! within `LOCKOUT_US` of the key's last accepted one is dropped, so a bounce's later edges never flip the key; the row
//! words asked for after every batch give the levels. On top of fw 1.13, a release that falls due is only reported once
//! row words raised after that time still show the key open (they are asked for then), so a lost edge or row words read
//! during a bounce cannot release a held key (M3 0.37 dropped a held Shift that way; analysis-log.md 2026-11-22). When
//! the block raised row words is only known to lie between two passes, so they count from the earlier one
//! (`polled_at`), not from the pass that reads them; and row words that come in the same pass as events are not
//! applied (`kscan::poll`), as they may predate those events.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;

use crate::console::Line;
use crate::kscan::{self, Pads, Report};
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
/// Compact SRAM copies of `ROW_PINS` and `COL_PINS` for `init` (`xip::early_start`) and the GPIO scan hot path.
#[unsafe(link_section = ".sram.rodata.matrix")]
static ROW_PINS_SRAM: [u8; ROWS] = [38, 37, 34, 32, 31, 30, 29];
#[unsafe(link_section = ".sram.rodata.matrix")]
static COL_PINS_SRAM: [u8; COLS] = [16, 11, 10, 14, 15, 26, 27, 28, 18, 19, 20, 21, 13, 12, 1, 0];
/// All row bits of a row mask.
const ROW_BITS: u8 = (1 << ROWS) - 1;

/// Time a driven column gets before the rows are read; it also lets the rows recover through their pull-ups
/// before the next column. The M2 diag build used the same value.
const SETTLE_US: u32 = 15;
/// After a pin wake from deep sleep, Esc must stay held this long for the ROM loader (`loader_if_esc_held`).
const ESC_WAKE_HOLD_MS: u32 = 1500;
pub const SCAN_PERIOD_US: u32 = 1000;
/// The vendor reloads its release countdown with `0x38` ticks on every tick a key is seen closed. The tick is
/// probably 125 µs (the debounce runs when its microsecond clock has advanced by more than `0x7C`), so 7 ms.
pub const RELEASE_US: u32 = 7000;
/// fw 1.13's per-key lock-out after an accepted event (its "filter time", 10.0 ms, `0x2000E66C` = 10 000 µs).
const LOCKOUT_US: u32 = 10_000;

/// A scan mode change asked for by the console, applied by `scan` once no key is down. `Hw` may end by itself after a
/// number of seconds (a test: the way back if the block's keys do not work and no other keyboard is at hand).
#[derive(Clone, Copy)]
enum Request {
    Gpio,
    Hw(Pads, Option<u32>),
}

pub struct Matrix {
    /// Row inputs with no column driven, read at start-up (bit set = high; all set is expected).
    pub idle_rows: u8,
    /// Debounced state, one bit per column, per row.
    pub state: [u16; ROWS],
    /// The latest raw level, one bit per column, per row (bit set = closed).
    raw: [u16; ROWS],
    /// Per key: µs of the last time it was seen closed (`now_us`).
    closed_at: [[u64; COLS]; ROWS],
    /// The `kscan` block scans (hardware mode).
    pub hw: bool,
    /// Hardware mode as a test: back to GPIO at this `now_us`.
    pub hw_until: Option<u64>,
    request: Option<Request>,
    pub scans: u32,
    /// Scans that found no key closed with all columns driven and skipped the per-column pass (`rows_closed`).
    pub quick: u32,
    pub presses: u32,
    /// Hardware mode: keys whose level in the block's row words differed from the one the events gave.
    pub resync_fixes: u32,
    /// Hardware mode: keys with an accepted event since the block started (fw 1.13's bit 29). In hardware mode
    /// `closed_at` is the time of the key's last change (event or row words), which the lock-out counts from.
    toggled: [u16; ROWS],
    /// Hardware mode: the latest row words were raised after this time (µs, `now_us`): the `polled_at` of the pass
    /// before the one that read them, not that pass's own time.
    rows_at: Option<u64>,
    /// Hardware mode: `now` of the latest `kscan::poll` (0 before the first). It acknowledges the status it reads, so
    /// the row words the next poll reports were raised after this one read the status, after this time.
    polled_at: u64,
    /// Hardware mode: events dropped by the lock-out.
    pub lockout_drops: u32,
}

pub static MATRIX: Mutex<RefCell<Matrix>> = Mutex::new(RefCell::new(Matrix {
    idle_rows: 0,
    state: [0; ROWS],
    raw: [0; ROWS],
    closed_at: [[0; COLS]; ROWS],
    hw: false,
    hw_until: None,
    request: None,
    scans: 0,
    quick: 0,
    presses: 0,
    resync_fixes: 0,
    toggled: [0; ROWS],
    rows_at: None,
    polled_at: 0,
    lockout_drops: 0,
}));

fn row_mask(inputs: u64) -> u8 {
    ROW_PINS_SRAM.iter().enumerate().fold(0, |m, (i, &p)| m | (((inputs >> p as usize) & 1) as u8) << i)
}

/// Microseconds from `mtime` (64-bit; never wraps in practice).
pub fn now_us() -> u64 {
    rt::mtime() / rt::ticks_per_us()
}

/// Make every matrix line a pulled-up GPIO input, preset the columns' output level to low, and record the rows' idle
/// levels (see `describe`). Part of the start-up that runs before anything in XIP, so it does not format text.
pub fn init() {
    soc::clock_on(soc::CLK_PAD);
    for pin in ROW_PINS_SRAM.iter().chain(&COL_PINS_SRAM) {
        let pin = *pin as usize;
        soc::gpio_make_input(pin);
        soc::pinmux(pin, 3);
        soc::pad_config(pin, Pull::Mode3);
    }
    for &pin in &COL_PINS_SRAM {
        soc::gpio_set_level(pin as usize, false);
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
    for (c, &pin) in COL_PINS_SRAM.iter().enumerate() {
        let pin = pin as usize;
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
    for &pin in &COL_PINS_SRAM {
        soc::gpio_make_output(pin as usize);
    }
    rt::delay_us(SETTLE_US);
    let inputs = soc::gpio_inputs();
    for &pin in &COL_PINS_SRAM {
        soc::gpio_make_input(pin as usize);
    }
    !row_mask(inputs) & ROW_BITS
}

pub struct Event {
    pub row: u8,
    pub col: u8,
    pub down: bool,
}

/// Whether a key is closed right now (one GPIO scan, no debounce). Only in GPIO mode, as at start-up.
pub fn key_closed(row: usize, col: usize) -> bool {
    scan_raw()[col] >> row & 1 != 0
}

/// Esc held while the firmware starts: reboot into the ROM USB loader, like QMK's "bootmagic lite". A way to flash
/// without `JP1` that does not depend on the USB console. Call after `init`. After a pin wake from deep sleep
/// (`AON +0x04` bit 1; a power-on reads `0x1`) Esc must stay held for `ESC_WAKE_HOLD_MS`, so a wake press on Esc does
/// not count.
pub fn loader_if_esc_held() {
    if !key_closed(0, 0) {
        return;
    }
    // Always require a 1.5 s hold before entering the ROM loader: unplugged keypress wakes from deep sleep
    // can report AON +0x04 = 0x1 (power-on) rather than 0x2 (pin wake), so a brief Esc wake tap must never
    // drop into the loader while holding Esc on plug-in still enters it cleanly.
    for _ in 0..ESC_WAKE_HOLD_MS / 10 {
        rt::delay_us(10_000);
        if !key_closed(0, 0) {
            return;
        }
    }
    soc::system_reset(Some(3));
}

impl Event {
    pub fn index(&self) -> usize {
        self.row as usize * COLS + self.col as usize
    }
}

impl Matrix {
    /// A key seen closed or open at `now`: a press is reported at once; an open key keeps its `closed_at`.
    fn observe(&mut self, r: usize, c: usize, closed: bool, now: u64, on_event: &mut impl FnMut(Event)) {
        let bit = 1u16 << c;
        if !closed {
            self.raw[r] &= !bit;
            return;
        }
        self.raw[r] |= bit;
        self.closed_at[r][c] = now;
        if self.state[r] & bit == 0 {
            self.state[r] |= bit;
            self.presses = self.presses.wrapping_add(1);
            on_event(Event { row: r as u8, col: c as u8, down: true });
        }
    }

    /// Release the keys that are down, open, and were last seen closed `RELEASE_US` or longer ago; with `confirm`
    /// (hardware mode) only once row words raised since then show them open (`rows_since`). Returns the keys down and
    /// whether a release waits for row words.
    fn expire(&mut self, now: u64, confirm: bool, on_event: &mut impl FnMut(Event)) -> (u32, bool) {
        let mut down = 0;
        let mut waiting = false;
        for r in 0..ROWS {
            let mut open = self.state[r] & !self.raw[r];
            while open != 0 {
                let c = open.trailing_zeros() as usize;
                open &= open - 1;
                let due = self.closed_at[r][c] + RELEASE_US as u64;
                if now < due {
                    continue;
                }
                if confirm && !self.rows_since(due) {
                    waiting = true;
                    continue;
                }
                self.state[r] &= !(1 << c);
                on_event(Event { row: r as u8, col: c as u8, down: false });
            }
            down += self.state[r].count_ones();
        }
        (down, waiting)
    }

    /// The latest row words were raised after `t`: the pass before the one that read them ran at or after `t`.
    fn rows_since(&self, t: u64) -> bool {
        self.rows_at.is_some_and(|at| at >= t)
    }

    /// When (µs, `now_us`) the next release falls due, if a key is waiting for one. In hardware mode a release that
    /// is due and waits for row words is left out: they come with interrupt 45.
    fn next_release(&self, now: u64) -> Option<u64> {
        let mut next: Option<u64> = None;
        for r in 0..ROWS {
            let mut open = self.state[r] & !self.raw[r];
            while open != 0 {
                let c = open.trailing_zeros() as usize;
                open &= open - 1;
                let due = self.closed_at[r][c] + RELEASE_US as u64;
                if self.hw && now >= due && !self.rows_since(due) {
                    continue;
                }
                if next.is_none_or(|n| due < n) {
                    next = Some(due);
                }
            }
        }
        next
    }

    /// One `kscan` report at `now`.
    fn hw_report(&mut self, report: Report, now: u64, on_event: &mut impl FnMut(Event)) {
        match report {
            Report::Toggle { row, col } => {
                let (r, c) = (row as usize, col as usize);
                let bit = 1u16 << c;
                if self.toggled[r] & bit != 0 && now.saturating_sub(self.closed_at[r][c]) < LOCKOUT_US as u64 {
                    self.lockout_drops = self.lockout_drops.wrapping_add(1);
                    return;
                }
                self.toggled[r] |= bit;
                let closed = self.raw[r] & bit == 0;
                // Opening: the key was closed until now.
                self.closed_at[r][c] = now;
                self.observe(r, c, closed, now, on_event);
            }
            Report::Rows(rows) => {
                for (r, &level) in rows.iter().enumerate() {
                    let mut differs = level ^ self.raw[r];
                    while differs != 0 {
                        let c = differs.trailing_zeros() as usize;
                        differs &= differs - 1;
                        self.resync_fixes = self.resync_fixes.wrapping_add(1);
                        self.closed_at[r][c] = now;
                        self.observe(r, c, level >> c & 1 != 0, now, on_event);
                    }
                }
                // Raised after the previous pass read the status, but maybe before this pass's `now`.
                self.rows_at = Some(self.polled_at);
            }
        }
    }
}

fn switch(request: Request) {
    match request {
        Request::Hw(pads, seconds) => {
            kscan::start(pads);
            let until = seconds.map(|s| now_us() + s as u64 * 1_000_000);
            critical_section::with(|cs| {
                let mut m = MATRIX.borrow_ref_mut(cs);
                m.hw = true;
                m.hw_until = until;
            });
            let msg: &[u8] = if until.is_some() {
                b"scan: hw, the kscan block scans (a test: back to gpio by itself)\r\n"
            } else {
                b"scan: hw, the kscan block scans\r\n"
            };
            crate::console::log(msg);
        }
        Request::Gpio => {
            if kscan::is_on() {
                kscan::stop();
            }
            init();
            critical_section::with(|cs| {
                let mut m = MATRIX.borrow_ref_mut(cs);
                m.hw = false;
                m.hw_until = None;
            });
            crate::console::log(b"scan: gpio\r\n");
        }
    }
}

/// A mode change is waiting for all keys to be up.
pub fn mode_pending() -> bool {
    critical_section::with(|cs| MATRIX.borrow_ref(cs).request.is_some())
}

/// Current debounced matrix state (one bit per column, per row).
pub fn state() -> [u16; ROWS] {
    critical_section::with(|cs| MATRIX.borrow_ref(cs).state)
}

/// Hardware mode: when (µs, `now_us`) `scan` must run next for a release that falls due, if any.
pub fn next_release() -> Option<u64> {
    let now = now_us();
    critical_section::with(|cs| MATRIX.borrow_ref(cs).next_release(now))
}

/// The scan runs in hardware mode (`kscan`).
pub fn hw() -> bool {
    critical_section::with(|cs| MATRIX.borrow_ref(cs).hw)
}

/// Ask for a scan mode: `None` = GPIO, `Some(pads)` = the `kscan` block with these pad pulls, for `seconds` (then GPIO
/// again by itself) or until asked otherwise. `scan` switches once no key is down.
pub fn request_mode(mode: Option<Pads>, seconds: Option<u32>) {
    critical_section::with(|cs| {
        MATRIX.borrow_ref_mut(cs).request = Some(match mode {
            None => Request::Gpio,
            Some(p) => Request::Hw(p, seconds),
        })
    });
}

/// One scan with debouncing (GPIO mode), or the `kscan` block's reports (hardware mode). Calls `on_event` for every
/// debounced change and returns the number of keys down. A requested mode change happens here: to the block once no
/// key is down; back to GPIO at once, with every key down released first (a key stuck in hardware mode must not hold
/// up the way back; the GPIO scan presses what is really held again).
///
/// GPIO mode: while no key is down (debounced), `rows_closed` comes first: if it finds no key closed, the per-column
/// pass would find none either and the debounce would change nothing (a release only falls due for a key that is
/// down), so both are skipped. While a key is down, the scan is the per-column pass alone, so its timing is unchanged
/// then.
pub fn scan(mut on_event: impl FnMut(Event)) -> u32 {
    let (request, none_down, hw) = critical_section::with(|cs| {
        let m = MATRIX.borrow_ref(cs);
        (m.request, m.state == [0; ROWS], m.hw)
    });
    let hw = match request {
        Some(Request::Gpio) if !hw => {
            critical_section::with(|cs| MATRIX.borrow_ref_mut(cs).request = None);
            false
        }
        // To the block only once no key is closed: from GPIO mode one quick scan checks it, since the debounced state
        // is still empty before the first scan (a key held at start-up).
        Some(r) if (none_down && (hw || rows_closed() == 0)) || matches!(r, Request::Gpio) => {
            critical_section::with(|cs| {
                let mut m = MATRIX.borrow_ref_mut(cs);
                m.request = None;
                for row in 0..ROWS {
                    let mut down = m.state[row];
                    while down != 0 {
                        let col = down.trailing_zeros();
                        down &= down - 1;
                        on_event(Event { row: row as u8, col: col as u8, down: false });
                    }
                }
                m.state = [0; ROWS];
                m.raw = [0; ROWS];
                m.toggled = [0; ROWS];
                m.rows_at = None;
                m.polled_at = 0;
            });
            switch(r);
            matches!(r, Request::Hw(..))
        }
        _ => hw,
    };
    if hw {
        let now = now_us();
        return critical_section::with(|cs| {
            let mut m = MATRIX.borrow_ref_mut(cs);
            kscan::poll(|report| m.hw_report(report, now, &mut on_event));
            m.polled_at = now;
            if m.hw_until.is_some_and(|t| now >= t) && m.request.is_none() {
                m.hw_until = None;
                m.request = Some(Request::Gpio);
            }
            let (down, waiting) = m.expire(now, true, &mut on_event);
            if waiting {
                kscan::request_rows();
            }
            down
        });
    }
    if none_down && rows_closed() == 0 {
        critical_section::with(|cs| {
            let mut m = MATRIX.borrow_ref_mut(cs);
            m.scans = m.scans.wrapping_add(1);
            m.quick = m.quick.wrapping_add(1);
            m.raw = [0; ROWS];
        });
        return 0;
    }
    let raw = scan_raw();
    let now = now_us();
    critical_section::with(|cs| {
        let mut m = MATRIX.borrow_ref_mut(cs);
        m.scans = m.scans.wrapping_add(1);
        for r in 0..ROWS {
            for (c, &hits) in raw.iter().enumerate() {
                m.observe(r, c, hits >> r & 1 != 0, now, &mut on_event);
            }
        }
        m.expire(now, false, &mut on_event).0
    })
}

/// Prepare the key matrix for `AON +0x00 = 2` deep power-down, matching fw 1.13 (`0x1303212A` + `0x13031E7A`):
/// disable `kscan`, drive all 16 columns low with pull-down (armed active-high, polarity 0), and configure all 7 rows
/// (pins 29–38) as pulled-up active-low wake inputs (`pad_bit15 = 1`, polarity 1).
/// Returns `(wake_lo, wake_hi, pol_hi)` for `soc::deep_sleep`.
pub fn prepare_deep_sleep() -> (u32, u32, u32) {
    if kscan::is_on() {
        kscan::disable();
    }
    soc::clock_off(soc::CLK_KSCAN);
    soc::clock_on(soc::CLK_GPIO);
    let (mut wake_lo, mut wake_hi, mut pol_hi) = (0u32, 0u32, 0u32);
    for &col in &COL_PINS_SRAM {
        let c = col as usize;
        soc::pad_config(c, Pull::Mode4);
        soc::gpio_output_low(c);
        if c < 22 {
            wake_lo |= 1 << c;
        } else if c >= 24 {
            wake_hi |= 1 << (c - 24);
        }
    }
    for &row in &ROW_PINS_SRAM {
        let r = row as usize;
        soc::pinmux(r, 3);
        soc::pad_config(r, Pull::Mode3);
        soc::gpio_make_input(r);
        soc::pad_bit15(r, true);
        let bit = 1 << (r - 24);
        wake_hi |= bit;
        pol_hi |= bit;
    }
    rt::delay_us(50);
    (wake_lo, wake_hi, pol_hi)
}
