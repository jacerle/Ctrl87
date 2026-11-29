//! Key events to HID reports: the Fn layer, and the three report formats.
//!
//! Like the vendor's key handler (`0x3000800A`, docs/layout.md), the action of a key is looked up once, when it is
//! pressed, and kept until it is released. Releasing Fn before a key pressed with it therefore releases the Fn-layer
//! action, not a layer-0 one.
//!
//! Reports go out on two HID interfaces, like QMK's shared endpoint:
//! - interface 0, a boot keyboard (8-byte report, six keys), the only one a BIOS uses;
//! - interface 1, with report ID 1 = an NKRO keyboard (bitmap) and report ID 2 = one consumer-control usage.
//!
//! While the host keeps interface 0 in report protocol and NKRO is on, keys go to the bitmap and the boot report
//! stays empty; otherwise keys go to the boot report and the bitmap stays empty.

use ctrl87_fw::keymap::{Action, LAYERS};
use ctrl87_fw::matrix::{COLS, Event, KEYS};

/// Highest keyboard usage in the NKRO bitmap; the modifiers 0xE0–0xE7 have their own byte.
const NKRO_MAX_USAGE: usize = 0xDF;
const NKRO_BITMAP_BYTES: usize = (NKRO_MAX_USAGE + 1) / 8;
pub const NKRO_REPORT_ID: u8 = 1;
pub const CONSUMER_REPORT_ID: u8 = 2;
/// Report ID, modifiers, bitmap.
pub const NKRO_REPORT_LEN: usize = 2 + NKRO_BITMAP_BYTES;
pub const CONSUMER_REPORT_LEN: usize = 3;

/// Report descriptor of interface 0 (boot keyboard): standard 8-byte input report and 1-byte LED output report,
/// advertising only Caps Lock (usage 0x02) at bit 1 with bit 0 and bits 2–7 as constant padding. Omitting Num Lock
/// (0x01) keeps Linux's `usbhid` from exposing `LED_NUML`, which otherwise blocks USB autosuspend on a TKL without a
/// Num Lock key while keeping Caps Lock at bit 1 for Boot Protocol compatibility.
#[rustfmt::skip]
pub const BOOT_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,                     // Usage Page (Generic Desktop)
    0x09, 0x06,                     // Usage (Keyboard)
    0xA1, 0x01,                     // Collection (Application)
    0x05, 0x07,                     //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, 0x29, 0xE7,         //   Usage Minimum/Maximum (modifiers)
    0x15, 0x00, 0x25, 0x01,         //   Logical Minimum 0, Maximum 1
    0x75, 0x01, 0x95, 0x08,         //   Report Size 1, Count 8
    0x81, 0x02,                     //   Input (Data, Variable, Absolute)
    0x75, 0x08, 0x95, 0x01,         //   Report Size 8, Count 1
    0x81, 0x01,                     //   Input (Constant, Array, Absolute) -- reserved byte
    0x75, 0x01, 0x95, 0x01,         //   Report Size 1, Count 1
    0x91, 0x03,                     //   Output (Constant, Variable, Absolute) -- bit 0 padding (no Num Lock)
    0x05, 0x08,                     //   Usage Page (LEDs)
    0x09, 0x02,                     //   Usage (Caps Lock)
    0x15, 0x00, 0x25, 0x01,         //   Logical Minimum 0, Maximum 1
    0x75, 0x01, 0x95, 0x01,         //   Report Size 1, Count 1
    0x91, 0x02,                     //   Output (Data, Variable, Absolute) -- bit 1 Caps Lock
    0x75, 0x06, 0x95, 0x01,         //   Report Size 6, Count 1
    0x91, 0x03,                     //   Output (Constant, Variable, Absolute) -- bits 2–7 padding
    0x05, 0x07,                     //   Usage Page (Keyboard/Keypad)
    0x19, 0x00, 0x29, 0xDD,         //   Usage Minimum 0, Maximum 0xDD
    0x15, 0x00, 0x26, 0xDD, 0x00,   //   Logical Minimum 0, Maximum 0xDD
    0x75, 0x08, 0x95, 0x06,         //   Report Size 8, Count 6
    0x81, 0x00,                     //   Input (Data, Array, Absolute)
    0xC0,                           // End Collection
];

