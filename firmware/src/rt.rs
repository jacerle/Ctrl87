//! Start-up code and the small runtime pieces that a bare-metal Rust program needs: entry, `.bss` zeroing, trap
//! handler (with fault-tolerant probing for the console's memory reads), a stack watermark, critical sections, clock
//! bookkeeping, an `embassy-time` driver and a panic handler.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::Waker;

// The bootloader jumps to the payload start (0x10002040, the instruction view of SRAM). Invalidate the instruction
// cache like the vendor reset code does (`th.icache.iall`), then continue in the 0x3000 view the code is linked for.
// `_start` uses PC-relative addressing, which is only right once we run at the linked address.
//
// The trap handler only recovers from synchronous exceptions raised while `PROBE_ARMED` is set (a load in
// `probe_read`, always a 4-byte instruction): it records the fault and skips the load. Anything else halts.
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
    addi sp, sp, -16
    sw t0, 0(sp)
    sw t1, 4(sp)
    csrr t0, mcause
    bltz t0, 9f
    la t0, PROBE_ARMED
    lw t1, 0(t0)
    beqz t1, 9f
    sw zero, 0(t0)
    la t0, PROBE_FAULTED
    li t1, 1
    sw t1, 0(t0)
    csrr t0, mepc
    addi t0, t0, 4
    csrw mepc, t0
    lw t0, 0(sp)
    lw t1, 4(sp)
    addi sp, sp, 16
    mret
9:  j 9b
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

/// `mtime` of the CLINT.
pub fn mtime() -> u64 {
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

/// Measure `mtime` against the cycle counter over about 10 ms and store the result. Returns (mtime ticks, cycles).
pub fn calibrate_mtime() -> (u32, u32) {
    let cycles = sysclk_hz() / 100;
    let (t0, c0) = (mtime(), mcycle());
    delay_cycles(cycles);
    let (t1, c1) = (mtime(), mcycle());
    let (dt, dc) = ((t1 - t0) as u32, c1.wrapping_sub(c0));
    if dt != 0 && dc != 0 {
        MTIME_HZ.store((sysclk_hz() as u64 * dt as u64 / dc as u64) as u32, Ordering::Relaxed);
    }
    (dt, dc)
}

/// Time driver for `embassy-time` (1 MHz ticks). Everything runs in a busy-polling loop, so a wake-up request is
/// answered by waking at once; the task polls again and checks the time itself.
struct BusyTimeDriver;

impl embassy_time_driver::Driver for BusyTimeDriver {
    fn now(&self) -> u64 {
        mtime() / (mtime_hz() / 1_000_000).max(1) as u64
    }

    fn schedule_wake(&self, _at: u64, waker: &Waker) {
        waker.wake_by_ref();
    }
}

embassy_time_driver::time_driver_impl!(static DRIVER: BusyTimeDriver = BusyTimeDriver);

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { asm!("wfi") };
    }
}
