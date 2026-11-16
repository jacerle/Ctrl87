//! The key-scan block `kscan` at `0xB0800000` (docs/hardware.md, "The kscan controller"): the vendor's hardware matrix
//! scan, which writes one byte per key change into DMA buffers in SRAM and raises interrupt 45. `matrix.rs` uses it in
//! its `hw` mode; this module only sets the block up the way fw 1.13 does and hands over what it reports.
//!
//! - Set-up as fw 1.13's `0x13032176` on this keyboard (speed 6: a scan every 20 µs; 4 DMA buffers of 32 bytes; the
//!   register values and their order as `tools/emu-vendor.py` traced them), with two additions of ours: the 23 pad
//!   registers are saved first and restored by `stop`, and their pull bits are set like the vendor's pad set-up leaves
//!   them (`Pads::Vendor`) or as the console asks.
//! - No interrupt handler: `poll` reads the DMA status (`+0x1010`) and the block status (`+0x1C`) from the polling loop.
//!   Interrupt 45 only ends the idle sleep's `wfi` (`rt::sleep_until`).
//! - Events: byte = row << 5 | kscan column; fw 1.13 toggles the key on each one (so do we, `Report::Toggle`) and maps
//!   kscan columns 8–15 to key-index columns 15, 14, 13, 12, 8, 9, 10, 11 (docs/layout.md). After a batch of events it
//!   enables `+0x18` bit 16; the block then raises `+0x1C` bit 16, and the row words `+0x3C` + 4 · row (bit = kscan
//!   column) give every key's level (`Report::Rows`), which corrects a lost or filtered event. All of this is read from
//!   fw 1.13's driver; none of it has run on silicon yet.
//! - Latency probe (console `scan latency TICKS`, a test): restarts the block with `+0x38` = TICKS and measures, from
//!   the polling loop, when each event byte lands in its buffer (the buffers are filled with `0xFF` first, which is no
//!   valid event) against when a status report covers it, and when a key's level changes in the row words (asked for
//!   on every pass) against when its byte lands. Whichever delay follows `+0x38` tells what it is: the wait of a
//!   partly filled buffer, or a filter before the event. The row words then only feed the probe, not the key states;
//!   and the idle sleep does not start while it runs (`pending`), so that it sees every pass.

use core::cell::{RefCell, UnsafeCell};
use core::fmt::{self, Write};

use critical_section::Mutex;

use crate::clock;
use crate::console::Line;
use crate::matrix::{COL_PINS, COLS, ROW_PINS, ROWS};
use crate::soc::{self, Pull, modify, read, write};

const BASE: usize = 0xB080_0000;
/// The block's interrupt in the CLIC (fw 1.13 registers `0x3000B4E4` for it).
pub const IRQ: usize = 45;
const BUFFERS: usize = 4;
const BUF_LEN: usize = 32;
const SLOTS: usize = BUFFERS * BUF_LEN;
/// `+0x38` as fw 1.13 sets it: its filter time, 10 ms, in ticks of the 8 MHz block clock (`0x1303254A`; the same
/// 10 ms is its software lock-out per key, in µs, `0x2000E66C`).
pub const FILTER_TICKS: u32 = 80_000;
/// A level change older than this (µs) is not matched with a landing event byte.
const LEVEL_MAX_US: u32 = 1_000_000;

/// Pinmux codes, fw 1.13's tables `0x130453C0` (rows: extended functions) and `0x130522F4` (columns 0–7 extended,
/// 8–15 function 2).
const ROW_FUNC: [u32; ROWS] = [0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F, 0x40];
const COL_FUNC: [u32; COLS] = [0x26, 0x27, 0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x2D, 2, 2, 2, 2, 2, 2, 2, 2];
/// kscan column -> key-index column (fw 1.13's table at `0x2000C204`).
const KEY_COL: [u8; COLS] = [0, 1, 2, 3, 4, 5, 6, 7, 15, 14, 13, 12, 8, 9, 10, 11];

