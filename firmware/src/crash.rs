//! The crash record: why the previous run ended, kept across resets in SRAM that nothing clears (`.noinit`, the 256
//! bytes above the initial stack pointer; link.x).
//!
//! - **Start-up** (`start`, the first thing `main` does): a record with a valid magic and checksum says how the
//!   previous run ended: a reset it asked for (`reboot`, `loader`, the Esc check), a trap, a panic, or nothing at all
//!   (the record still says "running"): then the watchdog reset the chip, or the power went off for so short a time
//!   that SRAM kept its contents. No valid record means a power-on, and a new record starts.
//! - **Trap** (`_trap` in rt.rs: any exception outside `rt::probe_read`, and any interrupt) and **panic**: the cause,
//!   `mepc`, `mtval`, `ra`, `sp` (for a trap) and the first code addresses found on the stack (both) go into the
//!   record, then `soc::system_reset` restarts the chip; the build's symbol table (`work/fwbuild/*.nm`) turns the
//!   addresses into functions. Before this, a trap or panic halted the firmware for good. The panic's source location
//!   and message are not kept: their strings would cost about 11 KB of SRAM (`.rodata`), more than the RMK build has.
//! - **Heartbeat** (`heartbeat`, from the polling loop a few times a second): the time since start-up, so an
//!   unexplained end shows when the firmware was last alive.
//! - **Alert:** every automatic restart (trap, panic, unexplained end) counts up `alert` until `dismiss`; the
//!   application shows it (M3: a red pixel on the display).
//!
//! Every write cleans the record's data-cache lines, so it is in SRAM when the watchdog resets the chip. A power-off
//! loses the record.

use core::cell::UnsafeCell;
use core::fmt::Write;
use core::mem::{MaybeUninit, size_of};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::console::Line;
use crate::soc::{AON_BASE, read};
use crate::{rt, soc, wdt};

const MAGIC: u32 = 0xC87C_4A5E;
/// Code addresses kept from the stack.
pub const STACK_WORDS: usize = 8;
/// How far up the stack `scan_stack` looks.
const SCAN_BYTES: u32 = 2048;

/// How a run ended (`Record::state` while it runs: `RUNNING`). `NONE`: no record (power-on).
const NONE: u32 = 0;
const RUNNING: u32 = 1;
const REBOOT: u32 = 2;
const LOADER: u32 = 3;
const TRAP: u32 = 4;
const PANIC: u32 = 5;
/// Only in `Crash::kind`: the record still said `RUNNING` at the next start.
const UNEXPLAINED: u32 = 6;

/// Number of recent boots kept in `.noinit.wake` for diagnosing wakes from deep sleep:
/// `[magic, (boot, AON +04, AON +08, AON +0C) × WAKE_SLOTS]`, oldest first.
const WAKE_SLOTS: usize = 4;
const WAKE_WORDS: usize = 1 + WAKE_SLOTS * 4;
const WAKE_MAGIC: u32 = 0xC87A_0E01;

struct WakeSlot(UnsafeCell<MaybeUninit<[u32; WAKE_WORDS]>>);
// SAFETY: one hart; written once in `start()` before any reader runs.
unsafe impl Sync for WakeSlot {}

#[unsafe(link_section = ".noinit.wake")]
static WAKE_SLOT: WakeSlot = WakeSlot(UnsafeCell::new(MaybeUninit::uninit()));

/// The latest automatic restart.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Crash {
    /// `TRAP`, `PANIC`, `UNEXPLAINED`; 0 if none was recorded.
    pub kind: u32,
    /// The start number of the run that ended (`Info::boot` counts them).
    pub boot: u32,
    /// Time since that run's start, in ms (for `UNEXPLAINED`: at its last heartbeat).
    pub uptime_ms: u32,
    /// A trap's registers (zero for a panic, except `sp`).
    pub mcause: u32,
    pub mepc: u32,
    pub mtval: u32,
    pub ra: u32,
    pub sp: u32,
    /// For `UNEXPLAINED`: AON `+04`, `+78`, `+88` at the start that found it (the reset or wake-up cause, hypothesis).
    pub aon: [u32; 3],
    /// Words on the stack above `sp` that are code addresses (return addresses, mostly), innermost first; 0 = none.
    pub stack: [u32; STACK_WORDS],
}

