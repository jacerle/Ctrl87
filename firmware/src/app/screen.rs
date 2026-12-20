//! The display's pictures that come by themselves (M3): most for a few seconds, then their pixels go dark again and the
//! LED chain goes off unless the backlight lights it (`backlight::release`, 0.25).
//!
//! - **Battery gauge** (0.21): a battery filled to the charge with the percentage under it, and beside it an antenna
//!   (the key output is the 2.4 GHz radio) or a lightning bolt (USB power). On Fn+B, at start-up on battery, when USB
//!   power comes or goes (the cable in or out), and (0.23) once when the charge on battery falls below 20 %, again after
//!   USB power. The percentage is `ctrl87_fw::battery::level` of the cell voltage (`battery::Sample`): on battery the
//!   cell at rest (the highest reading of the last 10 minutes, 0.37, as the host's query); with USB power
//!   an estimate, shown as at most 99 % until the charger reports full (`FULL`); `CHG` without an estimate (USB power
//!   since start-up and no stored cell reading, `battery::load`), `ERR` if every reading failed. Green above 50 %,
//!   yellow from 20 % to 50 %, red below 20 %.
//! - **Low battery** (0.23): at 10 % or less the gauge stays on, red (with the bolt while charging), until a charge
//!   takes the estimate above 10 % or the charger reports full; on battery it never goes off by itself, so a cell
//!   that recovers a little under no load does not make it blink. Redrawn when the reading changes (once a minute).
//!   The other pictures show over it and it comes back after them.
//! - **Key output** (0.23): `2.4G` or `USB` in blue after Fn+4 or Fn+5, the output in effect afterwards (also when it
//!   did not change, or the radio could not start).
//! - **Restart** (0.23): at start-up while the crash alert is set, `RST` over the latest automatic restart's cause
//!   (`crash::Crash::label`: `TRAP`, `PANC`, `WDT`) in red. The alert pixel (`alert.rs`) waits until after it.
//! - **Lighting mode** (0.28): after Fn+\ or Fn+; the new mode's number and name (`backlight::mode_label`) in white,
//!   for 2 s; the lowest rank, so it waits for the others.
//!
//! One picture at a time. Requests wait in a set; the highest-ranked one (restart, key output, gauge, lighting mode)
//! shows as soon as nothing of a higher rank shows, replacing a picture of the same or a lower rank. All are dim
//! (`0x10` per channel).

use core::cell::RefCell;
use core::fmt::Write;
use core::sync::atomic::Ordering;

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::display::{self, Image, Symbol};
use crate::led::{self, DISPLAY_ROWS};
use crate::{crash, rt};

use super::link::RADIO_OUTPUT;
use super::{alert, backlight, battery};

#[inline(never)]
fn popup_rgb(mask: u8) -> [u8; 3] {
    let v = super::dotmatrix::popup_brightness();
    [if mask & 4 != 0 { v } else { 0 }, if mask & 2 != 0 { v } else { 0 }, if mask & 1 != 0 { v } else { 0 }]
}

/// On battery, the gauge shows once as the charge falls below this (%).
const WARN_AT: u32 = 20;
/// At or below this charge (%) the red gauge stays on.
const LOW_AT: u32 = 10;

/// The pictures, lowest rank first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Picture {
    Mode,
    Gauge,
    Output,
    Restart,
}

impl Picture {
    const BY_RANK: [Picture; 4] = [Picture::Restart, Picture::Output, Picture::Gauge, Picture::Mode];

    fn bit(self) -> u8 {
        1 << self as u8
    }

    fn show_ms(self) -> u64 {
        match self {
            Picture::Mode => 2000,
            Picture::Gauge => 3000,
            Picture::Output => 2000,
            Picture::Restart => 5000,
        }
    }
}