/// Report descriptor of interface 1.
#[rustfmt::skip]
pub const SHARED_REPORT_DESCRIPTOR: &[u8] = &[
    0x05, 0x01,                     // Usage Page (Generic Desktop)
    0x09, 0x06,                     // Usage (Keyboard)
    0xA1, 0x01,                     // Collection (Application)
    0x85, NKRO_REPORT_ID,           //   Report ID
    0x05, 0x07,                     //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0, 0x29, 0xE7,         //   Usage Minimum/Maximum (modifiers)
    0x15, 0x00, 0x25, 0x01,         //   Logical Minimum 0, Maximum 1
    0x75, 0x01, 0x95, 0x08,         //   Report Size 1, Count 8
    0x81, 0x02,                     //   Input (Data, Variable, Absolute)
    0x19, 0x00, 0x29, NKRO_MAX_USAGE as u8, // Usage Minimum/Maximum (the bitmap)
    0x95, (NKRO_MAX_USAGE + 1) as u8, //   Report Count
    0x81, 0x02,                     //   Input (Data, Variable, Absolute)
    0xC0,                           // End Collection
    0x05, 0x0C,                     // Usage Page (Consumer)
    0x09, 0x01,                     // Usage (Consumer Control)
    0xA1, 0x01,                     // Collection (Application)
    0x85, CONSUMER_REPORT_ID,       //   Report ID
    0x15, 0x01, 0x26, 0xFF, 0x03,   //   Logical Minimum 1, Maximum 0x3FF (0 = nothing pressed)
    0x19, 0x01, 0x2A, 0xFF, 0x03,   //   Usage Minimum 1, Maximum 0x3FF
    0x75, 0x10, 0x95, 0x01,         //   Report Size 16, Count 1
    0x81, 0x00,                     //   Input (Data, Array, Absolute)
    0xC0,                           // End Collection
];

pub struct Keyboard {
    /// The action of every key that is down, chosen when it was pressed.
    held: [Action; KEYS],
    /// The consumer usage sent: the most recently pressed consumer key that is still down.
    consumer: u16,
    /// Events applied so far (wrapping): the USB report tasks rebuild their reports only when it moved.
    changes: u32,
}

impl Keyboard {
    pub const fn new() -> Self {
        Self { held: [Action::None; KEYS], consumer: 0, changes: 0 }
    }

    /// Moves with every event; equal values mean the reports are unchanged.
    pub fn changes(&self) -> u32 {
        self.changes
    }

    fn fn_held(&self) -> bool {
        self.held.contains(&Action::Fn)
    }

    /// Apply a debounced matrix event; returns the action pressed or released.
    pub fn event(&mut self, e: &Event) -> Action {
        let i = e.index();
        self.changes = self.changes.wrapping_add(1);
        if e.down {
            let layer = usize::from(self.fn_held());
            let a = LAYERS[layer][i / COLS][i % COLS];
            self.held[i] = a;
            if let Action::Consumer(u) = a {
                self.consumer = u;
            }
            a
        } else {
            let a = core::mem::replace(&mut self.held[i], Action::None);
            if matches!(a, Action::Consumer(u) if u == self.consumer) {
                self.consumer = self
                    .held
                    .iter()
                    .find_map(|h| if let Action::Consumer(u) = *h { Some(u) } else { None })
                    .unwrap_or(0);
            }
            a
        }
    }

    fn keys(&self) -> impl Iterator<Item = u8> + '_ {
        self.held.iter().filter_map(|a| if let Action::Key(u) = *a { Some(u) } else { None })
    }

    fn modifiers(&self) -> u8 {
        self.keys().filter(|u| (0xE0..=0xE7).contains(u)).fold(0, |m, u| m | 1 << (u - 0xE0))
    }

    /// The 8-byte boot keyboard report: modifiers, reserved, up to six keys (all `ErrorRollOver` if more).
    pub fn boot_report(&self) -> [u8; 8] {
        let mut r = [0u8; 8];
        r[0] = self.modifiers();
        let mut n = 2;
        for u in self.keys().filter(|u| !(0xE0..=0xE7).contains(u)) {
            if n == 8 {
                r[2..].fill(0x01);
                break;
            }
            r[n] = u;
            n += 1;
        }
        r
    }

    pub fn nkro_report(&self) -> [u8; NKRO_REPORT_LEN] {
        let mut r = [0u8; NKRO_REPORT_LEN];
        r[0] = NKRO_REPORT_ID;
        r[1] = self.modifiers();
        for u in self.keys().map(usize::from).filter(|&u| u <= NKRO_MAX_USAGE) {
            r[2 + u / 8] |= 1 << (u % 8);
        }
        r
    }

    /// The consumer usage held (0 = none).
    pub fn consumer(&self) -> u16 {
        self.consumer
    }

    pub fn consumer_report(&self) -> [u8; CONSUMER_REPORT_LEN] {
        let [lo, hi] = self.consumer.to_le_bytes();
        [CONSUMER_REPORT_ID, lo, hi]
    }
}

/// An NKRO report with no keys down.
pub const NKRO_EMPTY: [u8; NKRO_REPORT_LEN] = {
    let mut r = [0u8; NKRO_REPORT_LEN];
    r[0] = NKRO_REPORT_ID;
    r
};