impl Crash {
    /// Up to four letters for the display: `TRAP`, `PANC` (a panic), `WDT` (no recorded end: the watchdog, or a power
    /// loss that SRAM survived); empty if none was recorded.
    pub fn label(&self) -> &'static str {
        match self.kind {
            TRAP => "TRAP",
            PANIC => "PANC",
            UNEXPLAINED => "WDT",
            _ => "",
        }
    }
}

const NO_CRASH: Crash = Crash {
    kind: 0,
    boot: 0,
    uptime_ms: 0,
    mcause: 0,
    mepc: 0,
    mtval: 0,
    ra: 0,
    sp: 0,
    aon: [0; 3],
    stack: [0; STACK_WORDS],
};

#[derive(Clone, Copy)]
#[repr(C)]
struct Record {
    magic: u32,
    /// Starts since the record began (the current one included).
    boots: u32,
    /// Automatic restarts since the record began.
    crashes: u32,
    /// Automatic restarts not yet dismissed.
    alert: u32,
    state: u32,
    /// Heartbeat: ms since this run's start.
    uptime_ms: u32,
    last: Crash,
    check: u32,
}

const WORDS: usize = size_of::<Record>() / 4;
const _: () = assert!(size_of::<Record>() % 4 == 0 && size_of::<Record>() <= 256);

#[unsafe(link_section = ".sram.rodata.crash")]
static NEW: Record = Record { magic: MAGIC, boots: 0, crashes: 0, alert: 0, state: NONE, uptime_ms: 0, last: NO_CRASH, check: 0 };

struct Slot(UnsafeCell<MaybeUninit<Record>>);

// SAFETY: one hart; written from the polling loop, or from the trap and panic paths, which never return to it.
unsafe impl Sync for Slot {}

#[unsafe(link_section = ".noinit")]
static SLOT: Slot = Slot(UnsafeCell::new(MaybeUninit::uninit()));

unsafe extern "C" {
    static _stack_top: u32;
}

fn words() -> *mut u32 {
    SLOT.0.get().cast()
}

fn checksum(w: &[u32; WORDS]) -> u32 {
    w[..WORDS - 1].iter().fold(0x811C_9DC5, |h, &x| (h ^ x).rotate_left(5).wrapping_mul(0x0100_0193))
}

/// The record, if SRAM holds a valid one.
fn load() -> Option<Record> {
    let mut w = [0u32; WORDS];
    for (i, x) in w.iter_mut().enumerate() {
        // SAFETY: inside the `.noinit` slot; any bit pattern is a valid `u32`.
        *x = unsafe { words().add(i).read_volatile() };
    }
    if w[0] != MAGIC || w[WORDS - 1] != checksum(&w) {
        return None;
    }
    // SAFETY: `Record` is `repr(C)` of `u32`s without padding: every bit pattern is valid.
    Some(unsafe { core::mem::transmute::<[u32; WORDS], Record>(w) })
}

fn store(r: &Record) {
    // SAFETY: as in `load`.
    let mut w = unsafe { core::mem::transmute::<Record, [u32; WORDS]>(*r) };
    w[0] = MAGIC;
    w[WORDS - 1] = checksum(&w);
    for (i, x) in w.iter().enumerate() {
        // SAFETY: inside the `.noinit` slot.
        unsafe { words().add(i).write_volatile(*x) };
    }
    soc::dcache_clean(words() as usize, 256);
}

/// ms since this run's start (`mtime` starts at the chip reset).
pub fn uptime_ms() -> u32 {
    (rt::mtime() * 1000 / rt::mtime_hz().max(1) as u64) as u32
}

