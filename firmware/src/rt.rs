//! Start-up code and the small runtime pieces that a bare-metal Rust program needs: entry, `.bss` zeroing, trap
//! handler (with fault-tolerant probing for the console's memory reads; crashes go to `crash.rs`, which also has the
//! panic handler), a stack watermark, critical sections, clock bookkeeping and an `embassy-time` driver.

use core::arch::{asm, global_asm};
use core::cell::Cell;
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::Waker;
use critical_section::Mutex;

// The bootloader jumps to the payload start (0x10002040, the instruction view of SRAM). Invalidate the instruction
// cache like the vendor reset code does (`th.icache.iall`), then continue in the 0x3000 view the code is linked for.
// `_start` uses PC-relative addressing, which is only right once we run at the linked address.
//
// The trap handler recovers from synchronous exceptions raised while `PROBE_ARMED` is set (a load in `probe_read`,
// always a 4-byte instruction): it records the fault and skips the load. Anything else is a crash: it saves `ra`, `sp`,
// `mcause`, `mepc` and `mtval` in `C87_TRAP_FRAME` and calls `crash::c87_crash_trap` on a fresh stack, which records
// them and resets the chip. The handler touches no stack (`t0` waits in `mscratch`), so a bad `sp` cannot fault again;
// a second trap on the crash path resets at once.
global_asm!(
    r#"
    .section .text.entry, "ax"
    .global _entry
_entry:
    .option push
    .option norelax
    .word 0x0100000b
    fence.i
    lui t0, %hi(_start)
    addi t0, t0, %lo(_start)
    jr t0
    .option pop

    .section .text._start, "ax"
    .global _start
_start:
    csrci mstatus, 8
    csrw mie, zero
    li t0, 0x2000
    csrs mstatus, t0
    fscsr zero
    la t0, _trap
    csrw mtvec, t0
    la sp, _stack_top
    la t0, __bss_start
    la t1, __bss_end
1:  bgeu t0, t1, 2f
    sw zero, 0(t0)
    addi t0, t0, 4
    j 1b
2:  la t0, __lowram_start
    la t1, __lowram_end
3:  bgeu t0, t1, 4f
    sw zero, 0(t0)
    addi t0, t0, 4
    j 3b
4:  la t0, __bss_end
    li t1, {stack_paint}
    addi t2, sp, -256
5:  bgeu t0, t2, 6f
    sw t1, 0(t0)
    addi t0, t0, 4
    j 5b
6:  call main
7:  wfi
    j 7b

    .section .text._trap, "ax"
    .balign 64
    .global _trap
_trap:
    csrw mscratch, t0
    csrr t0, mcause
    bltz t0, 8f
    la t0, PROBE_ARMED
    lw t0, 0(t0)
    beqz t0, 8f
    la t0, PROBE_ARMED
    sw zero, 0(t0)
    la t0, PROBE_FAULTED
    sw t0, 0(t0)
    csrr t0, mepc
    addi t0, t0, 4
    csrw mepc, t0
    csrr t0, mscratch
    mret
8:  la t0, C87_TRAP_FRAME
    sw ra, 0(t0)
    sw sp, 4(t0)
    csrr ra, mcause
    sw ra, 8(t0)
    csrr ra, mepc
    sw ra, 12(t0)
    csrr ra, mtval
    sw ra, 16(t0)
    lw ra, 20(t0)
    addi ra, ra, 1
    sw ra, 20(t0)
    addi ra, ra, -1
    bnez ra, 9f
    la sp, _stack_top
    call c87_crash_trap
9:  fence
    fence
    .word 0x0010000b
    fence
    fence
    csrr t0, 0x7e1
    andi t0, t0, -4
    ori t0, t0, 2
    csrw 0x7e1, t0
10: j 10b
"#,
    stack_paint = const STACK_PAINT,
);

/// `_start` fills the free stack (from the end of `.bss` to 256 bytes below the initial `sp`) with this word, so the
/// deepest use so far can be measured (`stack_unused`).
const STACK_PAINT: u32 = 0xC87A_CC87;

unsafe extern "C" {
    static __bss_end: u32;
    static _stack_top: u32;
}

/// Stack bytes above the end of `.bss` that still hold `_start`'s fill pattern, i.e. that have never been used, and
/// the size of the whole stack area.
pub fn stack_unused() -> (usize, usize) {
    let start = &raw const __bss_end as usize;
    let top = &raw const _stack_top as usize;
    let mut p = start;
    // SAFETY: reads of SRAM between the end of .bss and the stack pointer's lowest address so far.
    while p < top && unsafe { (p as *const u32).read_volatile() } == STACK_PAINT {
        p += 4;
    }
    (p - start, top - start)
}

