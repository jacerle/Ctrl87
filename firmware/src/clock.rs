//! Milestone M1b: the vendor's switch from the 24 MHz crystal to 160 MHz (docs/hardware.md, "Clock frequencies and
//! the start-up sequence"). Translated from the vendor functions named in the comments; deviations are marked.
//!
//! Order, as in `0x300024C2` when the clock goes up: core voltage first (`0x3000742E`), then the PLL and the clock
//! selectors (`0x300040F4`).

use core::fmt::Write;

use crate::console::Line;
use crate::flash;
use crate::rt::{self, IRQ_MTIMER, clic_ie, clic_ip};
use crate::soc::{self, AON_BASE, CLOCK_BASE, SYS_BASE, modify, read, wait_until, write};

const PLL: usize = CLOCK_BASE + 0x14;
const SYS_DIV: usize = CLOCK_BASE + 0x1C;
/// Interrupt raised by the PMU when a regulator mode change is done (the vendor waits for it with `wfi`).
const IRQ_PMU: usize = 11;

/// One clock ID: register offset and descriptor flags (bits 31:20 of the vendor's table at `0x2000D5C4`).
#[derive(Clone, Copy)]
struct Id {
    id: u8,
    flags: u8,
    offset: u16,
}

const ID_CPU: Id = Id { id: 0x00, flags: 0x7B, offset: 0x0C };
/// The SPI flash controller's input clock (`flash::set_input_clock`).
const ID_6: Id = Id { id: 0x06, flags: 0x5F, offset: 0x80 };
const ID_7: Id = Id { id: 0x07, flags: 0x5F, offset: 0x84 };

/// The SAR ADC (docs/hardware.md, "Battery voltage ADC").
const ID_SAR: Id = Id { id: 0x19, flags: 0x3F, offset: 0xF4 };
/// The key-scan block `kscan` (docs/hardware.md, "The kscan controller"). For this ID bit 0 = 1 is the 24 MHz crystal and
/// bit 0 = 0 a low-power clock of about 65 kHz; the vendor's `0x30003842(0x17, 0)` sets bit 0.
const ID_KSCAN: Id = Id { id: 0x17, flags: 0x7F, offset: 0xE8 };
/// The IODMA block of the LEDs (`led.rs`).
const ID_IODMA: Id = Id { id: 0x16, flags: 0x7F, offset: 0xE4 };
/// The PWM/timer channels at `0xB0101000` (the tilt motor, `motor.rs`).
const ID_PWM: Id = Id { id: 0x0A, flags: 0x3F, offset: 0xA0 };

const F_SOURCE: u8 = 0x01;
const F_DIV8: u8 = 0x02;
const F_DIV16: u8 = 0x04;
const F_BIT28: u8 = 0x08;
const F_BIT29: u8 = 0x10;

/// The core-voltage trims from eFuse bytes 15–24, named by the PMU register they adjust (`0x3000730C`).
#[derive(Clone, Copy, Default)]
pub struct Trims {
    t14: i32,
    t18: i32,
    t20: i32,
    t24: i32,
}

impl Trims {
    fn from_efuse(e: &[u8; 10]) -> Self {
        Self {
            t14: (e[9] >> 5) as i32 - 4,
            t18: (e[7] & 0x1F) as i32 - 0x11,
            t20: (e[0] >> 4) as i32 - 8,
            t24: (e[3] & 0x1F) as i32 - 0xE,
        }
    }
}

/// `0x300035BA`: write a 6-bit divider field (value − 1) with the two strobe bits above it pulsed before and after.
fn divider_field(addr: usize, shift: u32, div: u32) {
    let s1 = 1 << (shift + 7);
    modify(addr, |v| v & !s1);
    modify(addr, |v| v | s1);
    modify(addr, |v| v & !(0x3F << shift));
    modify(addr, |v| v | div.saturating_sub(1) << shift);
    let s2 = 1 << (shift + 6);
    modify(addr, |v| v & !s2);
    modify(addr, |v| v | s2);
}

/// `0x30003A4E(id, div)`, only the branch for a clock that still runs from the crystal (bit 0 clear).
fn set_divider_on_crystal(c: Id, div: u32) {
    let r = CLOCK_BASE + c.offset as usize;
    if c.id == 0x00 || c.id == 0x1C {
        divider_field(r, 8, div);
    }
    if c.flags & F_DIV16 == 0 {
        return;
    }
    let gate29 = c.flags & F_BIT29 != 0 && read(r) & 1 << 29 != 0;
    if !gate29 {
        modify(r, |v| v | 1 << 29);
    }
    divider_field(r, 16, div);
    if c.flags & F_DIV8 != 0 {
        divider_field(r, 8, 0);
    }
    if !gate29 {
        modify(r, |v| v & !(1 << 29));
    }
}

