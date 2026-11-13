//! Start-up code and the small runtime pieces that a bare-metal Rust program needs: entry, `.bss` zeroing, trap
//! handler, critical sections, an `embassy-time` driver and a panic handler.

use core::arch::{asm, global_asm};
use core::task::Waker;

// The bootloader jumps to the payload start (0x10002040, the instruction view of SRAM). Invalidate the instruction
// cache like the vendor reset code does (`th.icache.iall`), then continue in the 0x3000 view the code is linked for.
// `_start` uses PC-relative addressing, which is only right once we run at the linked address.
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
2:  call main
3:  wfi
    j 3b

    .section .text._trap, "ax"
    .balign 4
    .global _trap
_trap:
    j _trap
"#
);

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

/// `mtime` of the CLINT. The vendor firmware treats it as counting at the system clock.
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

/// Busy-wait using the cycle counter (no timer set-up needed).
pub fn delay_cycles(n: u32) {
    let start: u32;
    unsafe { asm!("csrr {}, mcycle", out(reg) start) };
    loop {
        let now: u32;
        unsafe { asm!("csrr {}, mcycle", out(reg) now) };
        if now.wrapping_sub(start) >= n {
            return;
        }
    }
}

/// Time driver for `embassy-time` (1 MHz ticks). Everything runs in a busy-polling loop, so a wake-up request is
/// answered by waking at once; the task polls again and checks the time itself.
struct BusyTimeDriver;

impl embassy_time_driver::Driver for BusyTimeDriver {
    fn now(&self) -> u64 {
        mtime() / (crate::soc::SYSCLK_HZ / 1_000_000) as u64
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