/// The pull bits (9:8) of the 23 matrix pads while the block scans.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pads {
    /// As fw 1.13 has them: its pad set-up (`0x13010A50`) writes 0 to every pad, and it later sets pull mode 4 on
    /// pad 16 (column 0; `0x13028B28(16, 4)`); `kscan` itself does not touch the pulls.
    Vendor,
    /// Every line as our GPIO scan has it (pull mode 3, the pull-up).
    Up,
    /// No pull on any line.
    None,
}

/// What `poll` found.
pub enum Report {
    /// One event: the key changed (toggle). Key-index row and column.
    Toggle { row: u8, col: u8 },
    /// The level of every key (bit = key-index column), from the row words.
    Rows([u16; ROWS]),
}

#[derive(Clone, Copy, Default)]
pub struct Stats {
    pub events: u32,
    /// Event bytes outside the 7 × 16 matrix (ignored).
    pub bad: u32,
    /// DMA status reports: full buffers (bits 0–3) and partly filled ones (bit 4, with the position).
    pub full: u32,
    pub partial: u32,
    /// Row-word reports (`+0x1C` bit 16) and other `+0x1C` bits seen.
    pub rows: u32,
    pub other: u32,
    pub other_bits: u32,
    /// The latest row words as read (kscan column order).
    pub last_rows: [u32; ROWS],
}

/// Count, minimum, maximum and sum of a delay in µs.
#[derive(Clone, Copy, Default)]
pub struct Delay {
    pub n: u32,
    pub min: u32,
    pub max: u32,
    pub sum: u64,
}

impl Delay {
    fn add(&mut self, us: u32) {
        self.min = if self.n == 0 { us } else { self.min.min(us) };
        self.max = self.max.max(us);
        self.sum += us as u64;
        self.n += 1;
    }

    pub fn mean(&self) -> u32 {
        (self.sum / self.n.max(1) as u64) as u32
    }
}

impl fmt::Display for Delay {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.n == 0 {
            return write!(f, "none");
        }
        write!(f, "{} times, min {} / mean {} / max {} us", self.n, self.min, self.mean(), self.max)
    }
}

/// What the latency probe measured since the block's start.
#[derive(Clone, Copy, Default)]
pub struct Probe {
    pub on: bool,
    /// `+0x38` in this run.
    pub filter: u32,
    /// From an event byte landing in its buffer to the status report that covers it.
    pub reported: Delay,
    /// Event bytes a report covered before the probe saw them land (in the same pass).
    pub unseen: u32,
    /// From a key's level change in the row words to its event byte landing.
    pub level: Delay,
    /// Event bytes that landed with no level change of their key seen in the last `LEVEL_MAX_US`.
    pub no_level: u32,
    /// `+0x1014` changed while no partial report (status bit 4) was pending: the position is live.
    pub pos_live: u32,
}

/// The probe's working state.
struct Watch {
    /// The next slot (buffer, byte) the block will write.
    buf: u8,
    pos: u8,
    /// Per slot: `now_us` when its byte was seen landing; bit set in `landed` while not yet reported.
    landed_at: [u32; SLOTS],
    landed: u128,
    /// Per row and kscan column: `now_us` of the last level change in the row words; bit set until its byte lands.
    level_at: [[u32; COLS]; ROWS],
    level_set: [u16; ROWS],
    prev_rows: [u32; ROWS],
    last_pos: u32,
}

struct State {
    on: bool,
    pads: Pads,
    saved: [u32; ROWS + COLS],
    /// Per buffer: the next byte to read (the vendor keeps the same right after each buffer, buffer + `0x20`).
    next: [u8; BUFFERS],
    stats: Stats,
    /// The probe's `+0x38` for the next `start` (`None`: no probe, fw 1.13's value).
    probe_next: Option<u32>,
    probe: Probe,
    watch: Watch,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    on: false,
    pads: Pads::Vendor,
    saved: [0; ROWS + COLS],
    next: [0; BUFFERS],
    stats: Stats {
        events: 0,
        bad: 0,
        full: 0,
        partial: 0,
        rows: 0,
        other: 0,
        other_bits: 0,
        last_rows: [0; ROWS],
    },
    probe_next: None,
    probe: Probe { on: false, filter: FILTER_TICKS, reported: DELAY0, unseen: 0, level: DELAY0, no_level: 0, pos_live: 0 },
    watch: Watch {
        buf: 0,
        pos: 0,
        landed_at: [0; SLOTS],
        landed: 0,
        level_at: [[0; COLS]; ROWS],
        level_set: [0; ROWS],
        prev_rows: [0; ROWS],
        last_pos: 0,
    },
}));