/// `0x30003A4E(id, div)`, the branch for a clock whose bit 0 is set (`0x13003B44`), only as far as clock ID 0x17 needs
/// it: an ID with both divider fields and `div` at most 64. Gate bit 28 on while the fields change (unless it is on),
/// the divider into bits 13:8 and ÷1 (field 0) into bits 21:16, then bit 28 back off if it was off.
fn set_divider_bit0_set(c: Id, div: u32) {
    debug_assert!(c.flags & (F_DIV8 | F_DIV16) == F_DIV8 | F_DIV16 && div <= 64);
    let r = CLOCK_BASE + c.offset as usize;
    let gate28 = c.flags & F_BIT28 != 0 && read(r) & 1 << 28 != 0;
    if !gate28 {
        modify(r, |v| v | 1 << 28);
    }
    divider_field(r, 8, div);
    divider_field(r, 16, 0);
    if !gate28 {
        modify(r, |v| v & !(1 << 28));
    }
}

/// `0x30003842(id, src)`: switch the source glitch-free. Both gates on, switch, then keep only the gate of the new
/// source (or none, if the clock was gated off). `pll` is the new bit 0 (1 = the PLL for most IDs; see `ID_KSCAN`).
fn select_source(c: Id, pll: bool) {
    let r = CLOCK_BASE + c.offset as usize;
    if c.flags & F_SOURCE == 0 || (read(r) & 1 != 0) == pll {
        return;
    }
    let v = read(r);
    let mut was_on = c.flags & F_BIT28 != 0 && v & 1 << 28 != 0;
    if !was_on {
        was_on = c.flags & F_BIT29 != 0 && v & 1 << 29 != 0;
    }
    modify(r, |v| v | 1 << 28);
    modify(r, |v| v | 1 << 29);
    modify(r, |v| v & !1 | pll as u32);
    if c.id == 0x00 {
        // `0x30003610`
        modify(CLOCK_BASE + 0x08, |v| v | 0x100);
        rt::delay_cycles(64);
    }
    if c.id == 0x17 {
        // `0x1300399E`: a settle wait, 500 passes of a 4-instruction loop, times the PLL over 24 MHz while the CPU runs
        // from the PLL (the vendor divides the PLL by this ID's bits 13:8 + 1, still 0 at this point). The same in
        // cycles, from the CPU clock (inference: at 160 MHz both give 6).
        rt::delay_cycles(4 * 500 * (rt::sysclk_hz() / 24_000_000).max(1));
    }
    if was_on {
        modify(r, |v| v & !(1 << if pll { 29 } else { 28 }));
    } else {
        modify(r, |v| v & !(1 << 28));
        modify(r, |v| v & !(1 << 29));
    }
}

/// The SAR ADC's clock as the vendor's battery code sets it (`0x1301AC96`): `0x30003842(0x19, 0)` (the crystal),
/// `0x30003A4E(0x19, 2)` (÷2, so 12 MHz; inference) and `0x30003CCE(0x19, 1)`.
pub fn sar_clock_on() {
    select_source(ID_SAR, false);
    set_divider_on_crystal(ID_SAR, 2);
    soc::clock_on(soc::CLK_SAR);
}

/// The `kscan` clock as the vendor's set-up does it (`0x13032176`): `0x30003842(0x17, 0)` (bit 0 set: the 24 MHz
/// crystal), `0x30003A4E(0x17, 3)` (÷3: 8 MHz, the 8 000 000 in the vendor's driver state) and `0x30003CCE(0x17, 1)`.
pub fn kscan_clock_on() {
    select_source(ID_KSCAN, true);
    set_divider_bit0_set(ID_KSCAN, 3);
    soc::clock_on(soc::CLK_KSCAN);
}

/// The IODMA clock as the vendor's LED set-up does it (`0x13028C02`): `0x30003842(0x16, 0)` (the 24 MHz crystal) and
/// `0x30003CCE(0x16, 1)`; no divider is set, so it runs at 24 MHz (the vendor reads the rate back for its delay).
pub fn iodma_clock_on() {
    select_source(ID_IODMA, false);
    soc::clock_on(soc::CLK_IODMA);
}