/// What `start` found, for `report` and the console.
static PREV_STATE: AtomicU32 = AtomicU32::new(NONE);
static PREV_UPTIME_MS: AtomicU32 = AtomicU32::new(0);
/// `CR` of the watchdog at start-up, with bit 31 set if the block's clock was on (so it was read).
static WDT_AT_START: AtomicU32 = AtomicU32::new(0);
static AON_AT_START: [AtomicU32; 3] = [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// At start-up, before anything else: stop a watchdog the reset left running, classify how the previous run ended,
/// and start this run's entry. SRAM only (`tools/check-xip.py`).
#[inline(never)]
#[unsafe(link_section = ".sram.text.crash")]
pub fn start() {
    if let Some(cr) = wdt::stop_if_running() {
        WDT_AT_START.store(cr | 1 << 31, Ordering::Relaxed);
    }
    let aon = [read(AON_BASE + 0x04), read(AON_BASE + 0x78), read(AON_BASE + 0x88)];
    let (aon08, aon0c) = (read(AON_BASE + 0x08), read(AON_BASE + 0x0C));
    for (a, v) in AON_AT_START.iter().zip(aon) {
        a.store(v, Ordering::Relaxed);
    }
    let mut r = load().unwrap_or(NEW);
    let prev_ms = r.uptime_ms;
    PREV_STATE.store(r.state, Ordering::Relaxed);
    PREV_UPTIME_MS.store(prev_ms, Ordering::Relaxed);
    if r.state == RUNNING {
        r.last = Crash { kind: UNEXPLAINED, boot: r.boots, uptime_ms: prev_ms, aon, ..NO_CRASH };
        r.crashes = r.crashes.wrapping_add(1);
        r.alert = r.alert.wrapping_add(1);
    }
    r.boots = r.boots.wrapping_add(1);
    r.state = RUNNING;
    r.uptime_ms = 0;
    // Record this boot's AON wake registers in `.noinit.wake` before `store(&r)` cleans the `.noinit` cache lines.
    let p = WAKE_SLOT.0.get().cast::<u32>();
    // SAFETY: single hart in early startup; `p` points to `WAKE_WORDS` u32s in `.noinit.wake`.
    unsafe {
        let init = p.read_volatile() != WAKE_MAGIC;
        p.write_volatile(WAKE_MAGIC);
        for i in 1..WAKE_WORDS - 4 {
            p.add(i).write_volatile(if init { 0 } else { p.add(i + 4).read_volatile() });
        }
        let t = WAKE_WORDS - 4;
        p.add(t).write_volatile(r.boots);
        p.add(t + 1).write_volatile(aon[0]);
        p.add(t + 2).write_volatile(aon08);
        p.add(t + 3).write_volatile(aon0c);
    }
    store(&r);
}

/// From the polling loop, a few times a second: the time since start-up.
pub fn heartbeat() {
    if let Some(mut r) = load() {
        r.uptime_ms = uptime_ms();
        store(&r);
    }
}

/// `soc::system_reset`: a reset this run asked for, unless a trap or panic is the reason.
pub fn note_reset(loader: bool) {
    if let Some(mut r) = load()
        && r.state == RUNNING
    {
        r.state = if loader { LOADER } else { REBOOT };
        r.uptime_ms = uptime_ms();
        store(&r);
    }
}

fn is_code(w: u32) -> bool {
    (0x3000_2040..0x3002_8000).contains(&w) || (0x1300_2000..0x1307_0000).contains(&w)
}

/// The first `STACK_WORDS` words above `sp` (up to `SCAN_BYTES`, below the stack's top) that are code addresses, a
/// repeat of the one before left out.
fn scan_stack(sp: u32) -> [u32; STACK_WORDS] {
    let mut out = [0; STACK_WORDS];
    let top = &raw const _stack_top as u32;
    if sp & 3 != 0 || !(0x2000_0000..top).contains(&sp) {
        return out;
    }
    let mut n = 0;
    let mut a = sp;
    while a < top.min(sp + SCAN_BYTES) && n < STACK_WORDS {
        // SAFETY: a word of SRAM between `sp` and the stack's top.
        let w = unsafe { (a as *const u32).read_volatile() };
        if is_code(w) && (n == 0 || out[n - 1] != w) {
            out[n] = w;
            n += 1;
        }
        a += 4;
    }
    out
}

fn record_crash(c: Crash) {
    let mut r = load().unwrap_or(NEW);
    let uptime = uptime_ms();
    r.last = Crash { boot: r.boots, uptime_ms: uptime, ..c };
    r.crashes = r.crashes.wrapping_add(1);
    r.alert = r.alert.wrapping_add(1);
    r.state = c.kind;
    r.uptime_ms = uptime;
    store(&r);
}

/// Automatic restarts not yet dismissed.
pub fn alert() -> u32 {
    load().map_or(0, |r| r.alert)
}

/// Dismiss the alert; returns how many restarts it counted.
pub fn dismiss() -> u32 {
    match load() {
        Some(mut r) if r.alert != 0 => {
            let n = r.alert;
            r.alert = 0;
            store(&r);
            n
        }
        _ => 0,
    }
}

/// Written by `_trap` (rt.rs) before it calls `c87_crash_trap`: `ra`, `sp`, `mcause`, `mepc`, `mtval`, and how many
/// traps reached the crash path (a second one resets at once, without recording).
#[unsafe(no_mangle)]
static C87_TRAP_FRAME: [AtomicU32; 6] =
    [AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0)];

