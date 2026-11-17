//! The crash alert after an automatic restart (`ctrl87_fw::crash`: a trap, a panic, or the watchdog), until it is
//! dismissed with Fn+Backspace held for 2 s or the console's `crash clear`: at start-up the display shows `RST` and the
//! cause for 5 s (`screen.rs`, 0.23); afterwards, with USB power (charger pin 2), its top-left pixel lights red.
//!
//! Lighting one pixel powers the whole LED chain (`led.rs`), so on battery the pixel stays dark (before 0.23 it showed
//! for the first 5 s, now the text's time). The alert lives in the crash record, in SRAM: a power-off clears it. While
//! a picture of `screen.rs` shows or waits, the pixel waits; the picture turns the chain off after, and `redraw` lets
//! the next `poll` draw the pixel again.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use ctrl87_fw::console::{self, Line};
use ctrl87_fw::{battery, crash, led, rt};

use crate::screen;

/// Row 0, column 0 of the display.
const PIXEL: usize = led::FIRST_PIXEL;
const RED: [u8; 3] = [0x20, 0, 0];
const HOLD_MS: u64 = 2000;

struct State {
    shown: bool,
    /// The LEDs were off before the pixel lit, so taking it away turns them off again.
    powered: bool,
    /// `mtime` when Fn+Backspace went down.
    held_since: Option<u64>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State { shown: false, powered: false, held_since: None }));

/// Fn+Backspace went down or up (the key's Fn-layer action, `keymap::VENDOR_ALERT_DISMISS`).
pub fn key(down: bool) {
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).held_since = down.then(rt::mtime));
}

/// The LED chain was turned off under the pixel (`screen.rs`): draw it again, as from scratch, at the next `poll`.
pub fn redraw() {
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        s.shown = false;
        s.powered = false;
    });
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
    let (shown, powered) = critical_section::with(|cs| {
        let s = STATE.borrow_ref(cs);
        (s.shown, s.powered)
    });
    if want == shown {
        return;
    }
    let powered = if want {
        let was_on = led::status().on;
        let _ = led::set(PIXEL, PIXEL, RED);
        led::show();
        !was_on
    } else {
        let _ = led::set(PIXEL, PIXEL, [0; 3]);
        if powered { led::off() } else { led::show() }
        false
    };
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        s.shown = want;
        s.powered = powered;
    });
}
