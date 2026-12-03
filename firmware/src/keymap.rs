//! The vendor's default keymap layers 0 and 1 (Fn), by key index (row × 16 + column), transcribed from fw 1.13
//! (docs/layout.md), with one key of our own: Fn+B (`Action::Battery`). Layers 2 and 3 of the vendor equal layer 0
//! without the Fn key and are not used.

use crate::matrix::{COLS, ROWS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    /// A keyboard/keypad usage (page 7), modifiers as 0xE0–0xE7.
    Key(u8),
    /// A consumer-control usage (page 0x0C).
    Consumer(u16),
    /// Layer 1 while held.
    Fn,
    /// A vendor function (entry type `0x50`: function, argument). Lighting, wireless modes and the like. M3 implements
    /// `VENDOR_OUTPUT_*`, `VENDOR_ALERT_DISMISS`, `VENDOR_LIGHT_*`, `VENDOR_LOGO_*` and `VENDOR_TILT_*`; the others do
    /// nothing.
    Vendor(u8, u8),
    /// Ours, not the vendor's: show the battery gauge on the display (M3). On Fn+B, where fw 1.13's layer 1 sends a
    /// plain B; RMK, without the display, keeps that B (its layer 1 is transparent there).
    Battery,
}

/// The vendor functions on Fn+4 and Fn+5: fw 1.13's dispatcher `0x13020B40` requests the work mode 2.4 GHz or USB
/// (`0x13025484(0x10/0x11)` → `User_Switch_Mode_Change` `0x13029DFC`). M3 switches its key output with them.
pub const VENDOR_OUTPUT_BLE1: u8 = 0x34;
pub const VENDOR_OUTPUT_BLE2: u8 = 0x35;
pub const VENDOR_OUTPUT_BLE3: u8 = 0x36;
pub const VENDOR_OUTPUT_RADIO: u8 = 0x37;
pub const VENDOR_OUTPUT_USB: u8 = 0x38;
/// The vendor function on Fn+Backspace (`v09`): fw 1.13's backlight on/off (`VENDOR_LIGHT_TOGGLE`). M3 also dismisses
/// the crash alert when it is held for 2 s.
pub const VENDOR_ALERT_DISMISS: u8 = 0x09;
/// fw 1.13's lighting functions in the Fn layer (dispatcher `0x13020B40`; docs/analysis-log.md, 2026-11-17 "fw 1.13's
/// lighting"). The keys: on/off Fn+Backspace, next mode Fn+\, next colour Fn+Enter, brightness Fn+Up/Fn+Down, speed
/// Fn+Right (faster)/Fn+Left (slower). The logo (LEDs 0–4): on/off Fn+RShift, next mode Fn+;, next colour Fn+',
/// brightness Fn+=/Fn+-, speed Fn+] (faster)/Fn+[ (slower).
pub const VENDOR_LIGHT_TOGGLE: u8 = 0x09;
pub const VENDOR_LIGHT_MODE: u8 = 0x0A;
pub const VENDOR_LIGHT_COLOUR: u8 = 0x0C;
pub const VENDOR_LIGHT_UP: u8 = 0x0E;
pub const VENDOR_LIGHT_DOWN: u8 = 0x0F;
pub const VENDOR_LIGHT_FASTER: u8 = 0x10;
pub const VENDOR_LIGHT_SLOWER: u8 = 0x11;
pub const VENDOR_LOGO_TOGGLE: u8 = 0x18;
pub const VENDOR_LOGO_MODE: u8 = 0x19;
pub const VENDOR_LOGO_COLOUR: u8 = 0x1B;
pub const VENDOR_LOGO_UP: u8 = 0x1D;
pub const VENDOR_LOGO_DOWN: u8 = 0x1E;
pub const VENDOR_LOGO_FASTER: u8 = 0x1F;
pub const VENDOR_LOGO_SLOWER: u8 = 0x20;
/// fw 1.13's tilt buttons, to the right of the display above the arrow keys, at key indices (3,15) (the upper button)
/// and (3,14) (the lower one) in both layers: the motor runs while one is held, `0x4F` up with the PWM on pin 41,
/// `0x50` down on pin 36 (dispatcher `0x13020B40`, cases `0x46`/`0x47`; on silicon 2026-11-17; docs/hardware.md, "Tilt
/// motor").
pub const VENDOR_TILT_UP: u8 = 0x4F;
pub const VENDOR_TILT_DOWN: u8 = 0x50;
/// fw 1.13's display functions (dispatcher `0x13020B40`, cases `0x21`–`0x29`; docs/display-fw113.md): on/off Fn+PgDn,
/// next mode on the display button (3,12) (capless, below the display's lower left corner), next colour Fn+PgUp,
/// brightness Fn+Ins/Fn+Del, speed Fn+Home (faster)/Fn+End (slower); Fn+display button switches the key labels.
pub const VENDOR_DISPLAY_TOGGLE: u8 = 0x2A;
pub const VENDOR_DISPLAY_MODE: u8 = 0x2B;
pub const VENDOR_DISPLAY_COLOUR: u8 = 0x2D;
pub const VENDOR_DISPLAY_UP: u8 = 0x2F;
pub const VENDOR_DISPLAY_DOWN: u8 = 0x30;
pub const VENDOR_DISPLAY_FASTER: u8 = 0x31;
pub const VENDOR_DISPLAY_SLOWER: u8 = 0x32;
pub const VENDOR_DISPLAY_LABELS: u8 = 0x51;