#[unsafe(no_mangle)]
static PROBE_ARMED: AtomicU32 = AtomicU32::new(0);
#[unsafe(no_mangle)]
static PROBE_FAULTED: AtomicU32 = AtomicU32::new(0);

/// Read a 32-bit word, returning `None` if the access raises an exception (unmapped or misaligned address).
pub fn probe_read(addr: usize) -> Option<u32> {
    PROBE_FAULTED.store(0, Ordering::SeqCst);
    PROBE_ARMED.store(1, Ordering::SeqCst);
    let value: u32;
    // SAFETY: a plain load; a fault is caught by `_trap`, which skips this 4-byte instruction.
    unsafe {
        asm!(".option push", ".option norvc", "lw {0}, 0({1})", ".option pop", out(reg) value, in(reg) addr);
    }
    PROBE_ARMED.store(0, Ordering::SeqCst);
    if PROBE_FAULTED.load(Ordering::SeqCst) != 0 { None } else { Some(value) }
}

struct SingleHartCs;
critical_section::set_impl!(SingleHartCs);

// SAFETY: one hart; clearing mstatus.MIE masks every interrupt.
unsafe impl critical_section::Impl for SingleHartCs {
    unsafe fn acquire() -> bool {
        let mstatus: usize;
        unsafe { asm!("csrrci {}, mstatus, 8", out(reg) mstatus) };
        mstatus & 8 != 0
    }

    unsafe fn release(was_enabled: bool) {
        if was_enabled {
            unsafe { asm!("csrsi mstatus, 8") };
        }
    }
}

/// The CPU clock in Hz. Starts at the 24 MHz crystal; `clock::switch_to_160mhz` updates it.
static SYSCLK_HZ: AtomicU32 = AtomicU32::new(24_000_000);
/// The rate `mtime` counts at. The vendor firmware treats it as the system clock; `calibrate_mtime` measures it.
static MTIME_HZ: AtomicU32 = AtomicU32::new(24_000_000);

pub fn sysclk_hz() -> u32 {
    SYSCLK_HZ.load(Ordering::Relaxed)
}

pub fn set_sysclk_hz(hz: u32) {
    SYSCLK_HZ.store(hz, Ordering::Relaxed);
}

pub fn mtime_hz() -> u32 {
    MTIME_HZ.load(Ordering::Relaxed)
}

/// Set the measured `mtime` rate; `mtime` counts the system clock, so this is the system clock too.
pub fn set_mtime_hz(hz: u32) {
    MTIME_HZ.store(hz, Ordering::Relaxed);
    SYSCLK_HZ.store(hz, Ordering::Relaxed);
}

/// Ticks added to the CLINT's `mtime` (`mtime_adjust`), low and high word. Written only by `clock::slow_sleep` from the
/// polling loop with interrupts off (nothing traps), so the two words cannot be read half-updated.
static MTIME_ADJ_LO: AtomicU32 = AtomicU32::new(0);
static MTIME_ADJ_HI: AtomicU32 = AtomicU32::new(0);

fn mtime_adj() -> u64 {
    (MTIME_ADJ_HI.load(Ordering::Relaxed) as u64) << 32 | MTIME_ADJ_LO.load(Ordering::Relaxed) as u64
}

/// Add ticks to `mtime`: the CLINT's `mtime` counts the CPU clock, so it falls behind while the CPU runs from the
/// crystal in `clock::slow_sleep`, which adds the difference afterwards.
pub fn mtime_adjust(ticks: u64) {
    let v = mtime_adj() + ticks;
    MTIME_ADJ_LO.store(v as u32, Ordering::Relaxed);
    MTIME_ADJ_HI.store((v >> 32) as u32, Ordering::Relaxed);
}

/// The time in ticks of `mtime_hz`: the CLINT's `mtime` plus what `mtime_adjust` added.
pub fn mtime() -> u64 {
    mtime_hw() + mtime_adj()
}

/// `mtime` of the CLINT itself.
pub fn mtime_hw() -> u64 {
    const LO: *const u32 = 0xE000_BFF8usize as *const u32;
    const HI: *const u32 = 0xE000_BFFCusize as *const u32;
    loop {
        // SAFETY: CLINT registers, read-only use.
        let (h1, l, h2) = unsafe { (HI.read_volatile(), LO.read_volatile(), HI.read_volatile()) };
        if h1 == h2 {
            return (h1 as u64) << 32 | l as u64;
        }
    }
}