const DELAY0: Delay = Delay { n: 0, min: 0, max: 0, sum: 0 };

/// The DMA buffers: whole cache lines, written by the block. The CPU reads them after invalidating their lines, and
/// writes them only for the latency probe (`0xFF` before the block writes a buffer again, cleaned at once).
#[repr(C, align(32))]
struct Buffers(UnsafeCell<[[u8; BUF_LEN]; BUFFERS]>);

// SAFETY: only the polling loop touches the buffers (volatile, inside the state's critical section); the block writes
// them.
unsafe impl Sync for Buffers {}

static BUFS: Buffers = Buffers(UnsafeCell::new([[0; BUF_LEN]; BUFFERS]));

fn buf_addr(i: usize) -> usize {
    BUFS.0.get() as usize + i * BUF_LEN
}

/// Latency probe: fill buffer `i` with `0xFF` (no valid event) and write it back, before the block writes it again.
fn mark_empty(i: usize) {
    for k in 0..BUF_LEN {
        // SAFETY: inside the buffer; the block is not writing this buffer (it was just reported full, or the block
        // is stopped).
        unsafe { ((buf_addr(i) + k) as *mut u8).write_volatile(0xFF) };
    }
    soc::dcache_clean_invalidate(buf_addr(i), BUF_LEN);
}

fn matrix_pins() -> impl Iterator<Item = usize> {
    ROW_PINS.into_iter().chain(COL_PINS)
}

pub fn is_on() -> bool {
    critical_section::with(|cs| STATE.borrow_ref(cs).on)
}

pub fn pads() -> Pads {
    critical_section::with(|cs| STATE.borrow_ref(cs).pads)
}

pub fn stats() -> Stats {
    critical_section::with(|cs| STATE.borrow_ref(cs).stats)
}

/// The latency probe's results.
pub fn probe() -> Probe {
    critical_section::with(|cs| STATE.borrow_ref(cs).probe)
}

/// The latency probe's results, one line (console `scan latency`, and the log when it stops).
pub fn describe_probe(l: &mut Line) {
    let p = probe();
    let _ = write!(
        l,
        "kscan latency probe{} (+0x38 = {} ticks, {} us at 8 MHz): byte landed -> reported {}; level change -> byte \
         landed {}; reported before seen {}, landed with no level change seen {}, +0x1014 moved between reports {}",
        if p.on { "" } else { " (off)" },
        p.filter,
        p.filter / 8,
        p.reported,
        p.level,
        p.unseen,
        p.no_level,
        p.pos_live
    );
}

/// Run the latency probe with `+0x38` = `filter` (`Some`), or stop it (`None`: fw 1.13's value), from the next
/// `start` on (the caller asks for the block again).
pub fn set_probe(filter: Option<u32>) {
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).probe_next = filter);
}

/// Something is waiting in the status registers (`poll` would report it), or the latency probe runs (it must see
/// every pass): the idle sleep must not start.
pub fn pending() -> bool {
    read(BASE + 0x1010) != 0 || read(BASE + 0x1C) != 0 || critical_section::with(|cs| STATE.borrow_ref(cs).probe.on)
}

