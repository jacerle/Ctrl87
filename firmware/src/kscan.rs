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
//!   column) give every key's level (`Report::Rows`), which corrects a lost or filtered event. Read from fw 1.13's
//!   driver and confirmed on the keyboard (2026-11-16): the events and row words come as described; an event byte is
//!   reported within one pass of the polling loop of landing in its buffer, and while `+0x18` bit 16 is on the row
//!   words come once per `+0x38` period (10 ms).
//! - Unlike fw 1.13 (0.38): row words read in the same pass as new events end the request only if no events came,
//!   so the levels after the last event are always read; `matrix` also asks for row words before it reports a release
//!   (`request_rows`).
//! - Unlike fw 1.13: row words read in the same pass as new events are not reported (`Report::Rows`). The block may
//!   have raised them before those events, and applied after the events they would undo them. Each pass acknowledges
//!   the status it read (`+0x20`), so reported row words were raised after the previous pass read it, after every
//!   event reported so far; `matrix` dates them by that pass. This assumes the words are no older than the status bit
//!   that announces them (latched when it is raised, or live); which of the two is not known (docs/hardware.md).

use core::cell::{RefCell, UnsafeCell};

use critical_section::Mutex;

use crate::clock;
use crate::matrix::{COL_PINS, COLS, ROW_PINS, ROWS};
use crate::soc::{self, Pull, modify, read, write};

const BASE: usize = 0xB080_0000;
/// The block's interrupt in the CLIC (fw 1.13 registers `0x3000B4E4` for it).
pub const IRQ: usize = 45;
const BUFFERS: usize = 4;
const BUF_LEN: usize = 32;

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
    /// The level of every key (bit = key-index column), from the row words: only from a pass without events, so
    /// raised after the previous `poll` read the status and after every event reported until then.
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

struct State {
    on: bool,
    pads: Pads,
    saved: [u32; ROWS + COLS],
    /// Per buffer: the next byte to read (the vendor keeps the same right after each buffer, buffer + `0x20`).
    next: [u8; BUFFERS],
    /// Oldest unread DMA buffer index (ring order `0..BUFFERS`).
    cur: u8,
    stats: Stats,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    on: false,
    pads: Pads::Vendor,
    saved: [0; ROWS + COLS],
    next: [0; BUFFERS],
    cur: 0,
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
}));

/// The DMA buffers: whole cache lines, written only by the block. The CPU reads them after invalidating their lines.
#[repr(C, align(32))]
struct Buffers(UnsafeCell<[[u8; BUF_LEN]; BUFFERS]>);

// SAFETY: the CPU only reads the buffers (volatile, from the polling loop); the block writes them.
unsafe impl Sync for Buffers {}

static BUFS: Buffers = Buffers(UnsafeCell::new([[0; BUF_LEN]; BUFFERS]));

fn buf_addr(i: usize) -> usize {
    BUFS.0.get() as usize + i * BUF_LEN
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

/// Something is waiting in the status registers (`poll` would report it): the idle sleep must not start.
pub fn pending() -> bool {
    read(BASE + 0x1010) != 0 || read(BASE + 0x1C) != 0
}

/// Ask the block for the row words (`+0x18` bit 16); `poll` reports them and ends the request.
pub fn request_rows() {
    critical_section::with(|cs| {
        if STATE.borrow_ref(cs).on {
            modify(BASE + 0x18, |v| v | 1 << 16);
        }
    });
}

/// Hand the matrix lines to the block and start it, as fw 1.13 does. The caller has stopped its GPIO scan.
pub fn start(pads: Pads) {
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if !s.on {
            for (slot, pin) in s.saved.iter_mut().zip(matrix_pins()) {
                *slot = soc::pad_word(pin);
            }
        }
        s.on = true;
        s.pads = pads;
        s.next = [0; BUFFERS];
        s.cur = 0;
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
    // Nothing the CPU wrote may be written back over what the block writes.
    soc::dcache_clean_invalidate(buf_addr(0), BUFFERS * BUF_LEN);
    disable();
    configure();
    modify(BASE + 0x18, |v| v & !(1 << 16));
    enable();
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

/// `0x130324DA`: stop `kscan` DMA and scanning before gating `CLK_KSCAN`.
pub fn disable() {
    write(BASE + 0x1004, 0);
    modify(BASE + 0x28, |v| v & !1);
}

/// `0x130324B6`
fn enable() {
    write(BASE + 0x1004, 1);
    modify(BASE + 0x28, |v| v | 1);
}

/// `0x1303254A` with fw 1.13's driver state (docs/hardware.md has the meaning of each field, mostly inferred).
fn configure() {
    // Ticks of the 8 MHz block clock: idle part of a 20 µs period (31) << 16 | per line (16 = 2 µs).
    write(BASE + 0x04, 0x001F_0010);
    write(BASE + 0x08, 0x0080_0808);
    write(BASE + 0x0C, 0x0008_0008);
    write(BASE + 0x10, 0x0000_2808);
    write(BASE + 0x14, 0x14);
    // fw 1.13's "filter time", 10 ms in 8 MHz ticks: the period of the row-word report (measured 2026-11-16).
    write(BASE + 0x38, 80_000);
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
/// DMA status first (full buffers in ring FIFO order starting from `cur`, then a partly filled one up to the position
/// in `+0x1014`), then the block status. Row words that come in the same pass as events are dropped (see the module
/// notes); the request stays on for the next ones.
pub fn poll(mut f: impl FnMut(Report)) {
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if !s.on {
            return;
        }
        let dma = read(BASE + 0x1010);
        let mut events = 0;
        if dma != 0 {
            write(BASE + 0x1010, dma);
            let start = s.cur as usize;
            for step in 0..BUFFERS {
                let i = (start + step) % BUFFERS;
                if dma & 1 << i != 0 {
                    events += drain(&mut s, i, BUF_LEN, &mut f);
                    s.stats.full = s.stats.full.wrapping_add(1);
                    s.cur = ((i + 1) % BUFFERS) as u8;
                }
            }
            if dma & 0x10 != 0 {
                let pos = read(BASE + 0x1014);
                let (i, end) = ((pos & 3) as usize, ((pos >> 16) as usize).min(BUF_LEN));
                events += drain(&mut s, i, end, &mut f);
                s.stats.partial = s.stats.partial.wrapping_add(1);
                s.cur = i as u8;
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
                let mut words = [0u32; ROWS];
                for (r, w) in words.iter_mut().enumerate() {
                    *w = read(BASE + 0x3C + 4 * r);
                }
                s.stats.last_rows = words;
                s.stats.rows = s.stats.rows.wrapping_add(1);
                // Row words raised before this pass's events may predate them: fw 1.13 applies them; we drop them and
                // keep asking, so the next ones (raised after this pass) give the levels after the events.
                if events == 0 {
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

/// Report the bytes of buffer `i` from its read position up to `end`; the next read starts at `end` (at 0 once the
/// buffer is full). Returns the number of events.
fn drain(s: &mut State, i: usize, end: usize, f: &mut impl FnMut(Report)) -> u32 {
    let start = s.next[i] as usize;
    s.next[i] = if end >= BUF_LEN { 0 } else { end as u8 };
    if end <= start {
        return 0;
    }
    // SAFETY: the buffers' lines hold nothing but the buffers, which the CPU never writes (`start` cleaned them).
    unsafe { soc::dcache_invalidate(buf_addr(i), BUF_LEN) };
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
