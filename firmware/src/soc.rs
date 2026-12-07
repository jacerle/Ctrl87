//! Register access for the NationalChip Sagitta SoC, as far as found in the vendor firmware
//! (docs/hardware.md: clock controller, pinmux, pads, GPIO, eFuse, USB prelude, reset).

pub const CLOCK_BASE: usize = 0xB060_0000;
pub const SYS_BASE: usize = 0xB070_0000;
pub const AON_BASE: usize = 0xB071_0000;
const AON_TIMER: usize = 0xB072_0000;
const AON_WAKE_MUX: usize = 0xB073_0000;
const PAD_BASE: usize = 0xB073_0100;
const PINMUX_EXT: usize = 0xB090_0000;
const PINMUX_FUNC: usize = 0xB091_0000;
const SYS_PAD_CTRL: usize = 0xB070_0010;
const GPIO_BASE: usize = 0xB020_0000;
const EFUSE_BASE: usize = 0xB0C0_0000;
const USB_PHY_CFG: usize = 0xB220_000C;
const USB_WRAPPER: usize = 0xB210_0004;
pub const USB_OTG: usize = 0xB200_0000;
/// Kept across a soft reset. Bits 31:8 are free for the application (the vendor uses `0x1234` to start an RF test
/// mode); the low bits are written by the vendor's "reboot for update" path (3) and cleared by NationalChip's stage-2
/// loader after programming (0). Hypothesis: the mask ROM reads them as a boot mode (docs/hardware.md).
pub const BOOT_MODE: usize = 0xB070_0008;

fn reg(addr: usize) -> *mut u32 {
    addr as *mut u32
}

pub fn read(addr: usize) -> u32 {
    // SAFETY: only called with peripheral register addresses taken from the vendor firmware.
    unsafe { reg(addr).read_volatile() }
}

pub fn write(addr: usize, value: u32) {
    // SAFETY: as above.
    unsafe { reg(addr).write_volatile(value) }
}

pub fn modify(addr: usize, f: impl FnOnce(u32) -> u32) {
    write(addr, f(read(addr)));
}

/// Busy-wait until `done` returns true, for at most about `us` microseconds. Returns false on a timeout.
pub fn wait_until(us: u32, mut done: impl FnMut() -> bool) -> bool {
    let limit = crate::rt::sysclk_hz() / 1_000_000 * us;
    let start = crate::rt::mcycle();
    loop {
        if done() {
            return true;
        }
        if crate::rt::mcycle().wrapping_sub(start) > limit {
            return false;
        }
    }
}

/// The data cache's line size (bytes), as `flash.rs` uses it.
pub const CACHE_LINE: usize = 32;

/// A T-Head data-cache operation by physical address on every line of `[addr, addr + len)`, between fences (the
/// encoding `flash.rs` uses for `ipa`; the `rs2` field selects the operation: 9 `th.dcache.cpa`, 10 `th.dcache.ipa`,
/// 11 `th.dcache.cipa`). No MMU: the address the CPU uses is the physical one. DMA blocks (the radio's engine, `kscan`)
/// read and write SRAM past the data cache.
fn dcache<const OP: u32>(addr: usize, len: usize) {
    let start = addr & !(CACHE_LINE - 1);
    let end = addr + len;
    // SAFETY: cache maintenance by address; the callers below state what each operation may do to memory.
    unsafe {
        core::arch::asm!("fence");
        for line in (start..end).step_by(CACHE_LINE) {
            match OP {
                9 => core::arch::asm!(".insn r 0x0b, 0, 1, x0, {0}, x9", in(reg) line),
                10 => core::arch::asm!(".insn r 0x0b, 0, 1, x0, {0}, x10", in(reg) line),
                _ => core::arch::asm!(".insn r 0x0b, 0, 1, x0, {0}, x11", in(reg) line),
            }
        }
        core::arch::asm!("fence");
    }
}

/// `th.dcache.cpa`: write the dirty lines of a range back to memory, keep them (before a DMA block reads it).
pub fn dcache_clean(addr: usize, len: usize) {
    dcache::<9>(addr, len);
}

