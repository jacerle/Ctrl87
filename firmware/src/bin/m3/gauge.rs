//! The battery gauge (M3 0.21): for `SHOW_MS` the display shows a battery filled to the charge with the percentage
//! under it, and beside it an antenna (the key output is the 2.4 GHz radio) or a lightning bolt (USB power). It shows
//! on Fn+B, at start-up on battery, and when USB power comes or goes (the cable in or out).
//!
//! - The percentage is `ctrl87_fw::battery::level` of the cell voltage (`battery::Sample`). With USB power that is an
//!   estimate, shown as at most 99 % until the charger reports full ("FULL"); "CHG" if there is none (USB power since
//!   start-up), "ERR" if every reading failed.
//! - Colour: green above 50 %, yellow from 20 % to 50 %, red below 20 %; dim, as the console tests.
//! - The picture powers the whole LED chain, so the chain goes off again afterwards (`led::off`). The crash alert
//!   (`alert.rs`) waits meanwhile and is drawn again after.

use core::cell::RefCell;
use core::sync::atomic::Ordering;

use critical_section::Mutex;
use ctrl87_fw::display::{self, Image, Symbol};
use ctrl87_fw::led::{self, DISPLAY_ROWS};
use ctrl87_fw::rt;

use crate::{RADIO_OUTPUT, alert, battery};

const SHOW_MS: u64 = 3000;
const GREEN: [u8; 3] = [0, 0x10, 0];
const YELLOW: [u8; 3] = [0x10, 0x10, 0];
const RED: [u8; 3] = [0x10, 0, 0];

struct State {
    /// A picture is asked for and waits for a reading (the radio must be clear).
    pending: bool,
    /// `mtime` at which the picture goes off; `None` while none shows.
    until: Option<u64>,
    /// USB power at the last look; `None` before the charger pins are set up.
    power: Option<bool>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State { pending: false, until: None, power: None }));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

/// Fn+B went down.
pub fn request() {
    with_state(|s| s.pending = true);
}

/// A picture shows or waits to be shown.
pub fn active() -> bool {
    with_state(|s| s.pending || s.until.is_some())
}

/// From the polling loop, on every pass: follow USB power, show a picture that is asked for, take it away when due.
pub fn poll() {
    if let Some((power, _)) = battery::pins() {
        with_state(|s| {
            if s.power != Some(power) {
                // At start-up only on battery; afterwards on every change.
                s.pending |= s.power.is_some() || !power;
                s.power = Some(power);
            }
        });
    }
    let (pending, until) = with_state(|s| (s.pending, s.until));
    if pending {
        if let Some(sample) = battery::sample() {
            let (image, rgb) = picture(&sample, RADIO_OUTPUT.load(Ordering::Relaxed));
            let _ = led::set_display(&image, rgb);
            led::show();
            let until = rt::mtime() + SHOW_MS * rt::mtime_hz() as u64 / 1000;
            with_state(|s| {
                s.pending = false;
                s.until = Some(until);
            });
        }
    } else if until.is_some_and(|t| rt::mtime() >= t) {
        led::off();
        with_state(|s| s.until = None);
        alert::redraw();
    }
}

/// The picture and its colour for `sample`; `radio`: the key output is the radio.
pub fn picture(sample: &battery::Sample, radio: bool) -> (Image, [u8; 3]) {
    let symbol = if sample.power {
        Some(Symbol::Charging)
    } else if radio {
        Some(Symbol::Radio)
    } else {
        None
    };
    let percent = if sample.full {
        Some(100)
    } else {
        sample.cell_mv.map(|mv| {
            let p = ctrl87_fw::battery::level(mv);
            if sample.power { p.min(99) } else { p }
        })
    };
    let mut digits = [0u8; 4];
    let label = match percent {
        _ if sample.full => "FULL",
        Some(p) => percent_label(p, &mut digits),
        None if sample.power => "CHG",
        None => "ERR",
    };
    let rgb = match percent {
        Some(p) if p < 20 => RED,
        Some(p) if p <= 50 => YELLOW,
        _ => GREEN,
    };
    (display::gauge(percent, symbol, label).unwrap_or([0; DISPLAY_ROWS]), rgb)
}

/// `p` (0–100) as `"7%"`, `"76%"` or `"100%"`.
fn percent_label(p: u32, buf: &mut [u8; 4]) -> &str {
    let mut n = 0;
    for (digit, shown) in [(p / 100, p >= 100), (p / 10 % 10, p >= 10), (p % 10, true)] {
        if shown {
            buf[n] = b'0' + digit as u8;
            n += 1;
        }
    }
    buf[n] = b'%';
    core::str::from_utf8(&buf[..=n]).unwrap_or("")
}