/// The crash path of `_trap`, on a fresh stack at `_stack_top`. SRAM only (`tools/check-xip.py`).
#[unsafe(no_mangle)]
#[inline(never)]
#[unsafe(link_section = ".sram.text.crash")]
extern "C" fn c87_crash_trap() -> ! {
    let f = |i: usize| C87_TRAP_FRAME[i].load(Ordering::Relaxed);
    record_crash(Crash {
        kind: TRAP,
        ra: f(0),
        sp: f(1),
        mcause: f(2),
        mepc: f(3),
        mtval: f(4),
        stack: scan_stack(f(1)),
        ..NO_CRASH
    });
    soc::system_reset(None)
}

static PANICKING: AtomicBool = AtomicBool::new(false);

/// The panic handler: it only reads `sp` and passes it on, so its own frame stays small and the stack scan in
/// `c87_crash_panic` (whose larger frame lies below `sp`) does not start in stale slots. `info` stays unused, so that
/// the panic messages and locations are left out of the image.
#[panic_handler]
#[unsafe(link_section = ".sram.text.crash")]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    let sp: u32;
    // SAFETY: reads the stack pointer.
    unsafe { core::arch::asm!("mv {}, sp", out(reg) sp) };
    c87_crash_panic(sp)
}

/// Record the code addresses on the stack above `sp`, then reset. A panic inside this resets at once. SRAM only
/// (`tools/check-xip.py`).
#[unsafe(no_mangle)]
#[inline(never)]
#[unsafe(link_section = ".sram.text.crash")]
extern "C" fn c87_crash_panic(sp: u32) -> ! {
    if !PANICKING.swap(true, Ordering::Relaxed) {
        record_crash(Crash { kind: PANIC, sp, stack: scan_stack(sp), ..NO_CRASH });
    }
    soc::system_reset(None)
}

/// What the record says, for the console.
#[derive(Clone, Copy)]
pub struct Info {
    /// No valid record at this start (power-on).
    pub fresh: bool,
    pub boot: u32,
    pub crashes: u32,
    pub alert: u32,
    pub last: Crash,
}

pub fn info() -> Info {
    let r = load().unwrap_or(NEW);
    Info {
        fresh: PREV_STATE.load(Ordering::Relaxed) == NONE,
        boot: r.boots,
        crashes: r.crashes,
        alert: r.alert,
        last: r.last,
    }
}

/// The exception code is `mcause` bits 11:0: in CLIC mode the T-Head core keeps the previous privilege and interrupt
/// state in bits 27–29 (`0x30000002` on the keyboard for an illegal instruction, 2026-11-16).
fn cause_name(mcause: u32) -> &'static str {
    if mcause & 1 << 31 != 0 {
        return "interrupt";
    }
    match mcause & 0xFFF {
        0 => "instruction address misaligned",
        1 => "instruction access fault",
        2 => "illegal instruction",
        3 => "breakpoint",
        4 => "load address misaligned",
        5 => "load access fault",
        6 => "store address misaligned",
        7 => "store access fault",
        11 => "ecall",
        _ => "other",
    }
}

fn write_ms(l: &mut Line, ms: u32) {
    let _ = write!(l, "{}.{:03} s", ms / 1000, ms % 1000);
}