/// `th.dcache.cipa`: write the dirty lines of a range back and drop them, so the next read comes from memory.
pub fn dcache_clean_invalidate(addr: usize, len: usize) {
    dcache::<11>(addr, len);
}

/// `th.dcache.ipa`: drop the lines of a range without writing them back (after a DMA block wrote it).
///
/// # Safety
/// Every line touched (the range rounded out to whole lines) must hold only memory the CPU has not written since the
/// lines were last cleaned: what the CPU wrote there would be lost.
pub unsafe fn dcache_invalidate(addr: usize, len: usize) {
    dcache::<10>(addr, len);
}

/// A clock ID's register offset and the two descriptor bits that `0x30003CCE` copies into bits 30 and 31.
#[derive(Clone, Copy)]
pub struct Clock {
    offset: usize,
    bit30: bool,
    bit31: bool,
}

/// Clock ID 6, the SPI flash controller (descriptor `0x5F0_8006`; `clock::switch_to_160mhz` also sets its source and
/// divider).
pub const CLK_FLASH: Clock = Clock { offset: 0x80, bit30: false, bit31: true };
/// Clock ID 0x0C, eFuse reader (descriptor `0x340_A80C`).
pub const CLK_EFUSE: Clock = Clock { offset: 0xA8, bit30: true, bit31: false };
/// Clock ID 0x0D, GPIO (descriptor `0x1F0_AC0D`).
pub const CLK_GPIO: Clock = Clock { offset: 0xAC, bit30: false, bit31: false };
/// Clock ID 0x10, USB (descriptor `0x500_C410`).
pub const CLK_USB: Clock = Clock { offset: 0xC4, bit30: false, bit31: true };
/// Clock ID 0x12 (descriptor `0x200_CC12`), switched on by the vendor's pad set-up `0x13010A2C`.
pub const CLK_PAD: Clock = Clock { offset: 0xCC, bit30: true, bit31: false };
/// Clock ID 0x19, the SAR ADC (descriptor `0x3F0_F419`; `clock::sar_clock_on` also sets its source and divider).
pub const CLK_SAR: Clock = Clock { offset: 0xF4, bit30: true, bit31: false };
/// Clock ID 0x17, the key-scan block `kscan` (descriptor `0x7F0_E817`; `clock::kscan_clock_on` also sets its source
/// and divider).
pub const CLK_KSCAN: Clock = Clock { offset: 0xE8, bit30: true, bit31: true };
/// Clock ID 0x16, the IODMA block that streams the LED data (descriptor `0x7F0_E416`; `clock::iodma_clock_on` also
/// selects the crystal).
pub const CLK_IODMA: Clock = Clock { offset: 0xE4, bit30: true, bit31: true };
/// Clock ID 0x0B, the watchdog at `0xB0000000` (descriptor `0x3F0_A40B` in NationalChip's stage 2; `wdt.rs`).
pub const CLK_WDT: Clock = Clock { offset: 0xA4, bit30: true, bit31: false };
/// Clock ID 0x0A, the PWM/timer channels at `0xB0101000` (descriptor `0x3F0_A00A`; `clock::pwm_clock_on` also sets its
/// source and divider).
pub const CLK_PWM: Clock = Clock { offset: 0xA0, bit30: true, bit31: false };
/// Clock ID 0x0E, the AON sleep timer at `0xB0720000` (descriptor `0x0350_B00E`).
pub const CLK_AON_TIMER: Clock = Clock { offset: 0xB0, bit30: true, bit31: false };

/// Gate a clock on, the way the vendor's `0x30003CCE(id, 1)` does: bit 28 or 29 by the source in bit 0, then bits 30
/// and 31 from the clock's descriptor, one read-modify-write each.
pub fn clock_on(c: Clock) {
    let a = CLOCK_BASE + c.offset;
    let pll = read(a) & 1 != 0;
    modify(a, |v| v & !(1 << 28) | (pll as u32) << 28);
    modify(a, |v| v & !(1 << 29) | (!pll as u32) << 29);
    modify(a, |v| v & !(1 << 30) | (c.bit30 as u32) << 30);
    modify(a, |v| v & !(1 << 31) | (c.bit31 as u32) << 31);
}