/// The PWM channels' input clock (ID `0x0A`) at 24 MHz: the crystal, ÷1. fw 1.13 only gates it on
/// (`0x30003CCE(10, 1)` in its timer init `0x13015738`) and reads the rate back; setting source and divider makes the
/// rate `motor.rs` computes with certain.
pub fn pwm_clock_on() {
    select_source(ID_PWM, false);
    set_divider_on_crystal(ID_PWM, 1);
    soc::clock_on(soc::CLK_PWM);
}

/// The bus clock (clock IDs 0x28/0x29) in MHz, as `0x30003F54(0x29)` computes it: the CPU clock divided by the field in
/// bits 13:8 of `+0x10` plus one (the early init's divider 2, so 80 MHz at 160 MHz).
pub fn bus_mhz() -> u32 {
    rt::sysclk_hz() / (((read(CLOCK_BASE + 0x10) >> 8) & 0x3F) + 1) / 1_000_000
}

// The routine that writes the regulator mode and sleeps until the PMU is done (vendor `0x100021E0`). Like the
// vendor, it runs from the `0x1000` instruction view of SRAM; it is position-independent.
core::arch::global_asm!(
    r#"
    .section .text.pmu_wfi, "ax"
    .balign 4
    .global c87_pmu_wfi
c87_pmu_wfi:
    sw a1, 0(a0)
    wfi
    fence
    fence
    .word 0x0100000b
    fence
    fence
    fence
    fence
    .word 0x0030000b
    fence
    fence
    ret
"#
);

unsafe extern "C" {
    fn c87_pmu_wfi(addr: usize, value: u32);
}

/// `0x3000728E`: change the regulator mode in `0xB07100B8` and wait in `wfi` with only the PMU interrupt enabled.
/// Deviation: if `mtime` runs, the machine timer is enabled as well, 50 ms ahead, so a missing PMU interrupt cannot
/// hang the firmware. Interrupts stay globally off (`mstatus.MIE` = 0); `wfi` wakes on a pending enabled interrupt.
/// Returns `None` if the mode is set already, else the PMU interrupt's pending bit before and after and the cycles
/// spent in the `wfi`.
#[unsafe(link_section = ".sram.text.clock")]
fn regulator_mode(value: u32) -> Option<(u8, u8, u32)> {
    let reg = AON_BASE + 0xB8;
    if read(reg) & 0xFFFF == value {
        return None;
    }
    let mut saved = [0u8; 64];
    for (irq, s) in saved.iter_mut().enumerate() {
        // SAFETY: CLIC enable bytes of interrupts 0–63.
        unsafe {
            *s = clic_ie(irq).read_volatile();
            clic_ie(irq).write_volatile(*s & !1);
        }
    }
    let active_hz = if read(CLOCK_BASE + ID_CPU.offset as usize) & 1 != 0 {
        rt::mtime_hz()
    } else {
        rt::mtime_hz().min(24_000_000)
    };
    let use_timer = active_hz >= 1_000 && {
        let t = rt::mtime_hw();
        rt::delay_cycles(1000);
        rt::mtime_hw() != t
    };
    if use_timer {
        rt::set_mtimecmp_hw(rt::mtime_hw() + (active_hz / 20) as u64);
    }
    let ip_before = clic_ip(IRQ_PMU);
    let t0 = rt::mcycle();
    // SAFETY: CLIC enable bytes, `mie.MTIE` (with `mstatus.MIE` = 0 nothing traps), and the position-independent
    // routine mapped at the 0x1000 view.
    unsafe {
        clic_ie(IRQ_PMU).write_volatile(clic_ie(IRQ_PMU).read_volatile() | 1);
        if use_timer {
            clic_ie(IRQ_MTIMER).write_volatile(clic_ie(IRQ_MTIMER).read_volatile() | 1);
            core::arch::asm!("csrs mie, {}", in(reg) 1usize << 7);
        }
        let f: extern "C" fn(usize, u32) = core::mem::transmute(c87_pmu_wfi as *const () as usize - 0x2000_0000);
        f(reg, value | 0x1_0000);
        if use_timer {
            core::arch::asm!("csrc mie, {}", in(reg) 1usize << 7);
        }
        clic_ie(IRQ_PMU).write_volatile(clic_ie(IRQ_PMU).read_volatile() & !1);
        clic_ie(IRQ_MTIMER).write_volatile(clic_ie(IRQ_MTIMER).read_volatile() & !1);
    }
    let slept = rt::mcycle().wrapping_sub(t0);
    let ip_after = clic_ip(IRQ_PMU);
    if use_timer {
        rt::set_mtimecmp_hw(u64::MAX);
        rt::clic_clear_pending(IRQ_MTIMER);
    }
    for (irq, s) in saved.iter().enumerate() {
        // SAFETY: as above.
        unsafe { clic_ie(irq).write_volatile(*s) };
    }
    Some((ip_before, ip_after, slept))
}