/// Hand the matrix lines to the block and start it, as fw 1.13 does. The caller has stopped its GPIO scan.
pub fn start(pads: Pads) {
    let probe = critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if !s.on {
            for (slot, pin) in s.saved.iter_mut().zip(matrix_pins()) {
                *slot = soc::pad_word(pin);
            }
        }
        s.on = true;
        s.pads = pads;
        s.next = [0; BUFFERS];
        s.probe = Probe { on: s.probe_next.is_some(), filter: s.probe_next.unwrap_or(FILTER_TICKS), ..Probe::default() };
        let w = &mut s.watch;
        (w.buf, w.pos, w.landed, w.level_set, w.prev_rows, w.last_pos) = (0, 0, 0, [0; ROWS], [0; ROWS], 0);
        s.probe
    });
    for pin in matrix_pins() {
        soc::pad_config(pin, match pads {
            Pads::Vendor if pin == COL_PINS[0] => Pull::Mode4,
            Pads::Vendor | Pads::None => Pull::None,
            Pads::Up => Pull::Mode3,
        });
    }
    // `0x13031EE2`: pad bit 15 cleared and the block's pin function, rows first.
    for (pin, func) in ROW_PINS.into_iter().zip(ROW_FUNC).chain(COL_PINS.into_iter().zip(COL_FUNC)) {
        soc::pad_bit15(pin, false);
        soc::pinmux(pin, func);
    }
    clock::kscan_clock_on();
    if probe.on {
        for i in 0..BUFFERS {
            mark_empty(i);
        }
    }
    // Nothing the CPU wrote may be written back over what the block writes.
    soc::dcache_clean_invalidate(buf_addr(0), BUFFERS * BUF_LEN);
    disable();
    configure(probe.filter);
    modify(BASE + 0x18, |v| v & !(1 << 16));
    enable();
    if probe.on {
        // Row words on every scan from now on (`poll` keeps asking).
        modify(BASE + 0x18, |v| v | 1 << 16);
    }
}

/// Stop the block, gate its clock off and restore the 23 pad registers as `start` found them. The caller sets the
/// lines up for its GPIO scan again (`matrix::init`).
pub fn stop() {
    disable();
    soc::clock_off(soc::CLK_KSCAN);
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if s.on {
            for (&value, pin) in s.saved.iter().zip(matrix_pins()) {
                soc::set_pad_word(pin, value);
            }
        }
        s.on = false;
    });
}

/// `0x130324DA`
fn disable() {
    write(BASE + 0x1004, 0);
    modify(BASE + 0x28, |v| v & !1);
}

/// `0x130324B6`
fn enable() {
    write(BASE + 0x1004, 1);
    modify(BASE + 0x28, |v| v | 1);
}

/// `0x1303254A` with fw 1.13's driver state (docs/hardware.md has the meaning of each field, mostly inferred), and
/// `+0x38` = `filter` (fw 1.13: `FILTER_TICKS`).
fn configure(filter: u32) {
    // Ticks of the 8 MHz block clock: idle part of a 20 µs period (31) << 16 | per line (16 = 2 µs).
    write(BASE + 0x04, 0x001F_0010);
    write(BASE + 0x08, 0x0080_0808);
    write(BASE + 0x0C, 0x0008_0008);
    write(BASE + 0x10, 0x0000_2808);
    write(BASE + 0x14, 0x14);
    // fw 1.13's filter time, 10 ms in 8 MHz ticks (what the block does with it is open: the latency probe).
    write(BASE + 0x38, filter);
    // Interrupt enables of the DMA mode (bit 16 is cleared again by `start`), mode 0 (matrix) with DMA.
    write(BASE + 0x18, 0x0001_1000);
    write(BASE + 0x28, 0);
    // Line masks: bits 6:0 the rows, 23:8 the columns.
    write(BASE + 0x24, 0x00FF_FF7F);
    write(BASE + 0x1004, 0);
    write(BASE + 0x1010, 0x3F);
    write(BASE + 0x1038, BUFFERS as u32 - 1);
    for i in 0..BUFFERS {
        // The block takes SRAM offsets (fw 1.13 writes 0x000136C0 for its buffer at 0x200136C0).
        write(BASE + 0x1018 + 8 * i, buf_addr(i) as u32 & 0x0FFF_FFFF);
        write(BASE + 0x101C + 8 * i, BUF_LEN as u32);
    }
    write(BASE + 0x103C, clock::bus_mhz());
    write(BASE + 0x100C, (1 << BUFFERS) - 1 | 0x30);
    write(BASE + 0x1008, 3);
    write(BASE + 0x1004, 1);
}