/// Gate a clock off like `0x30003CCE(id, 0)`: bits 28–31 cleared.
pub fn clock_off(c: Clock) {
    let a = CLOCK_BASE + c.offset;
    for bit in 28..32 {
        modify(a, |v| v & !(1 << bit));
    }
}

/// Set a pin's function like the vendor's `0x1301091C`: codes below 8 are direct functions, 8 and above select
/// extended function (code - 8). Afterwards bit 8 of `0xB0700010` is set unless pins 22, 23 and 35 all have code 8.
pub fn pinmux(pin: usize, code: u32) {
    assert!(pin <= 44);
    if code < 8 {
        modify(PINMUX_FUNC + 4 * pin, |v| v & !7 | code);
    } else {
        modify(PINMUX_EXT + 4 * pin, |v| v & !0xFF | (code - 8) & 0xFF);
        modify(PINMUX_FUNC + 4 * pin, |v| v & !7 | 4);
    }
    let code_of = |p: usize| {
        let f = read(PINMUX_FUNC + 4 * p) & 7;
        if f == 4 { (read(PINMUX_EXT + 4 * p) & 0xFF) + 8 } else { f }
    };
    let all_default = code_of(22) == 8 && code_of(23) == 8 && code_of(35) == 8;
    modify(SYS_PAD_CTRL, |v| if all_default { v & !0x100 } else { v | 0x100 });
}

/// Pad pull setting, bits 9:8 of the pad register. The vendor's GPIO input modes 3 and 4 write `11` and `01`. Mode 3
/// is a pull-up (measured by the M2 diag build, 2026-11-13); mode 4 is presumably the pull-down.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Pull {
    None = 0,
    Mode3 = 3,
    Mode4 = 1,
}

/// Prepare a pad for GPIO use: clear bit 3 (the vendor's pad set-up clears it on every pad) and set the pull bits.
pub fn pad_config(pin: usize, pull: Pull) {
    modify(PAD_BASE + 4 * pin, |v| v & !0x308 | (pull as u32) << 8);
}

/// Set or clear pad bit 15 like the vendor's `0x13010AB4(pin, on)`. The `kscan` set-up clears it on the matrix lines;
/// the vendor sets it on pin 2 and, before its deeper sleep, on the rows (wake-up enable, inference).
pub fn pad_bit15(pin: usize, on: bool) {
    assert!(pin <= 44);
    modify(PAD_BASE + 4 * pin, |v| if on { v | 0x8000 } else { v & !0x8000 });
}

/// A pad register as a whole (`0xB0730100` + 4 · pin), to save and restore it.
pub fn pad_word(pin: usize) -> u32 {
    assert!(pin <= 44);
    read(PAD_BASE + 4 * pin)
}

pub fn set_pad_word(pin: usize, value: u32) {
    assert!(pin <= 44);
    write(PAD_BASE + 4 * pin, value);
}

pub fn gpio_port(pin: usize) -> (usize, u32) {
    (GPIO_BASE + (pin >> 5) * 0x1000, 1 << (pin & 31))
}

/// GPIO write-1 registers (`+0x0C` make output, `+0x10` make input, `+0x18` drive high, `+0x1C` drive low).
pub fn gpio_make_output(pin: usize) {
    let (port, bit) = gpio_port(pin);
    write(port + 0x0C, bit);
}

pub fn gpio_make_input(pin: usize) {
    let (port, bit) = gpio_port(pin);
    write(port + 0x10, bit);
}

/// A GPIO input like the vendor's `gpio_mode(pin, 2)` (no pull) or `gpio_mode(pin, 3)` (pull-up) (`0x13028B28`):
/// pin function 3, for the pull-up pad bits 9:8 set (unlike `pad_config`, bit 3 is left as it is), then input.
pub fn gpio_mode_input(pin: usize, pull_up: bool) {
    pinmux(pin, 3);
    if pull_up {
        modify(PAD_BASE + 4 * pin, |v| v | 0x300);
    }
    gpio_make_input(pin);
}

pub fn gpio_set_level(pin: usize, high: bool) {
    let (port, bit) = gpio_port(pin);
    write(port + if high { 0x18 } else { 0x1C }, bit);
}

