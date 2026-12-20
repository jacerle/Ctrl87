//! The crash alert after an automatic restart (`ctrl87_fw::crash`: a trap, a panic, or the watchdog), until it is
//! dismissed with Fn+Backspace held for 2 s or the console's `crash clear`: at start-up the display shows `RST` and the
//! cause for 5 s (`screen.rs`, 0.23); afterwards, with USB power (charger pin 2), its top-left pixel lights red.
//!
//! Lighting one pixel powers the whole LED chain (`led.rs`), so on battery the pixel stays dark (before 0.23 it showed
//! for the first 5 s, now the text's time). The alert lives in the crash record, in SRAM: a power-off clears it. While
//! a picture of `screen.rs` shows or waits, the pixel waits; the picture takes its pixels away after, and `redraw` lets
//! the next `poll` draw the pixel again. Taking the pixel away turns the chain off unless the backlight or a picture
//! still uses it (`backlight::release`, 0.25).

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::{battery, crash, led, rt};

use super::{backlight, screen};

/// Row 0, column 0 of the display.
const PIXEL: usize = led::FIRST_PIXEL;
const HOLD_MS: u64 = 2000;

struct State {
    shown: bool,
    /// `mtime` when Fn+Backspace went down.
    held_since: Option<u64>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State { shown: false, held_since: None }));

/// Fn+Backspace went down or up (the key's Fn-layer action, `keymap::VENDOR_ALERT_DISMISS`).
pub fn key(down: bool) {
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).held_since = down.then(rt::mtime));
}

/// The pixel is lit in the frame.
pub fn shown() -> bool {
    critical_section::with(|cs| STATE.borrow_ref(cs).shown)
}

/// The pixel was taken away under it (`screen.rs`): draw it again, as from scratch, at the next `poll`.
pub fn redraw() {
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).shown = false);
}

/// From the polling loop, a few times a second: dismiss after the hold, and show or hide the pixel.
pub fn poll() {
    let held = critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        let due = s.held_since.is_some_and(|t| rt::mtime() - t >= HOLD_MS * rt::mtime_hz() as u64 / 1000);
        if due {
            s.held_since = None;
        }
        due
    });
    if held {
        let n = crash::dismiss();
        let mut l = Line::new();
        let _ = write!(l, "crash alert dismissed with Fn+Backspace ({n} automatic restart(s))");
        console::log_line(&l);
    }
    if screen::active() {
        return;
    }
    let want = crash::alert() != 0 && battery::charge_pins().0;
    if want == shown() || !led::ready() {
        return;
    }
    let _ = led::set(PIXEL, PIXEL, if want { [super::dotmatrix::popup_brightness(), 0, 0] } else { [0; 3] });
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).shown = want);
    if want { led::show() } else { backlight::release() }
}
