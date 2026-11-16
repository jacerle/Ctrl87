//! The watchdog: a Synopsys DW_apb_wdt at `0xB0000000` on clock ID `0x0B` (docs/hardware.md, "Watchdog"; found in
//! NationalChip's stage-2 loader, whose `reboot` command resets the chip through it). Our use:
//!
//! - **Mode:** a system reset at the first timeout (`CR.RMOD` = 0); nothing takes its interrupt (40).
//! - **Timeout:** `2^(16 + TOP)` cycles of its clock. The clock's rate is measured against `mtime` when it starts, and
//!   `start` picks the shortest timeout of at least the requested one, so no assumption about the clock's source or
//!   divider is needed. A counter that does not move (the emulator) leaves the watchdog off.
//! - **Feeding:** `feed` writes the restart key; the application calls it from its polling loop.
//! - **Resets:** on the keyboard a soft reset (CSR `0x7E1`) and a watchdog reset leave it stopped, and nothing in the
//!   ROM loader restarts it (docs/hardware.md). As a guard the start-up stops one it finds running (`stop_if_running`,
//!   before the Esc check that may enter the ROM loader), and `soc::system_reset` stops it before entering the ROM
//!   loader, which must not be reset in the middle of a flash write.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::rt;
use crate::soc::{self, modify, read, write};

const BASE: usize = 0xB000_0000;
/// Control: bit 0 enable, bit 1 response mode (0 = system reset at the first timeout).
const CR: usize = BASE;
/// Timeout range: bits 3:0 `TOP`, bits 7:4 `TOP_INIT` (the first period after the enable).
const TORR: usize = BASE + 0x04;
/// Current counter value (counts down).
const CCVR: usize = BASE + 0x08;
/// Counter restart: write `RESTART`.
const CRR: usize = BASE + 0x0C;
const STAT: usize = BASE + 0x10;
const RESTART: u32 = 0x76;
const TOP_MAX: u32 = 15;
/// The clock register of clock ID `0x0B`; bits 28/29 are its gates.
const CLOCK_REG: usize = soc::CLOCK_BASE + 0xA4;

/// We enabled the watchdog (it is fed from then on, even if its rate could not be measured).
static ARMED: AtomicBool = AtomicBool::new(false);
/// The measured clock rate in Hz, else 0.
static RATE_HZ: AtomicU32 = AtomicU32::new(0);
static TOP: AtomicU32 = AtomicU32::new(0);
static FEEDS: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Debug)]
pub enum Error {
    /// The counter did not move while enabled: stopped again, or, if the enable does not clear (as on the keyboard,
    /// 2026-11-16), left at the longest timeout and fed.
    NotCounting,
}

#[derive(Clone, Copy)]
pub struct Status {
    /// The clock rate measured at the start, 0 if we do not run the watchdog.
    pub rate_hz: u32,
    pub top: u32,
    pub timeout_ms: u32,
    pub feeds: u32,
    /// `CR`, `TORR`, `CCVR` and `STAT` now (0 for all with the block's clock gated off).
    pub regs: [u32; 4],
}

fn clock_on() -> bool {
    read(CLOCK_REG) & 3 << 28 != 0
}

fn timeout_ms(rate_hz: u32, top: u32) -> u32 {
    ((1u64 << (16 + top)) * 1000 / rate_hz.max(1) as u64) as u32
}

/// At start-up: stop a watchdog that the reset left running. Returns `CR` as found, or `None` with the block's clock
/// gated off (then it cannot run, and its registers are not touched). The enable does not clear on the keyboard
/// (2026-11-16): then the longest timeout is set and the counter restarted instead, which leaves at least 89 s.
#[inline(never)]
pub fn stop_if_running() -> Option<u32> {
    if !clock_on() {
        return None;
    }
    let cr = read(CR);
    if cr & 1 != 0 {
        disable();
    }
    Some(cr)
}

/// Clear the enable; if it stays set, the longest timeout and a restart. Returns whether the watchdog still runs.
fn disable() -> bool {
    modify(CR, |v| v & !1);
    if read(CR) & 1 == 0 {
        return false;
    }
    write(TORR, TOP_MAX | TOP_MAX << 4);
    write(CRR, RESTART);
    true
}

/// Start the watchdog with a timeout of at least `min_ms`: clock on, reset mode, the longest timeout while the rate is
/// measured over about 2 ms of `mtime`, then the chosen timeout. The counter loads its period in its own clock domain
/// after the enable and the restart (on the keyboard a read right after them gave no usable value), so the
/// measurement starts once it reads a value of the longest period.
pub fn start(min_ms: u32) -> Result<Status, Error> {
    soc::clock_on(soc::CLK_WDT);
    modify(CR, |v| v & !3);
    write(TORR, TOP_MAX | TOP_MAX << 4);
    modify(CR, |v| v | 1);
    write(CRR, RESTART);
    ARMED.store(true, Ordering::Relaxed);
    soc::wait_until(10_000, || read(CCVR) >= 1 << 30);
    let (t0, c0) = (rt::mtime(), read(CCVR));
    let span = (rt::mtime_hz() / 500) as u64;
    while rt::mtime() - t0 < span {}
    let (t1, c1) = (rt::mtime(), read(CCVR));
    let ticks = c0.wrapping_sub(c1);
    if ticks == 0 || ticks >= 1 << 30 {
        ARMED.store(disable(), Ordering::Relaxed);
        return Err(Error::NotCounting);
    }
    let rate_hz = (ticks as u64 * rt::mtime_hz() as u64 / (t1 - t0).max(1)) as u32;
    let top = (0..=TOP_MAX).find(|&t| timeout_ms(rate_hz, t) >= min_ms).unwrap_or(TOP_MAX);
    write(TORR, top | top << 4);
    write(CRR, RESTART);
    TOP.store(top, Ordering::Relaxed);
    RATE_HZ.store(rate_hz, Ordering::Relaxed);
    Ok(status())
}

/// Restart the counter (a no-op unless `start` enabled it).
pub fn feed() {
    if ARMED.load(Ordering::Relaxed) {
        write(CRR, RESTART);
        FEEDS.store(FEEDS.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
    }
}

pub fn running() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// Before a reset into the ROM loader (`soc::system_reset`): stop the watchdog if we started it. Its enable does not
/// clear on the keyboard, so this leaves the longest timeout (at least 89 s) for the loader session.
#[inline(never)]
pub fn stop_for_loader() {
    if ARMED.swap(false, Ordering::Relaxed) {
        disable();
    }
}

pub fn status() -> Status {
    let rate_hz = RATE_HZ.load(Ordering::Relaxed);
    let top = TOP.load(Ordering::Relaxed);
    let regs = if clock_on() { [read(CR), read(TORR), read(CCVR), read(STAT)] } else { [0; 4] };
    Status {
        rate_hz,
        top,
        timeout_ms: if rate_hz != 0 { timeout_ms(rate_hz, top) } else { 0 },
        feeds: FEEDS.load(Ordering::Relaxed),
        regs,
    }
}
