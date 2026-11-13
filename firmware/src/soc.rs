//! Register access for the NationalChip Sagitta SoC, as far as found in the vendor firmware
//! (docs/hardware.md: clock controller, pinmux, GPIO, USB prelude).

/// The system clock after reset, before any PLL set-up: the 24 MHz crystal.
pub const SYSCLK_HZ: u32 = 24_000_000;

const CLOCK_BASE: usize = 0xB060_0000;
const PINMUX_EXT: usize = 0xB090_0000;
const PINMUX_FUNC: usize = 0xB091_0000;
const SYS_PAD_CTRL: usize = 0xB070_0010;
const GPIO_BASE: usize = 0xB020_0000;
const USB_PHY_CFG: usize = 0xB220_000C;
const USB_WRAPPER: usize = 0xB210_0004;
pub const USB_OTG: usize = 0xB200_0000;

fn reg(addr: usize) -> *mut u32 {
    addr as *mut u32
}

fn modify(addr: usize, f: impl FnOnce(u32) -> u32) {
    // SAFETY: only called with peripheral register addresses taken from the vendor firmware.
    unsafe { reg(addr).write_volatile(f(reg(addr).read_volatile())) }
}

fn read(addr: usize) -> u32 {
    // SAFETY: as above.
    unsafe { reg(addr).read_volatile() }
}

/// A clock ID's register offset and the two descriptor bits that `0x30003CCE` copies into bits 30 and 31.
#[derive(Clone, Copy)]
pub struct Clock {
    offset: usize,
    bit30: bool,
    bit31: bool,
}

/// Clock ID 0x0D (descriptor `0x01F_0AC0D`).
pub const CLK_GPIO: Clock = Clock { offset: 0xAC, bit30: false, bit31: false };
/// Clock ID 0x10 (descriptor `0x050_0C410`).
pub const CLK_USB: Clock = Clock { offset: 0xC4, bit30: false, bit31: true };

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

fn gpio_port(pin: usize) -> (usize, u32) {
    (GPIO_BASE + (pin >> 5) * 0x1000, 1 << (pin & 31))
}

/// Make a pin a GPIO output driving low: level first, then direction, then the pin function (3 = GPIO).
pub fn gpio_output_low(pin: usize) {
    let (port, bit) = gpio_port(pin);
    // SAFETY: write-1 registers of the GPIO port (+0x1C drive low, +0x0C make output).
    unsafe {
        reg(port + 0x1C).write_volatile(bit);
        reg(port + 0x0C).write_volatile(bit);
    }
    pinmux(pin, 3);
}

/// Put the hardware we do not drive into the vendor firmware's "off" state (docs/firmware-plan.md):
/// tilt-motor enables 40 and 43 and the LED power enables 4 and 17 as outputs driving low.
pub fn safe_pins() {
    clock_on(CLK_GPIO);
    for pin in [40, 43, 4, 17] {
        gpio_output_low(pin);
    }
}

/// The SoC-specific part of the vendor's USB start-up (`0x13010E90` and the PHY branch of `0x1301040E`), before the
/// DWC2 core reset: USB clock, D+/D- pads, PHY configuration, internal high-speed UTMI+ PHY on.
pub fn usb_prelude() {
    const GAHBCFG: usize = USB_OTG + 0x08;
    const GUSBCFG: usize = USB_OTG + 0x0C;
    const GCCFG: usize = USB_OTG + 0x38;

    // The vendor's early init (`0x30002604`) clears this register before the clock is gated on.
    // SAFETY: clock controller register of clock ID 0x10.
    unsafe { reg(CLOCK_BASE + CLK_USB.offset).write_volatile(0) };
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

/// FIFO RAM size in 32-bit words (GHWCFG3 bits 31:16), or the vendor's total use if the value looks wrong.
pub fn usb_fifo_words() -> u16 {
    let words = read(USB_OTG + 0x4C) >> 16;
    if (0x200..=0x4000).contains(&words) { words as u16 } else { 0x900 }
}
