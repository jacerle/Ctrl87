//! Code that runs from the flash XIP window (docs/firmware-plan.md, "Code in XIP").
//!
//! The image has two parts: the SRAM part, which the bootloader copies to `0x10002000`, and the XIP part at image
//! offset `XIP_IMAGE_OFFSET`, which runs in place from flash at `0x13002000` + that offset (`link.x`). Which functions
//! go there is chosen per binary in `link/<app>/xip-sections.x`; `#[link_section = ".xip.text.*"]` also puts a
//! function there. Everything that must not depend on XIP stays in SRAM: the start-up up to the Esc check, the trap
//! handler, the clock switch, and the flash commands (`flash.rs`). `tools/check-xip.py` checks the call graph.
//!
//! The XIP code is linked for bank A with the vendor's remap unit off: `early_start` checks that the window shows our
//! own image before anything runs from it.

use core::arch::asm;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};

use crate::{flash, matrix, rt, soc};

unsafe extern "C" {
    static __xip_start: u8;
    static __xip_end: u8;
}

/// The XIP part's address range.
pub fn range() -> (usize, usize) {
    (&raw const __xip_start as usize, &raw const __xip_end as usize)
}

const SRAM_HEADER: usize = 0x1000_2000;
const XIP_HEADER: usize = 0x1300_2000;
/// Header bytes compared: everything before word `0x38`, which the bootloader overwrites in the SRAM copy.
const HEADER_COMPARED: usize = 0x38;

/// Whether the XIP window at bank A shows the image we were booted from: the bootloader booted bank A, and the `ABIN`
/// header there (magic, payload length and CRC, entry, copy length, …) equals our SRAM copy of it.
pub fn image_in_window() -> bool {
    if flash::boot_bank() != Some(0x2000) {
        return false;
    }
    flash::invalidate_xip(0x2000, HEADER_COMPARED);
    (0..HEADER_COMPARED).step_by(4).all(|i| {
        // SAFETY: the SRAM copy of the header, and the same bytes through the XIP window.
        unsafe { ((SRAM_HEADER + i) as *const u32).read_volatile() == ((XIP_HEADER + i) as *const u32).read_volatile() }
    })
}

/// The first steps of `main`, all from SRAM: safe pin states, matrix set-up, the Esc check (reboot into the ROM USB
/// loader), and the XIP check. If the window does not show our image (booted from bank B, or a remap left active),
/// nothing in XIP may run, so the firmware reboots into the loader too.
#[inline(never)]
pub fn early_start() {
    soc::safe_pins();
    matrix::init();
    matrix::loader_if_esc_held();
    let (start, end) = range();
    if end > start && !image_in_window() {
        soc::system_reset(Some(3));
    }
}

/// A future whose `poll` is a function of its own in XIP (`.xip.text.cold`), so that the inner future's state machine
/// (e.g. a console command) is not inlined into the caller's, which is polled on every pass.
pub struct Cold<F>(F);

pub fn cold<F: Future>(f: F) -> Cold<F> {
    Cold(f)
}

impl<F: Future> Future for Cold<F> {
    type Output = F::Output;

    #[inline(never)]
    #[unsafe(link_section = ".xip.text.cold")]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // SAFETY: structural pinning of the only field.
        unsafe { self.map_unchecked_mut(|c| &mut c.0) }.poll(cx)
    }
}

/// Read-only bytes in the XIP part instead of SRAM (section `.xip.rodata.bytes`): `xip_bytes!(b"...")` is a
/// `&'static [u8]`. For text that only the console prints (the help); never for anything the flash commands, the
/// start-up before `early_start` or the trap and panic paths read. The RAM probe (link-ram.x) keeps them in its
/// `.rodata`.
#[macro_export]
macro_rules! xip_bytes {
    ($bytes:expr) => {{
        const BYTES: &[u8] = $bytes;
        #[unsafe(link_section = ".xip.rodata.bytes")]
        static XIP_BYTES: [u8; BYTES.len()] = $crate::xip::array(BYTES);
        &XIP_BYTES as &'static [u8]
    }};
}

/// `bytes` as an array of its own length (for `xip_bytes!`, evaluated at compile time).
pub const fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    let mut a = [0; N];
    let mut i = 0;
    while i < N {
        a[i] = bytes[i];
        i += 1;
    }
    a
}

/// The inverse of `Cold`: a future whose `poll` is a function of its own in SRAM (`.sram.text.hot`, which no XIP pattern
/// matches), so that a hot state machine (the USB session, polled on every pass) is inlined there and not into a
/// caller in XIP.
pub struct Hot<F>(F);

pub fn hot<F: Future>(f: F) -> Hot<F> {
    Hot(f)
}

impl<F: Future> Future for Hot<F> {
    type Output = F::Output;

    #[inline(never)]
    #[unsafe(link_section = ".sram.text.hot")]
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // SAFETY: structural pinning of the only field.
        unsafe { self.map_unchecked_mut(|c| &mut c.0) }.poll(cx)
    }
}

/// 1 KiB of straight-line code: 32 cache lines.
macro_rules! probe_body {
    () => {
        // SAFETY: no-ops.
        unsafe { asm!(".option push", ".option norvc", ".rept 256", "nop", ".endr", ".option pop") }
    };
}

#[inline(never)]
#[unsafe(link_section = ".xip.text.probe")]
fn probe_xip() {
    probe_body!();
}

#[inline(never)]
fn probe_sram() {
    probe_body!();
}

fn icache_invalidate() {
    // SAFETY: `th.icache.iall`, framed by fences like the vendor's reset code.
    unsafe { asm!("fence", "fence", ".word 0x0100000b", "fence", "fence", "fence.i") };
}

fn cycles(f: impl FnOnce()) -> u32 {
    let start = rt::mcycle();
    f();
    rt::mcycle().wrapping_sub(start)
}

/// Cycles for 1 KiB of code (32 cache lines) right after an instruction-cache invalidate and again warm, from XIP and
/// from SRAM; and cycles to read 4 KiB of the image through the XIP window right after a data-cache invalidate and
/// again warm.
pub struct Bench {
    pub xip_cold: u32,
    pub xip_warm: u32,
    pub sram_cold: u32,
    pub sram_warm: u32,
    pub read_cold: u32,
    pub read_warm: u32,
}

#[inline(never)]
pub fn bench() -> Bench {
    critical_section::with(|_| {
        icache_invalidate();
        let xip_cold = cycles(probe_xip);
        let xip_warm = cycles(probe_xip);
        icache_invalidate();
        let sram_cold = cycles(probe_sram);
        let sram_warm = cycles(probe_sram);
        let read = || {
            let mut sum = 0u32;
            for i in (0..4096).step_by(4) {
                // SAFETY: the first 4 KiB of bank A (our image) through the XIP window.
                sum = sum.wrapping_add(unsafe { ((XIP_HEADER + i) as *const u32).read_volatile() });
            }
            core::hint::black_box(sum);
        };
        flash::invalidate_xip(0x2000, 4096);
        let read_cold = cycles(read);
        let read_warm = cycles(read);
        Bench { xip_cold, xip_warm, sram_cold, sram_warm, read_cold, read_warm }
    })
}
