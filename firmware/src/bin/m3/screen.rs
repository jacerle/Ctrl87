//! The display's pictures that come by themselves (M3), each for a few seconds; the LED chain goes off again after.
//!
//! - **Battery gauge** (0.21): a battery filled to the charge with the percentage under it, and beside it an antenna
//!   (the key output is the 2.4 GHz radio) or a lightning bolt (USB power). On Fn+B, at start-up on battery, when USB
//!   power comes or goes (the cable in or out), and (0.23) when the charge on battery falls below 20, 10 and 5 %, once
//!   each until USB power comes again. The percentage is `ctrl87_fw::battery::level` of the cell voltage
//!   (`battery::Sample`); with USB power an estimate, shown as at most 99 % until the charger reports full (`FULL`);
//!   `CHG` without an estimate (USB power since start-up), `ERR` if every reading failed. Green above 50 %, yellow from
//!   20 % to 50 %, red below 20 %.
//! - **Key output** (0.23): `2.4G` or `USB` in blue after Fn+4 or Fn+5, the output in effect afterwards (also when it
//!   did not change, or the radio could not start).
//! - **Restart** (0.23): at start-up while the crash alert is set, `RST` over the latest automatic restart's cause
//!   (`crash::Crash::label`: `TRAP`, `PANC`, `WDT`) in red. The alert pixel (`alert.rs`) waits until after it.
//!
//! One picture at a time. Requests wait in a set; the highest-ranked one (restart, key output, gauge) shows as soon as
//! nothing of a higher rank shows, replacing a picture of the same or a lower rank. All are dim (`0x10` per channel).

use core::cell::RefCell;
use core::sync::atomic::Ordering;

use critical_section::Mutex;
use ctrl87_fw::display::{self, Image, Symbol};
use ctrl87_fw::led::{self, DISPLAY_ROWS};
use ctrl87_fw::{crash, rt};

use crate::{RADIO_OUTPUT, alert, battery};

const GREEN: [u8; 3] = [0, 0x10, 0];
const YELLOW: [u8; 3] = [0x10, 0x10, 0];
const RED: [u8; 3] = [0x10, 0, 0];
const BLUE: [u8; 3] = [0, 0, 0x10];

/// On battery, the gauge shows once as the charge falls below each of these (%).
const WARN_AT: [u32; 3] = [20, 10, 5];

/// The pictures, lowest rank first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Picture {
    Gauge,
    Output,
    Restart,
}

impl Picture {
    const BY_RANK: [Picture; 3] = [Picture::Restart, Picture::Output, Picture::Gauge];

    fn bit(self) -> u8 {
        1 << self as u8
    }

    fn show_ms(self) -> u64 {
        match self {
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
    /// How many of `WARN_AT` the charge has fallen below since USB power was last seen.
    warned: usize,
}

static STATE: Mutex<RefCell<State>> =
    Mutex::new(RefCell::new(State { pending: 0, showing: None, started: false, power: None, warned: 0 }));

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

/// A picture shows or waits to be shown.
pub fn active() -> bool {
    with_state(|s| s.pending != 0 || s.showing.is_some())
}

/// From the polling loop, on every pass: notice what asks for a picture, show the highest-ranked one when it may,
/// and take a picture away when it is due.
pub fn poll() {
    if !with_state(|s| core::mem::replace(&mut s.started, true)) && crash::alert() != 0 {
        request(Picture::Restart);
    }
    if let Some((power, _)) = battery::pins() {
        let low = if power { 0 } else { battery::cell_mv().map_or(0, low_marks) };
        with_state(|s| {
            if s.power != Some(power) {
                // At start-up only on battery; afterwards on every change.
                if s.power.is_some() || !power {
                    s.pending |= Picture::Gauge.bit();
                }
                s.power = Some(power);
            }
            if power {
                s.warned = 0;
            } else if low > s.warned {
                s.warned = low;
                s.pending |= Picture::Gauge.bit();
            }
        });
    }
    let now = rt::mtime();
    let (pending, showing) = with_state(|s| (s.pending, s.showing));
    let due = showing.is_some_and(|(_, until)| now >= until);
    let next = Picture::BY_RANK.into_iter().find(|p| pending & p.bit() != 0);
    match next {
        Some(p) if due || showing.is_none_or(|(current, _)| p >= current) => {
            let Some((image, rgb)) = picture(p) else { return };
            let _ = led::set_display(&image, rgb);
            led::show();
            let until = rt::mtime() + p.show_ms() * rt::mtime_hz() as u64 / 1000;
            with_state(|s| {
                s.pending &= !p.bit();
                s.showing = Some((p, until));
            });
        }
        _ if due => {
            led::off();
            with_state(|s| s.showing = None);
            alert::redraw();
        }
        _ => {}
    }
}

/// How many of `WARN_AT` the charge of a cell at `mv` lies below.
fn low_marks(mv: u32) -> usize {
    let p = ctrl87_fw::battery::level(mv);
    WARN_AT.iter().filter(|&&mark| p < mark).count()
}

/// The picture `p` and its colour; `None` while the gauge waits for a reading (the radio is busy).
fn picture(p: Picture) -> Option<(Image, [u8; 3])> {
    let text = |lines: &[&str], rgb| Some((display::text(lines).unwrap_or([0; DISPLAY_ROWS]), rgb));
    match p {
        Picture::Gauge => battery::sample().map(|s| gauge_picture(&s, RADIO_OUTPUT.load(Ordering::Relaxed))),
        Picture::Output => text(&[if RADIO_OUTPUT.load(Ordering::Relaxed) { "2.4G" } else { "USB" }], BLUE),
        Picture::Restart => text(&["RST", crash::info().last.label()], RED),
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