/// The CLINT's `mtimecmp` (docs/hardware.md, memory map). Its only users: `clock::regulator_mode` (the clock switch at
/// start-up and `clock::slow_sleep`) and `sleep_until`/`sleep_until_hw`; all leave it at its maximum.
const MTIMECMP_LO: *mut u32 = 0xE000_4000usize as *mut u32;
const MTIMECMP_HI: *mut u32 = 0xE000_4004usize as *mut u32;
/// The CLIC's per-interrupt bytes, 4 per interrupt: pending (`+0`), enable (`+1`, bit 0), attributes, control.
const CLIC_IP: usize = 0xE080_1000;
const CLIC_IE: usize = 0xE080_1001;
/// The machine timer's interrupt (`mtime` ≥ `mtimecmp`), as the vendor's OS tick registers it.
pub const IRQ_MTIMER: usize = 7;
/// `mie.MTIE`.
const MIE_MTIE: usize = 1 << 7;

/// The CLIC enable byte of an interrupt below 64.
pub fn clic_ie(irq: usize) -> *mut u8 {
    (CLIC_IE + 4 * irq) as *mut u8
}

/// The CLIC pending byte of an interrupt below 64.
pub fn clic_ip(irq: usize) -> u8 {
    // SAFETY: CLIC pending byte of an interrupt below 64.
    unsafe { ((CLIC_IP + 4 * irq) as *const u8).read_volatile() }
}

/// Set `mtimecmp` for the time `at` (of `mtime`, with the adjustment; `u64::MAX` = never).
pub fn set_mtimecmp(at: u64) {
    set_mtimecmp_hw(if at == u64::MAX { at } else { at.saturating_sub(mtime_adj()) });
}

/// Set the CLINT's `mtimecmp` itself: the high word to all ones first, so the compare never passes through a value
/// below both.
pub fn set_mtimecmp_hw(at: u64) {
    // SAFETY: CLINT registers.
    unsafe {
        MTIMECMP_HI.write_volatile(u32::MAX);
        MTIMECMP_LO.write_volatile(at as u32);
        MTIMECMP_HI.write_volatile((at >> 32) as u32);
    }
}

/// Sleep in `wfi` until `mtime` reaches `at`, with interrupts globally off: `mstatus.MIE` stays 0, so no trap is taken.
/// The machine timer (`mtimecmp`, enabled in the CLIC and in `mie`) ends the `wfi`, which resumes on a pending enabled
/// interrupt whatever `mstatus.MIE` says (RISC-V privileged spec; `clock::set_regulator_mode` waits for the PMU the same
/// way, confirmed on the keyboard). `wake` is another interrupt that may end the sleep, enabled in the CLIC only for the
/// time of the `wfi` (the CLIC enable alone wakes it, as the PMU's interrupt does in `clock::set_regulator_mode`). The
/// caller clears its pending bit (`clic_clear_pending`) and then checks the device's own status before calling, so an
/// old request cannot end the sleep at once and a new one cannot be missed. Another enabled interrupt, or a spurious
/// wake-up, ends it early as well: callers check the time themselves. Leaves `mtimecmp` at its maximum and the timer
/// interrupt disabled.
#[inline(never)]
pub fn sleep_until(at: u64, wake: [Option<usize>; 2]) {
    sleep_until_hw(at.saturating_sub(mtime_adj()), wake);
}

/// `sleep_until` for a time of the CLINT's own `mtime` (`mtime_hw`), for `clock::slow_sleep`.
#[inline(never)]
pub fn sleep_until_hw(at: u64, wake: [Option<usize>; 2]) {
    set_mtimecmp_hw(at);
    // SAFETY: CLIC enable and pending bytes of interrupts below 64 and `mie`; with `mstatus.MIE` = 0 nothing traps.
    unsafe {
        clic_ie(IRQ_MTIMER).write_volatile(clic_ie(IRQ_MTIMER).read_volatile() | 1);
        if let Some(irq) = wake[0] {
            clic_ie(irq).write_volatile(clic_ie(irq).read_volatile() | 1);
        }
        if let Some(irq) = wake[1] {
            clic_ie(irq).write_volatile(clic_ie(irq).read_volatile() | 1);
        }
        asm!("csrs mie, {}", in(reg) MIE_MTIE);
        // Past `at` already: the interrupt is pending, and `wfi` would return at once anyway.
        if mtime_hw() < at {
            asm!("wfi");
        }
        asm!("csrc mie, {}", in(reg) MIE_MTIE);
        if let Some(irq) = wake[1] {
            clic_ie(irq).write_volatile(clic_ie(irq).read_volatile() & !1);
        }
        if let Some(irq) = wake[0] {
            clic_ie(irq).write_volatile(clic_ie(irq).read_volatile() & !1);
        }
        clic_ie(IRQ_MTIMER).write_volatile(clic_ie(IRQ_MTIMER).read_volatile() & !1);
    }
    set_mtimecmp_hw(u64::MAX);
    // The timer interrupt is level-triggered (pending while `mtime` ≥ `mtimecmp`), so this is a no-op; should the
    // CLIC latch it, the next sleep would end at once.
    // SAFETY: CLIC pending byte of the timer interrupt.
    unsafe { ((CLIC_IP + 4 * IRQ_MTIMER) as *mut u8).write_volatile(0) };
}