/// `0x300071B2`: the field in `0xB0700024` bits 16:12, with the handshake on `0xB0710090` and the second trim.
#[unsafe(link_section = ".sram.text.clock")]
fn set_pmu_24(level_value: u32, t: &Trims) {
    let p = (level_value as i32 + t.t24).clamp(0, 31) as u32;
    let x = read(SYS_BASE + 0x24) & 0xFFFE_0FFF | p << 12;
    let y = x & 0xF0FF_FFFF;
    if x & 0x10_0000 == 0 {
        write(SYS_BASE + 0x24, y | 0x0410_0000);
        wait_until(10_000, || read(AON_BASE + 0x90) != 0);
        write(AON_BASE + 0x90, 1);
        let q = t.t18.clamp(0, 31) as u32;
        modify(SYS_BASE + 0x18, |v| v & 0xFFFE_0FFF | q << 12);
    } else {
        write(SYS_BASE + 0x24, y | 0x0400_0000);
    }
}

/// `0x30007178`: `0xB0700020` bits 15:12 = level + trim.
#[unsafe(link_section = ".sram.text.clock")]
fn set_pmu_20(level: u32, t: &Trims) {
    let p = (level as i32 + t.t20).clamp(0, 15) as u32;
    modify(SYS_BASE + 0x20, |v| v & 0xFFFF_0FFF | p << 12);
}

/// Read the chip ID and the PMU trims from eFuse, and check the ID like `0x300040F4` does before going above 96 MHz.
/// Runs from SRAM without formatting (`switch_to_160mhz_raw`).
#[unsafe(link_section = ".sram.text.clock")]
fn check_chip_raw() -> Result<(u32, Trims), Option<u32>> {
    let mut id = [0u8; 4];
    let mut e = [0u8; 10];
    if soc::efuse_read(0, &mut id).is_err() || soc::efuse_read(15, &mut e).is_err() {
        return Err(None);
    }
    let w = u32::from_le_bytes(id);
    let lo = w & 0xFF;
    let ok = (w & 0xFFFF) >> 4 == 0x831 && (lo == 0x15 || (lo >= 0x10 && lo <= 0x13));
    if ok { Ok((w, Trims::from_efuse(&e))) } else { Err(Some(w)) }
}

/// Outcomes recorded by `switch_to_160mhz_raw` so `switch_to_160mhz` can format them from XIP.
#[derive(Default)]
struct SwitchTrace {
    refused: Option<(u16, u32)>,
    efuse_failed: bool,
    chip_id: Option<(u32, bool)>,
    pll_before: u32,
    bus_div_set: bool,
    bit0_timeout: bool,
    bit0_set: bool,
    reg_2052: Option<(u8, u8, u32, u32)>,
    reg_3043: Option<(u8, u8, u32, u32)>,
    pll_lock_failed: Option<u32>,
    id7_left: Option<u32>,
    flash_delay: Option<Result<u32, flash::Error>>,
    mtime_cal: (u32, u32),
}

#[unsafe(link_section = ".sram.rodata.clock")]
static PLL_CHECK_OFFSETS: [u16; 4] = [ID_CPU.offset, 0x80, ID_7.offset, 0xC4];