/// Read what the block has reported since the last call and hand it to `f`, in fw 1.13's order (`0x3000B798`): the
/// DMA status first (full buffers 0–3 from their read position to the end, then a partly filled one up to the
/// position in `+0x1014`), then the block status. Buffers that filled up in one call are read in index order, not in
/// the order they filled (only matters with more than 32 events between two calls).
pub fn poll(mut f: impl FnMut(Report)) {
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if !s.on {
            return;
        }
        let now = crate::matrix::now_us();
        if s.probe.on {
            // Row words first, so that a level change and its byte seen in the same pass count as 0.
            if read(BASE + 0x1C) & 1 << 16 != 0 {
                let words = row_words(&mut s);
                level_changes(&mut s, words, now);
                write(BASE + 0x20, 1 << 16);
            }
            watch(&mut s, now);
        }
        let dma = read(BASE + 0x1010);
        if s.probe.on {
            let pos = read(BASE + 0x1014);
            if pos != s.watch.last_pos && dma & 0x10 == 0 {
                s.probe.pos_live = s.probe.pos_live.wrapping_add(1);
            }
            s.watch.last_pos = pos;
        }
        if dma != 0 {
            write(BASE + 0x1010, dma);
            let mut events = 0;
            for i in 0..BUFFERS {
                if dma & 1 << i != 0 {
                    events += drain(&mut s, i, BUF_LEN, now, &mut f);
                    s.stats.full = s.stats.full.wrapping_add(1);
                    if s.probe.on {
                        refill(&mut s, i);
                    }
                }
            }
            if dma & 0x10 != 0 {
                let pos = read(BASE + 0x1014);
                let (i, end) = ((pos & 3) as usize, ((pos >> 16) as usize).min(BUF_LEN));
                events += drain(&mut s, i, end, now, &mut f);
                s.stats.partial = s.stats.partial.wrapping_add(1);
            }
            if events != 0 {
                // `0x3000B65E`: ask for the row words after the events.
                modify(BASE + 0x18, |v| v | 1 << 16);
            }
        }
        let status = read(BASE + 0x1C);
        if status != 0 {
            if status & 1 << 16 != 0 {
                // `0x13032020`
                let words = row_words(&mut s);
                if s.probe.on {
                    // The probe keeps `+0x18` bit 16 on and uses the words only for its level changes.
                    level_changes(&mut s, words, now);
                } else {
                    modify(BASE + 0x18, |v| v & !(1 << 16));
                    let mut rows = [0u16; ROWS];
                    for (r, w) in words.iter().enumerate() {
                        for (k, &c) in KEY_COL.iter().enumerate() {
                            rows[r] |= ((w >> k & 1) as u16) << c;
                        }
                    }
                    f(Report::Rows(rows));
                }
            }
            if status & !(1 << 16) != 0 {
                s.stats.other = s.stats.other.wrapping_add(1);
                s.stats.other_bits |= status & !(1 << 16);
            }
            write(BASE + 0x20, status);
        }
    });
}

/// The row words (`+0x3C` + 4 · row, bit = kscan column), counted and kept for `scan`.
fn row_words(s: &mut State) -> [u32; ROWS] {
    let mut words = [0u32; ROWS];
    for (r, w) in words.iter_mut().enumerate() {
        *w = read(BASE + 0x3C + 4 * r);
    }
    s.stats.last_rows = words;
    s.stats.rows = s.stats.rows.wrapping_add(1);
    words
}