struct State {
    /// Pictures asked for and not yet shown (`Picture::bit`).
    pending: u8,
    /// The picture that shows and the `mtime` at which it goes off.
    showing: Option<(Picture, u64)>,
    /// The first `poll` has run (it looks at the crash alert).
    started: bool,
    /// USB power at the last look; `None` before the charger pins are set up.
    power: Option<bool>,
    /// The gauge showed for falling below `WARN_AT` since USB power was last seen.
    warned: bool,
    /// The charge is low (`LOW_AT`): the red gauge stays on.
    low: bool,
    /// The low gauge on the display: the cell voltage, USB power and the key output it was drawn for.
    low_drawn: Option<(u32, bool, bool)>,
    /// The lighting mode to name: the logo's (true) or the keys', and the mode.
    mode: (bool, u8),
    /// A draw or clear deferred until `led::ready()` so it does not stall or race IODMA.
    waiting_led: bool,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    pending: 0,
    showing: None,
    started: false,
    power: None,
    warned: false,
    low: false,
    low_drawn: None,
    mode: (false, 0),
    waiting_led: false,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

fn request(p: Picture) {
    with_state(|s| s.pending |= p.bit());
}

/// Fn+B went down.
pub fn gauge() {
    request(Picture::Gauge);
}

/// Fn+4 or Fn+5 went down and the key output is settled.
pub fn output() {
    request(Picture::Output);
}

/// A lighting mode was chosen on the keyboard: `logo`'s or the keys' `mode`.
pub fn mode(logo: bool, mode: u8) {
    with_state(|s| {
        s.mode = (logo, mode);
        s.pending |= Picture::Mode.bit();
    });
}

/// Something is on the display or waits to be shown.
pub fn active() -> bool {
    with_state(|s| s.pending != 0 || s.showing.is_some() || s.low_drawn.is_some())
}

/// When the polling loop must run again for a screen picture (`u64::MAX`: nothing soon).
pub fn wake_at() -> u64 {
    let (waiting_led, until) = with_state(|s| (s.waiting_led, s.showing.map(|(_, u)| u)));
    if waiting_led { led::ready_at() } else { until.unwrap_or(u64::MAX) }
}

/// From the polling loop, on every pass: notice what asks for a picture, show the highest-ranked one when it may,
/// take a picture away when it is due, and keep the low-battery gauge on.
pub fn poll() {
    if !with_state(|s| core::mem::replace(&mut s.started, true)) && crash::alert() != 0 {
        request(Picture::Restart);
    }
    let cell = battery::cell_now();
    if let Some((power, full_pin)) = battery::pins() {
        let full = power && !full_pin;
        let level = cell.map(crate::battery::level);
        let changed = with_state(|s| {
            if s.power != Some(power) {
                // At start-up only on battery; afterwards on every change.
                if s.power.is_some() || !power {
                    s.pending |= Picture::Gauge.bit();
                }
                s.power = Some(power);
            }
            if power {
                s.warned = false;
            } else if !s.warned && level.is_some_and(|p| p < WARN_AT) {
                s.warned = true;
                s.pending |= Picture::Gauge.bit();
            }
            // On at `LOW_AT` or below; off only with USB power: above it, full, or without an estimate.
            let low = match level {
                Some(p) if p <= LOW_AT && !full => true,
                _ if power => false,
                _ => s.low,
            };
            (low != s.low).then(|| {
                s.low = low;
                (low, level)
            })
        });
        if let Some((low, level)) = changed {
            let mut l = Line::new();
            let p = level.unwrap_or(0);
            let _ = if low {
                write!(l, "battery low ({p} %): the red gauge stays on the display")
            } else {
                write!(l, "battery charged above {LOW_AT} % ({p} %) or full: the low gauge goes off")
            };
            console::log_line(&l);
        }
    }
    let now = rt::mtime();
    let (pending, showing, low, low_drawn, power, prev_waiting) =
        with_state(|s| (s.pending, s.showing, s.low, s.low_drawn, s.power, s.waiting_led));
    let due = showing.is_some_and(|(_, until)| now >= until);
    let next = Picture::BY_RANK.into_iter().find(|p| pending & p.bit() != 0);
    let mut waiting_led = false;
    match next {
        Some(p) if due || showing.is_none_or(|(current, _)| p >= current) => {
            if let Some((image, rgb)) = picture(p) {
                if !led::ready() {
                    waiting_led = true;
                } else {
                    let _ = led::set_display(&image, rgb);
                    led::show();
                    let until = rt::mtime() + p.show_ms() * rt::mtime_hz() as u64 / 1000;
                    with_state(|s| {
                        s.pending &= !p.bit();
                        s.showing = Some((p, until));
                        s.low_drawn = None;
                    });
                }
            }
        }
        _ if due => {
            if !low && !led::ready() {
                waiting_led = true;
            } else {
                with_state(|s| s.showing = None);
                // While low, the low gauge replaces the picture on the next pass, without the chain going off.
                if !low {
                    clear();
                }
            }
        }
        None if showing.is_none() => match (low, cell) {
            (true, Some(mv)) => {
                let power = power.unwrap_or(false);
                let radio = RADIO_OUTPUT.load(Ordering::Relaxed);
                if low_drawn != Some((mv, power, radio)) {
                    if !led::ready() {
                        waiting_led = true;
                    } else {
                        let sample = battery::Sample { power, full: false, cell_mv: Some(mv) };
                        let (image, rgb) = gauge_picture(&sample, radio);
                        let _ = led::set_display(&image, rgb);
                        led::show();
                        with_state(|s| s.low_drawn = Some((mv, power, radio)));
                    }
                }
            }
            (false, _) if low_drawn.is_some() => {
                if !led::ready() {
                    waiting_led = true;
                } else {
                    with_state(|s| s.low_drawn = None);
                    clear();
                }
            }
            _ => {}
        },
        _ => {}
    }
    if waiting_led != prev_waiting {
        with_state(|s| s.waiting_led = waiting_led);
    }
}

/// Take the picture away: the display dark in the frame, the alert's pixel drawn again on its next poll, and the chain
/// off unless something else is lit.
fn clear() {
    let _ = led::set(led::FIRST_PIXEL, led::LEDS - 1, [0; 3]);
    alert::redraw();
    backlight::release();
}

/// The picture `p` and its colour; `None` while the gauge waits for a reading (the radio is busy).
fn picture(p: Picture) -> Option<(Image, [u8; 3])> {
    let text = |lines: &[&str], rgb| Some((display::text(lines).unwrap_or([0; DISPLAY_ROWS]), rgb));
    match p {
        Picture::Mode => {
            let (logo, mode) = with_state(|s| s.mode);
            let mut buf = [0; 3];
            let white = popup_rgb(7);
            match backlight::mode_label(logo, mode, &mut buf) {
                (Some(number), name) => text(&[number, name], white),
                (None, name) => text(&[name], white),
            }
        }
        Picture::Gauge => battery::sample().map(|s| gauge_picture(&s, RADIO_OUTPUT.load(Ordering::Relaxed))),
        Picture::Output => {
            let blue = popup_rgb(1);
            if super::link::ble_on_flag() {
                let slot = match super::BLE_SLOT.load(Ordering::Relaxed) {
                    1 => "BT2",
                    2 => "BT3",
                    _ => "BT1",
                };
                if super::BLE_PAIRING.swap(false, Ordering::Relaxed) {
                    text(&[slot, "PAIR"], blue)
                } else {
                    text(&[slot], blue)
                }
            } else if RADIO_OUTPUT.load(Ordering::Relaxed) {
                text(&["2.4G"], blue)
            } else {
                text(&["USB"], blue)
            }
        }
        Picture::Restart => text(&["RST", crash::info().last.label()], popup_rgb(4)),
    }
}

/// The gauge and its colour for `sample`; `radio`: the key output is the radio.
pub fn gauge_picture(sample: &battery::Sample, radio: bool) -> (Image, [u8; 3]) {
    let symbol = if sample.power {
        Some(Symbol::Charging)
    } else if radio {
        Some(Symbol::Radio)
    } else {
        None
    };
    let percent = sample.percent();
    let mut digits = [0u8; 4];
    let label = match percent {
        _ if sample.full => "FULL",
        Some(p) => percent_label(p, &mut digits),
        None if sample.power => "CHG",
        None => "ERR",
    };
    let rgb = popup_rgb(match percent {
        Some(p) if p < 20 => 4,
        Some(p) if p <= 50 => 6,
        _ => 2,
    });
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