const NO: Action = Action::None;
const FN: Action = Action::Fn;
const BAT: Action = Action::Battery;

const fn k(usage: u8) -> Action {
    Action::Key(usage)
}

const fn c(usage: u16) -> Action {
    Action::Consumer(usage)
}

const fn v(function: u8, arg: u8) -> Action {
    Action::Vendor(function, arg)
}

#[rustfmt::skip]
pub const LAYERS: [[[Action; COLS]; ROWS]; 2] = [
    // Layer 0
    [
        // Esc F1-F12 Ins Home PgUp
        [k(0x29), k(0x3A), k(0x3B), k(0x3C), k(0x3D), k(0x3E), k(0x3F), k(0x40), k(0x41), k(0x42), k(0x43), k(0x44), k(0x45), k(0x49), k(0x4A), k(0x4B)],
        // ` 1-0 - = Bksp Del End
        [k(0x35), k(0x1E), k(0x1F), k(0x20), k(0x21), k(0x22), k(0x23), k(0x24), k(0x25), k(0x26), k(0x27), k(0x2D), k(0x2E), k(0x2A), k(0x4C), k(0x4D)],
        // Tab Q W E R T Y U I O P [ ] \ . PgDn
        [k(0x2B), k(0x14), k(0x1A), k(0x08), k(0x15), k(0x17), k(0x1C), k(0x18), k(0x0C), k(0x12), k(0x13), k(0x2F), k(0x30), k(0x31), NO, k(0x4E)],
        // Caps A S D F G H J K L ; ' (no key) Enter, the two tilt buttons
        [k(0x39), k(0x04), k(0x16), k(0x07), k(0x09), k(0x0A), k(0x0B), k(0x0D), k(0x0E), k(0x0F), k(0x33), k(0x34), v(0x2B, 0), k(0x28), v(0x50, 0), v(0x4F, 0)],
        // LShift ISO\ Z X C V B N M , . / Ro RShift Up .
        [k(0xE1), k(0x64), k(0x1D), k(0x1B), k(0x06), k(0x19), k(0x05), k(0x11), k(0x10), k(0x36), k(0x37), k(0x38), k(0x87), k(0xE5), k(0x52), NO],
        // LCtrl LGui LAlt . . Space . . . RAlt Fn App RCtrl Left Down Right
        [k(0xE0), k(0xE3), k(0xE2), NO, NO, k(0x2C), NO, NO, NO, k(0xE6), FN, k(0x65), k(0xE4), k(0x50), k(0x51), k(0x4F)],
        [NO; COLS],
    ],
    // Layer 1 (Fn)
    [
        // v33, Brightness-/+, AC Home, AL Email, AL Calculator, AL Consumer Control Config, Prev, Play/Pause, Next,
        // Mute, Volume-/+, v2F v31 v2D
        [v(0x33, 0), c(0x070), c(0x06F), c(0x223), c(0x18A), c(0x192), c(0x183), c(0x0B6), c(0x0CD), c(0x0B5), c(0x0E2), c(0x0EA), c(0x0E9), v(0x2F, 0), v(0x31, 0), v(0x2D, 0)],
        [k(0x35), v(0x34, 0), v(0x35, 0), v(0x36, 0), v(0x37, 0), v(0x38, 0), k(0x23), k(0x24), k(0x25), k(0x26), k(0x27), v(0x1E, 0), v(0x1D, 0), v(0x09, 0), v(0x30, 0), v(0x32, 0)],
        [k(0x2B), k(0x14), k(0x1A), k(0x08), k(0x15), k(0x17), k(0x1C), k(0x18), k(0x0C), k(0x12), k(0x13), v(0x20, 0), v(0x1F, 0), v(0x0A, 0), NO, v(0x2A, 0)],
        [k(0x39), v(0x3B, 0), v(0x3B, 1), k(0x07), k(0x09), k(0x0A), k(0x0B), k(0x0D), k(0x0E), k(0x0F), v(0x19, 0), v(0x1B, 0), v(0x51, 0), v(0x0C, 0), v(0x50, 0), v(0x4F, 0)],
        // ..., PrtSc ScrLk Pause on , . /; B: our battery gauge (the vendor's is a plain B)
        [v(0x52, 0), k(0x64), k(0x1D), k(0x1B), k(0x06), k(0x19), BAT, k(0x11), k(0x10), k(0x46), k(0x47), k(0x48), k(0x87), v(0x18, 0), v(0x0E, 0), NO],
        [k(0xE0), v(0x3C, 0), k(0xE2), NO, NO, v(0x39, 0), NO, NO, NO, k(0xE6), NO, k(0x65), k(0xE4), v(0x11, 0), v(0x0F, 0), v(0x10, 0)],
        [NO; COLS],
    ],
];