/// Report the bytes of buffer `i` from its read position up to `end`; the next read starts at `end` (at 0 once the
/// buffer is full). Returns the number of events. `now`: for the latency probe.
fn drain(s: &mut State, i: usize, end: usize, now: u32, f: &mut impl FnMut(Report)) -> u32 {
    let start = s.next[i] as usize;
    s.next[i] = if end >= BUF_LEN { 0 } else { end as u8 };
    if end <= start {
        return 0;
    }
    // SAFETY: the buffers' lines hold nothing the CPU wrote back late (`start` and `mark_empty` cleaned them).
    unsafe { soc::dcache_invalidate(buf_addr(i), BUF_LEN) };
    if s.probe.on {
        for slot in i * BUF_LEN + start..i * BUF_LEN + end {
            if s.watch.landed & 1 << slot != 0 {
                s.watch.landed &= !(1 << slot);
                s.probe.reported.add(now.wrapping_sub(s.watch.landed_at[slot]));
            } else {
                s.probe.unseen = s.probe.unseen.wrapping_add(1);
            }
        }
    }
    let mut n = 0;
    for k in start..end {
        // SAFETY: inside the buffer; volatile, as the block writes it.
        let b = unsafe { ((buf_addr(i) + k) as *const u8).read_volatile() };
        let (row, kcol) = (b >> 5, b & 0x1F);
        if (row as usize) < ROWS && (kcol as usize) < COLS {
            f(Report::Toggle { row, col: KEY_COL[kcol as usize] });
            n += 1;
        } else {
            s.stats.bad = s.stats.bad.wrapping_add(1);
        }
    }
    s.stats.events = s.stats.events.wrapping_add(n);
    n
}

/// Latency probe: note every event byte that has landed since the last pass (the slots after the last one seen that
/// no longer hold `0xFF`), and the delay from its key's last level change in the row words.
fn watch(s: &mut State, now: u32) {
    for _ in 0..SLOTS {
        let (i, k) = (s.watch.buf as usize, s.watch.pos as usize);
        // SAFETY: as in `drain`; one line, read again from SRAM.
        unsafe { soc::dcache_invalidate(buf_addr(i), BUF_LEN) };
        // SAFETY: inside the buffer; volatile, as the block writes it.
        let b = unsafe { ((buf_addr(i) + k) as *const u8).read_volatile() };
        if b == 0xFF {
            return;
        }
        let slot = i * BUF_LEN + k;
        s.watch.landed_at[slot] = now;
        s.watch.landed |= 1 << slot;
        let (row, kcol) = ((b >> 5) as usize, (b & 0x1F) as usize);
        let fresh = row < ROWS
            && kcol < COLS
            && s.watch.level_set[row] & 1 << kcol != 0
            && now.wrapping_sub(s.watch.level_at[row][kcol]) < LEVEL_MAX_US;
        if fresh {
            s.probe.level.add(now.wrapping_sub(s.watch.level_at[row][kcol]));
        } else {
            s.probe.no_level = s.probe.no_level.wrapping_add(1);
        }
        if row < ROWS && kcol < COLS {
            s.watch.level_set[row] &= !(1 << kcol);
        }
        (s.watch.buf, s.watch.pos) = if k + 1 == BUF_LEN { (((i + 1) % BUFFERS) as u8, 0) } else { (i as u8, k as u8 + 1) };
    }
}

/// Latency probe: buffer `i` was reported full and read; mark it empty for the block's next round, and move the watch
/// on if it had not seen the buffer's last bytes land.
fn refill(s: &mut State, i: usize) {
    mark_empty(i);
    s.watch.landed &= !((u32::MAX as u128) << (i * BUF_LEN));
    if s.watch.buf as usize == i {
        (s.watch.buf, s.watch.pos) = (((i + 1) % BUFFERS) as u8, 0);
    }
}

/// Latency probe: note the time of every key level change in the row words.
fn level_changes(s: &mut State, words: [u32; ROWS], now: u32) {
    for (r, &w) in words.iter().enumerate() {
        let mut changed = (w ^ s.watch.prev_rows[r]) & ((1 << COLS) - 1);
        while changed != 0 {
            let k = changed.trailing_zeros() as usize;
            changed &= changed - 1;
            s.watch.level_at[r][k] = now;
            s.watch.level_set[r] |= 1 << k;
        }
    }
    s.watch.prev_rows = words;
}