/// SRAM-only core of `switch_to_160mhz`: switches the CPU, flash controller and PMU without calling `core::fmt` or
/// touching XIP (clock ID 6 changes source here).
#[inline(never)]
#[unsafe(link_section = ".sram.text.clock")]
fn switch_to_160mhz_raw() -> (Result<(), ()>, SwitchTrace) {
    let mut trace = SwitchTrace::default();
    let pll = read(PLL);
    for &off in &PLL_CHECK_OFFSETS {
        let v = read(CLOCK_BASE + off as usize);
        if v & 1 != 0 {
            trace.refused = Some((off, v));
            return (Err(()), trace);
        }
    }
    let (chip_id, t) = match check_chip_raw() {
        Ok(ok) => ok,
        Err(None) => {
            trace.efuse_failed = true;
            return (Err(()), trace);
        }
        Err(Some(w)) => {
            trace.chip_id = Some((w, false));
            return (Err(()), trace);
        }
    };
    trace.chip_id = Some((chip_id, true));
    critical_section::with(|cs| TRIMS.borrow(cs).set(Some(t)));
    trace.pll_before = pll;
    modify(PLL, |v| v | 1 << 27);

    // The early init (`0x30002604`): bus divider 2 for clock IDs 0x28/0x29 (`0x30003640`), and the clock-source
    // switch in `+0x08` (`0x30003658(1)`), if not already done.
    if (read(CLOCK_BASE + 0x10) >> 8) & 0x3F != 1 {
        divider_field(CLOCK_BASE + 0x10, 8, 2);
        trace.bus_div_set = true;
    }
    if read(CLOCK_BASE + 0x08) & 1 == 0 {
        if !wait_until(10_000, || read(CLOCK_BASE + 0x08) & 4 != 0) {
            trace.bit0_timeout = true;
            return (Err(()), trace);
        }
        modify(CLOCK_BASE + 0x08, |v| v & !1 | 1);
        modify(CLOCK_BASE + 0x08, |v| v | 0x100);
        rt::delay_cycles(64);
        trace.bit0_set = true;
    }

    // PMU init (`0x3000730C`): level 6 with the trims, then `+0x14` bits 14:12.
    set_pmu_24(0x0C, &t);
    set_pmu_20(6, &t);
    trace.reg_2052 = regulator_mode(0x2052).map(|(a, b, c)| (a, b, c, read(AON_BASE + 0xB8)));
    let v14 = (t.t14 + 2).clamp(0, 7) as u32;
    modify(SYS_BASE + 0x14, |v| v & 0xFFFF_8FFF | v14 << 12);
    // Level 8 (`0x3000742E`, raising: `+0x24`, `+0x20`, then the regulator mode).
    set_pmu_24(0x0C, &t);
    set_pmu_20(8, &t);
    trace.reg_3043 = regulator_mode(0x3043).map(|(a, b, c)| (a, b, c, read(AON_BASE + 0xB8)));

    // PLL (`0x30003698`): N 20, M 1, P1 3, P2 1 = 24 MHz × 20 / 3.
    modify(PLL, |v| v | 1 << 26);
    modify(PLL, |v| v & !(1 << 27));
    modify(PLL, |v| v & 0xFC0F_FFFF | 1 << 20);
    modify(PLL, |v| v & 0xFFFF_F000 | 20);
    modify(PLL, |v| v & 0xFFFF_8FFF | 3 << 12);
    modify(PLL, |v| v & 0xFFF8_FFFF | 1 << 16);
    if !wait_until(10_000, || read(PLL) & 1 << 31 != 0) {
        modify(PLL, |v| v | 1 << 27);
        trace.pll_lock_failed = Some(read(PLL));
        return (Err(()), trace);
    }
    modify(PLL, |v| v & !(1 << 26));
    modify(SYS_DIV, |v| v & !(1 << 28) | 1 << 28);

    // `0x300037E0(1)`, then the CPU clock and clock ID 7 (`0x300040F4`, the branch for 97–160 MHz).
    divider_field(SYS_DIV, 8, 1);
    set_divider_on_crystal(ID_CPU, 1);
    select_source(ID_CPU, true);
    rt::set_sysclk_hz(160_000_000);
    let id7 = read(CLOCK_BASE + ID_7.offset as usize);
    if id7 & 0xF000_0000 == 0 {
        set_divider_on_crystal(ID_7, 1);
        select_source(ID_7, true);
    } else {
        trace.id7_left = Some(id7);
    }
    // Clock ID 6, as `0x300040F4` does it after ID 0 (the vendor switches ID 7 after it; the order of the two does not
    // matter here, ID 7 was handled above), gated on as `0x30003430` does (it is on already: the bootloader reads the
    // flash through it), then the controller's timing (`0x30003430`).
    trace.flash_delay = Some(flash::set_input_clock(160, || {
        set_divider_on_crystal(ID_6, 1);
        select_source(ID_6, true);
        soc::clock_on(soc::CLK_FLASH);
    }));
    trace.mtime_cal = rt::calibrate_mtime();
    (Ok(()), trace)
}