/// Input levels of pins 0–31 and 32–44 (`+0x20` of both ports) as one 64-bit mask.
pub fn gpio_inputs() -> u64 {
    read(GPIO_BASE + 0x20) as u64 | (read(GPIO_BASE + 0x1020) as u64) << 32
}

/// Make a pin a GPIO output driving low: level first, then direction, then the pin function (3 = GPIO).
pub fn gpio_output_low(pin: usize) {
    gpio_set_level(pin, false);
    gpio_make_output(pin);
    pinmux(pin, 3);
}

#[unsafe(link_section = ".sram.rodata.soc")]
static SAFE_PINS: [u8; 6] = [40, 43, 36, 41, 4, 17];

/// Put the hardware we do not drive into its "off" state (docs/firmware-plan.md): the tilt-motor enables 40 and 43,
/// the motor's direction pins 36 and 41 (the TC118S's standby, `motor.rs`) and the LED power enables 4 and 17 as
/// outputs driving low.
pub fn safe_pins() {
    clock_on(CLK_GPIO);
    for &pin in &SAFE_PINS {
        gpio_output_low(pin as usize);
    }
}

/// Read eFuse/OTP bytes like the vendor's `0x3000B1FA`: one byte per command, with up to 17 retries per byte.
/// Only reads; the sequence is the vendor's, including the clock set-up and the timing value for a 24 MHz input.
pub fn efuse_read(offset: usize, buf: &mut [u8]) -> Result<(), ()> {
    if offset + buf.len() > 32 {
        return Err(());
    }
    let ctrl = EFUSE_BASE;
    let status = EFUSE_BASE + 0x08;
    let data = EFUSE_BASE + 0x0C;
    let timing = EFUSE_BASE + 0x10;
    clock_on(CLK_EFUSE);
    // The reader's clock is clock ID 0x0C; with bit 0 of its register clear and no divider it is the 24 MHz crystal.
    let mhz = 24;
    modify(ctrl, |v| v & !0x1000);
    modify(ctrl, |v| v | 0x1000);
    modify(timing, |v| v & !0x1FF | (mhz * 10_000 / 1_000) & 0x1FF);
    let mut result = if wait_until(10_000, || read(status) & 0x100 != 0) { Ok(()) } else { Err(()) };
    'bytes: for (i, out) in buf.iter_mut().enumerate() {
        if result.is_err() {
            break;
        }
        for _ in 0..17 {
            let idle = wait_until(10_000, || read(status) & 1 == 0);
            modify(ctrl, |v| v & !0x1F0 | (((offset + i) as u32) & 0x1F) << 4);
            modify(ctrl, |v| v | 1);
            let done = wait_until(10_000, || read(ctrl) & 1 == 0 && read(status) & 1 == 0);
            if !idle || !done {
                result = Err(());
                break 'bytes;
            }
            if read(status) & 0x10 == 0 {
                *out = read(data) as u8;
                continue 'bytes;
            }
        }
        result = Err(());
    }
    clock_off(CLK_EFUSE);
    result
}

/// The SoC-specific part of the vendor's USB start-up (`0x13010E90` and the PHY branch of `0x1301040E`), before the
/// DWC2 core reset: USB clock, D+/D- pads, PHY configuration, internal high-speed UTMI+ PHY on.
pub fn usb_prelude() {
    const GAHBCFG: usize = USB_OTG + 0x08;
    const GUSBCFG: usize = USB_OTG + 0x0C;
    const GCCFG: usize = USB_OTG + 0x38;

    usb_clock_reset();
    clock_on(CLK_USB);
    pinmux(22, 1);
    pinmux(23, 1);
    modify(USB_PHY_CFG, |v| v & !0xFF | 0x47);

    modify(GAHBCFG, |v| v & !1);
    modify(GCCFG, |v| v & !(1 << 16));
    modify(GUSBCFG, |v| v & 0xFFBD_FFBF);
    modify(GUSBCFG, |v| v & 0xFFCF_FFFF);
    modify(GUSBCFG, |v| v & !0x10);
    modify(GUSBCFG, |v| v | 0x08);
    modify(GCCFG, |v| v | 1 << 23);
    modify(USB_WRAPPER, |v| v | 3);
}