/// One line about a recorded crash.
pub fn describe(l: &mut Line, c: &Crash) {
    match c.kind {
        TRAP => {
            let _ = write!(
                l,
                "trap: mcause {:#x} ({}) at mepc {:#010x}, mtval {:#x}, ra {:#010x}, sp {:#010x}",
                c.mcause,
                cause_name(c.mcause),
                c.mepc,
                c.mtval,
                c.ra,
                c.sp
            );
        }
        PANIC => {
            let _ = write!(l, "panic: sp {:#010x}", c.sp);
        }
        UNEXPLAINED => {
            let _ = write!(
                l,
                "no recorded end (the watchdog, or a power loss that SRAM survived); AON +04 {:#x} +78 {:#x} +88 {:#x} \
                 at the next start",
                c.aon[0],
                c.aon[1],
                c.aon[2]
            );
        }
        _ => {
            let _ = write!(l, "none recorded");
            return;
        }
    }
    if c.stack[0] != 0 {
        let _ = write!(l, "; code addresses on the stack:");
        for &a in c.stack.iter().take_while(|&&a| a != 0) {
            let _ = write!(l, " {a:08x}");
        }
    }
    let _ = write!(l, "; in run {} after ", c.boot);
    write_ms(l, c.uptime_ms);
}

/// The start-up lines: how the previous run ended, the alert, a watchdog found running.
pub fn report(mut log: impl FnMut(&Line)) {
    let i = info();
    let mut l = Line::new();
    let _ = write!(l, "crash record: start {}, ", i.boot);
    let prev_ms = PREV_UPTIME_MS.load(Ordering::Relaxed);
    match PREV_STATE.load(Ordering::Relaxed) {
        NONE => {
            let _ = write!(l, "none in SRAM before (power-on): new record");
        }
        state @ (REBOOT | LOADER) => {
            let _ =
                write!(l, "the previous run asked for {} after ", if state == LOADER { "the ROM loader" } else { "a reset" });
            write_ms(&mut l, prev_ms);
        }
        _ => {
            let _ = write!(l, "previous run: ");
            describe(&mut l, &i.last);
        }
    }
    write_wakes(&mut l);
    log(&l);
    if i.alert != 0 {
        let mut l = Line::new();
        let _ = write!(
            l,
            "crash alert: {} automatic restart(s) not dismissed ({} since the record began)",
            i.alert,
            i.crashes
        );
        log(&l);
    }
    let w = WDT_AT_START.load(Ordering::Relaxed);
    if w & 1 != 0 {
        let mut l = Line::new();
        let _ = write!(l, "watchdog: found running at start-up (CR {:#x}), stopped", w & !(1 << 31));
        log(&l);
    }
}

/// AON `+04`, `+78`, `+88` read at this start.
pub fn aon_at_start() -> [u32; 3] {
    [0, 1, 2].map(|i| AON_AT_START[i].load(Ordering::Relaxed))
}

/// Append recent boots' AON wake registers (`boot/+04/+08/+0c` in hex) from `.noinit.wake` onto `l`.
#[inline(never)]
pub fn write_wakes(l: &mut Line) {
    let _ = l.write_str("; wakes:");
    let p = WAKE_SLOT.0.get().cast::<u32>();
    // SAFETY: initialized in `start()` before any caller runs.
    unsafe {
        for s in 0..WAKE_SLOTS {
            let b = 1 + s * 4;
            if p.add(b).read_volatile() == 0 {
                continue;
            }
            for j in 0..4 {
                l.push_byte(if j == 0 { b' ' } else { b'/' });
                let v = p.add(b + j).read_volatile();
                let mut sh = 28u32;
                while sh > 0 && (v >> sh) == 0 {
                    sh -= 4;
                }
                loop {
                    let d = ((v >> sh) & 0xF) as u8;
                    l.push_byte(if d < 10 { b'0' + d } else { b'a' + d - 10 });
                    if sh == 0 {
                        break;
                    }
                    sh -= 4;
                }
            }
        }
    }
}

/// Console `crash test trap`: an illegal instruction.
#[inline(never)]
pub fn test_trap() -> ! {
    // SAFETY: traps; the trap handler records it and resets.
    unsafe { core::arch::asm!(".option push", ".option norvc", "unimp", ".option pop") };
    soc::system_reset(None)
}

/// Console `crash test panic`.
#[inline(never)]
pub fn test_panic() -> ! {
    panic!("crash test")
}

/// Console `crash test hang`: spin with interrupts off, until the watchdog resets the chip.
#[inline(never)]
pub fn test_hang() -> ! {
    critical_section::with(|_| {
        loop {
            core::hint::spin_loop();
        }
    })
}