fn write_reg_mode(value: u32, r: Option<(u8, u8, u32, u32)>, log: &mut Line) {
    match r {
        None => {
            let _ = write!(log, " b8 already {value:#06x};");
        }
        Some((ip_before, ip_after, slept, now)) => {
            let _ = write!(log, " b8 {value:#06x}: ip11 {ip_before}->{ip_after}, {slept} cycles, now {now:#x};");
        }
    }
}

/// Switch the CPU to 160 MHz like the vendor. Refuses (and changes nothing) unless the eFuse chip ID allows it and the
/// CPU, flash (ID 6), ID 7 and USB clocks all run from the crystal.
///
/// The PLL is found running when our firmware starts (2026-11-13: `0xD0411055`, left by the mask ROM or the
/// bootloader). The vendor's early init switches it off first thing (`0x30002604`), and so do we.
///
/// Deviation from the vendor: clock ID 7 is only switched if it is gated off, which is the state the vendor's early init
/// leaves it in. Clock ID 6 (the flash controller) goes to the PLL as in the vendor's `0x300040F4`, with the
/// controller disabled and its sample delay set for 160 MHz at once (`flash::set_input_clock`, the vendor's
/// `0x30003430`), so SCLK goes from 12 to 80 MHz. The switching itself runs from SRAM (`switch_to_160mhz_raw`, checked
/// by `tools/check-xip.py`); formatting runs afterwards from XIP.
#[inline(never)]
pub fn switch_to_160mhz(log: &mut Line) -> Result<(), ()> {
    let (res, t) = switch_to_160mhz_raw();
    if let Some((off, v)) = t.refused {
        let _ = write!(log, " refused: clock register +{off:#x} = {v:#x} runs from the PLL");
        return res;
    }
    if t.efuse_failed {
        let _ = write!(log, " efuse read failed");
        return res;
    }
    if let Some((w, ok)) = t.chip_id {
        let _ = write!(log, " chip id {w:#010x}{};", if ok { "" } else { " (not allowed above 96 MHz)" });
        if !ok {
            return res;
        }
    }
    let _ = write!(log, " PLL was {:#x}, now off;", t.pll_before);
    if t.bus_div_set {
        let _ = write!(log, " bus div 2;");
    }
    if t.bit0_timeout {
        let _ = write!(log, " +08 not ready");
        return res;
    }
    if t.bit0_set {
        let _ = write!(log, " +08 bit0 set;");
    }
    write_reg_mode(0x2052, t.reg_2052, log);
    write_reg_mode(0x3043, t.reg_3043, log);
    if let Some(pll) = t.pll_lock_failed {
        let _ = write!(log, " PLL did not lock ({pll:#x}); PLL off again");
        return res;
    }
    if let Some(id7) = t.id7_left {
        let _ = write!(log, " id7 left alone ({id7:#x});");
    }
    if let Some(flash) = t.flash_delay {
        match flash {
            Ok(delay) => {
                let _ = write!(log, " flash clock 160 MHz, rx delay {delay:#x};");
            }
            Err(e) => {
                let _ = write!(log, " flash clock left on the crystal ({e});");
            }
        }
    }
    let (dt, dc) = t.mtime_cal;
    let _ = write!(log, " 160 MHz; mtime {dt} per {dc} cycles");
    res
}

/// The PMU trims, kept by `switch_to_160mhz` for `slow_sleep`'s voltage changes.
static TRIMS: critical_section::Mutex<core::cell::Cell<Option<Trims>>> =
    critical_section::Mutex::new(core::cell::Cell::new(None));

/// How far `slow_sleep` goes, each step including the ones before.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Slow {
    /// The CPU on the 24 MHz crystal; the PLL keeps running.
    Crystal,
    /// Also the PLL off (power-down bit 27), relocked after the `wfi`.
    PllOff,
    /// Also the core voltage at level 6, as the vendor sets it for 24 MHz (`0x3000730C`), and back to level 8 before the
    /// PLL starts again.
    Voltage,
}

/// What one `slow_sleep` measured.
#[derive(Clone, Copy)]
pub struct SlowSleep {
    /// Ticks of the CLINT's own `mtime` from the switch to the crystal to the switch back.
    pub hw_ticks: u64,
    /// `mcycle` over the same stretch.
    pub cycles: u32,
    /// Cycles (at 24 MHz) from the PLL's restart to its lock; 0 with `Slow::Crystal`.
    pub lock_cycles: u32,
    /// Cycles (at 24 MHz) of the voltage change down and up; 0 unless `Slow::Voltage` was used.
    pub volt_down_cycles: u32,
    pub volt_up_cycles: u32,
}