/// Clear the USB clock register (clock ID 0x10), like the vendor's early init (`0x30002604`) does before anything else.
pub fn usb_clock_reset() {
    write(CLOCK_BASE + CLK_USB.offset, 0);
}

/// Soft-disconnect from the host (DCTL.SDIS) and give it time to notice.
pub fn usb_disconnect() {
    modify(USB_OTG + 0x804, |v| v | 2);
    crate::rt::delay_ms(100);
}

/// FIFO RAM size in 32-bit words (GHWCFG3 bits 31:16), or the vendor's total use if the value looks wrong.
pub fn usb_fifo_words() -> u16 {
    let words = read(USB_OTG + 0x4C) >> 16;
    if (0x200..=0x4000).contains(&words) { words as u16 } else { 0x900 }
}

/// Reset the whole chip like the vendor firmware (`0x130273F8`): optionally write the boot-mode register, clean the
/// data cache (`th.dcache.call`), then request a reset through the T-Head CSR `0x7E1` (bits 1:0 = 2; presumably
/// MEXSTATUS.RSTMD = system reset). Before that, the crash record notes why this run ends (unless a trap or panic did
/// already), and a reset into the ROM loader (boot mode 3) stops the watchdog. Not inlined: it stays in SRAM
/// (`tools/check-xip.py`).
#[inline(never)]
#[unsafe(link_section = ".sram.text.soc")]
pub fn system_reset(boot_mode: Option<u32>) -> ! {
    // SAFETY: masks interrupts.
    unsafe { core::arch::asm!("csrci mstatus, 8") };
    crate::crash::note_reset(boot_mode == Some(3));
    if boot_mode == Some(3) {
        crate::wdt::stop_for_loader();
    }
    // SAFETY: the remaining instructions only touch the boot-mode register and CSRs.
    unsafe {
        if let Some(mode) = boot_mode {
            write(BOOT_MODE, mode);
        }
        core::arch::asm!(
            "fence", "fence", ".word 0x0010000b", "fence", "fence",
            "csrr {t}, 0x7e1", "andi {t}, {t}, -4", "ori {t}, {t}, 2", "csrw 0x7e1, {t}",
            t = out(reg) _,
        );
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Enter `AON +0x00 = 2` deep power-down with cold-boot wake (`AON +0x2C` bit 31 clear), arming GPIO pin wake
/// (`wake_lo`/`pol_lo` for pins 0–21, `wake_hi`/`pol_hi` for pins 24–44; polarity bit 1 = active-low, 0 = active-high)
/// and optionally the AON ~32 kHz sleep timer (`timer_seconds > 0`, wake source `AON +0x14 = 4`).
/// Stops the watchdog first and notes a clean reset in the crash record. Not inlined: stays in SRAM (`check-xip.py`).
#[inline(never)]
#[unsafe(link_section = ".sram.text.soc")]
pub fn deep_sleep(timer_seconds: u32, wake_lo: u32, pol_lo: u32, wake_hi: u32, pol_hi: u32) -> ! {
    let lo = wake_lo & 0x3F_FFFF;
    let hi = wake_hi & 0x1F_FFFF;
    if timer_seconds == 0 && lo == 0 && hi == 0 {
        system_reset(None);
    }
    // SAFETY: masks interrupts before power-down.
    unsafe { core::arch::asm!("csrci mstatus, 8") };
    crate::crash::note_reset(false);
    crate::wdt::stop_for_loader();

    let wake_src = if timer_seconds > 0 {
        // Configure AON sleep timer (`0xB072_0000`, fw 1.13 `0x1301A704`).
        clock_on(CLK_AON_TIMER);
        write(AON_TIMER + 0x0C, 0);
        modify(AON_TIMER + 0x0C, |v| v | 4);
        write(AON_TIMER + 0x08, 0);
        for _ in 0..2 {
            let t = read(AON_TIMER + 0x00);
            let mut spins = 0u32;
            while read(AON_TIMER + 0x00) == t && spins < 200_000 {
                modify(AON_TIMER + 0x0C, |v| v | 4);
                spins += 1;
            }
        }
        let ticks = timer_seconds.saturating_mul(32_000);
        let now = read(AON_TIMER + 0x00);
        write(AON_TIMER + 0x04, now.wrapping_add(ticks));
        modify(AON_TIMER + 0x0C, |v| v | 1);
        4
    } else {
        0
    };

    // Power-down prep (`0x1301A704` + `0x1301AA26` + `0x13026B08` + `0x1301A9B8`):
    // clear SYS +0x10 bit 8 and SYS +0x28 bit 20 (RF PA rail), set pin-wake polarities (+0x18/+0x24/+0x28)
    // BEFORE enabling AON wake mux (`0xB073_0000 + 4*pin = 1`), then set wake masks (+0x14, +0x60..+0x7C)
    // and clear warm-wake bit (AON +0x2C bit 31 = 0 -> cold boot on wake).
    modify(SYS_BASE + 0x10, |v| v & !0x100);
    modify(SYS_BASE + 0x28, |v| v & !0x10_0000);
    write(AON_BASE + 0x18, 0);
    write(AON_BASE + 0x24, pol_lo);
    write(AON_BASE + 0x28, pol_hi);
    for pin in 0..22usize {
        if lo & (1 << pin) != 0 {
            write(AON_WAKE_MUX + 4 * pin, 1);
        }
    }
    for bit in 0..21usize {
        if hi & (1 << bit) != 0 {
            write(AON_WAKE_MUX + 4 * (bit + 24), 1);
        }
    }
    let wake_src = wake_src | if (lo | hi) != 0 { 2 } else { 0 };
    write(AON_BASE + 0x10, 0x7F);
    write(AON_BASE + 0x1C, 0x3F_FFFF);
    write(AON_BASE + 0x20, 0x1F_FFFF);
    write(AON_BASE + 0x14, wake_src);
    for off in [0x60usize, 0x64, 0x70, 0x74, 0x7C] {
        write(AON_BASE + off, 0);
    }
    write(AON_BASE + 0x68, lo);
    write(AON_BASE + 0x6C, hi);
    modify(AON_BASE + 0x2C, |v| v & !0x8000_0000);

    // SAFETY: flush dcache (`th.dcache.call`), trigger AON power-down (`AON +0x00 = 2`), and wait in `wfi`.
    unsafe {
        core::arch::asm!("fence", "fence", ".word 0x0010000b", "fence", "fence");
        write(AON_BASE + 0x00, 2);
        core::arch::asm!("wfi");
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Append-only wireless mode log in the unused tail of `settings_sector()` slot 0 (`0x6F180..0x6F200`, 128 bytes;
/// untouched by `backlight` `0x000..0x110` and `C87P` `0xF20..0x1000`). Each byte is `0xF0 | mode` (`0`=2.4G, `1..=3`=BT1..BT3).
const WIRELESS_LOG_OFF: u32 = 0x180;
const WIRELESS_LOG_LEN: usize = 128;

pub fn save_wireless_mode(mode: u8) {
    let Some(sector) = crate::flash::settings_sector() else { return };
    let mut buf = [0xFFu8; WIRELESS_LOG_LEN];
    if crate::flash::read_raw(sector + WIRELESS_LOG_OFF, &mut buf).is_err() {
        return;
    }
    let tag = 0xF0 | (mode & 3);
    let idx = buf.iter().position(|&b| b == 0xFF).unwrap_or(WIRELESS_LOG_LEN);
    if idx > 0 && buf[idx - 1] == tag {
        return;
    }
    if idx < WIRELESS_LOG_LEN {
        let _ = crate::flash::program(sector + WIRELESS_LOG_OFF + idx as u32, &[tag]);
    }
}

pub fn saved_wireless_mode() -> Option<u8> {
    let sector = crate::flash::settings_sector()?;
    let mut buf = [0xFFu8; WIRELESS_LOG_LEN];
    crate::flash::read_raw(sector + WIRELESS_LOG_OFF, &mut buf).ok()?;
    let last = buf.iter().rev().copied().find(|&b| b != 0xFF)?;
    (last & 0xFC == 0xF0).then_some(last & 3)
}