/// Clear an interrupt's pending bit in the CLIC (it stays set after a `wfi` that it ended, as no trap acknowledged it).
pub fn clic_clear_pending(irq: usize) {
    // SAFETY: CLIC pending byte of an interrupt below 64.
    unsafe { ((CLIC_IP + 4 * irq) as *mut u8).write_volatile(0) };
}

pub fn mcycle() -> u32 {
    let now: u32;
    // SAFETY: reading a counter CSR.
    unsafe { asm!("csrr {}, mcycle", out(reg) now) };
    now
}

/// Busy-wait using the cycle counter (no timer set-up needed).
pub fn delay_cycles(n: u32) {
    let start = mcycle();
    while mcycle().wrapping_sub(start) < n {}
}

/// Busy-wait for up to about 20 ms (longer waits would overflow the cycle count at 240 MHz).
pub fn delay_us(us: u32) {
    delay_cycles(sysclk_hz() / 1_000_000 * us);
}

pub fn delay_ms(ms: u32) {
    for _ in 0..ms {
        delay_us(1000);
    }
}

/// `mtime` ticks per microsecond, rounded to the nearest MHz so 1-cycle calibration jitter at 160 MHz cannot shift the
/// divisor between 159 and 160.
pub fn ticks_per_us() -> u64 {
    ((mtime_hz() as u64 + 500_000) / 1_000_000).max(1)
}

/// Measure `mtime` against the cycle counter over about 10 ms without changing `MTIME_HZ`. Returns
/// `(mtime ticks, cycles, measured Hz)`.
pub fn measure_mtime() -> (u32, u32, u32) {
    let cycles = sysclk_hz() / 100;
    let (t0, c0) = (mtime(), mcycle());
    delay_cycles(cycles);
    let (t1, c1) = (mtime(), mcycle());
    let (dt, dc) = ((t1 - t0) as u32, c1.wrapping_sub(c0));
    let hz = if dt != 0 && dc != 0 { (sysclk_hz() as u64 * dt as u64 / dc as u64) as u32 } else { mtime_hz() };
    (dt, dc, hz)
}

/// Measure `mtime` against the cycle counter over about 10 ms and store the result (boot-time only, so
/// `embassy_time::Instant::now()` stays monotonic). Returns `(mtime ticks, cycles)`.
pub fn calibrate_mtime() -> (u32, u32) {
    let (dt, dc, hz) = measure_mtime();
    if dt != 0 && dc != 0 {
        MTIME_HZ.store(hz, Ordering::Relaxed);
    }
    (dt, dc)
}

/// Earliest pending `embassy-time` deadline (1 MHz µs ticks, or `u64::MAX` for none) seen during this pass.
static NEXT_EMBASSY_WAKE: Mutex<Cell<u64>> = Mutex::new(Cell::new(u64::MAX));

/// Consume and return the earliest `embassy-time` wake deadline scheduled since the previous call, converted to
/// `mtime` ticks (`u64::MAX` if none).
pub fn take_embassy_wake() -> u64 {
    let at = critical_section::with(|cs| NEXT_EMBASSY_WAKE.borrow(cs).replace(u64::MAX));
    if at == u64::MAX {
        u64::MAX
    } else {
        at.saturating_mul(ticks_per_us())
    }
}

/// Time driver for `embassy-time` (1 MHz ticks). Everything runs in a busy-polling loop, so a wake-up request is
/// answered by waking at once; the task polls again and checks the time itself.
struct BusyTimeDriver;

impl embassy_time_driver::Driver for BusyTimeDriver {
    fn now(&self) -> u64 {
        mtime() / ticks_per_us()
    }

    fn schedule_wake(&self, at: u64, waker: &Waker) {
        critical_section::with(|cs| {
            let cell = NEXT_EMBASSY_WAKE.borrow(cs);
            cell.set(cell.get().min(at));
        });
        waker.wake_by_ref();
    }
}

embassy_time_driver::time_driver_impl!(static DRIVER: BusyTimeDriver = BusyTimeDriver);