/// With `Slow::Voltage`, `slow_sleep` wakes this long (µs) before its time, so the voltage change up (measured up to
/// about 350 µs for both changes together, 2026-11-25) and the PLL's relock are done by then, and sleeps the rest at
/// 160 MHz. Shorter sleeps than twice this go without the voltage change.
pub const VOLT_MARGIN_US: u64 = 400;

/// Sleep like `rt::sleep_until`, with the CPU on the 24 MHz crystal instead of the 160 MHz PLL (and, by `how`, the PLL
/// off and the core voltage lowered), then back to 160 MHz. `mtime` counts the CPU clock (inference: the vendor treats
/// its rate as the system clock, and at 160 MHz it equals `mcycle`), so the wake-up time is scaled to the crystal and
/// `mtime` is adjusted afterwards for the ticks it missed (`rt::mtime_adjust`). Returns `None`, doing nothing, unless the
/// CPU runs from the PLL at 160 MHz.
///
/// The flash controller (ID 6) and ID 7 stay on the PLL: with the PLL off they have no clock, so nothing may read the
/// XIP window until it runs again. This runs from SRAM (`tools/check-xip.py`). A PLL that never locks again is waited
/// for until the watchdog resets the chip.
#[inline(never)]
#[unsafe(link_section = ".sram.text.clock")]
pub fn slow_sleep(at: u64, wake: [Option<usize>; 2], how: Slow) -> Option<SlowSleep> {
    const FAST: u64 = 160_000_000;
    const XTAL: u64 = 24_000_000;
    if rt::sysclk_hz() as u64 != FAST || read(CLOCK_BASE + ID_CPU.offset as usize) & 1 == 0 {
        return None;
    }
    let trims = critical_section::with(|cs| TRIMS.borrow(cs).get());
    let left = at.saturating_sub(rt::mtime());
    let margin = VOLT_MARGIN_US * FAST / 1_000_000;
    let how = match how {
        Slow::Voltage if trims.is_none() || left < 2 * margin => Slow::PllOff,
        h => h,
    };
    let early = if how == Slow::Voltage { margin } else { 0 };
    select_source(ID_CPU, false);
    let (a, c0) = (rt::mtime_hw(), rt::mcycle());
    if how != Slow::Crystal {
        modify(PLL, |v| v | 1 << 27);
    }
    let mut volt_down_cycles = 0;
    if let (Slow::Voltage, Some(t)) = (how, trims) {
        let v0 = rt::mcycle();
        set_pmu_20(6, &t);
        regulator_mode(0x2052);
        volt_down_cycles = rt::mcycle().wrapping_sub(v0);
    }
    let target = a + (left - early) * XTAL / FAST;
    rt::sleep_until_hw(target, wake);
    // Woken by its time rather than by `wake` or another interrupt: then sleep the margin's rest below.
    let timer_woke = rt::mtime_hw() >= target;
    let mut volt_up_cycles = 0;
    if let (Slow::Voltage, Some(t)) = (how, trims) {
        let v0 = rt::mcycle();
        set_pmu_20(8, &t);
        regulator_mode(0x3043);
        volt_up_cycles = rt::mcycle().wrapping_sub(v0);
    }
    let mut lock_cycles = 0;
    if how != Slow::Crystal {
        // As in `switch_to_160mhz`, with N, M and the dividers still set.
        let l0 = rt::mcycle();
        modify(PLL, |v| v | 1 << 26);
        modify(PLL, |v| v & !(1 << 27));
        while read(PLL) & 1 << 31 == 0 {}
        modify(PLL, |v| v & !(1 << 26));
        lock_cycles = rt::mcycle().wrapping_sub(l0);
    }
    let (b, c1) = (rt::mtime_hw(), rt::mcycle());
    select_source(ID_CPU, true);
    let hw_ticks = b - a;
    rt::mtime_adjust(hw_ticks * (FAST - XTAL) / XTAL);
    if early != 0 && timer_woke {
        rt::sleep_until(at, wake);
    }
    Some(SlowSleep { hw_ticks, cycles: c1.wrapping_sub(c0), lock_cycles, volt_down_cycles, volt_up_cycles })
}
