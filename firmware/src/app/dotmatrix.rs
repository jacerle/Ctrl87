//! The display's modes (0.35): fw 1.13's five display modes and its key labels on the 16 × 12 display, drawn as fw
//! 1.13 draws them (docs/display-fw113.md), from fw 1.13's own data in bank B and the user's pictures in the vendor's
//! settings area, read at run time, so nothing of the vendor's is in our image. Off by default.
//!
//! - **Modes:** 0 dark, 1 blinking eyes (mono frames, the fixed colour as a vertical breathing gradient or rows of
//!   scrolling hues), 2 dinosaur breathing fire, 3 code rain (each key press makes it 2 ms faster, down to 20 ms a
//!   frame; it slows again while no key is held), 4 the custom picture (flash `0xFC000`, set with the vendor's web
//!   driver; a heart by default), 5 the GIF (`0xFD000`, `C1FF` frames).
//! - **Keys** (fw 1.13's): Fn+PgDn on/off, the display button (3,12) next mode (1–5, then 0, then 1; only while on),
//!   Fn+PgUp next colour (8 fixed colours, then rainbow; not in modes 0 and 3), Fn+Ins/Fn+Del brightness (levels 0–4
//!   = fw 1.13's 0–80 in steps of 20), Fn+Home/Fn+End speed (fw 1.13's speed value 0–4: a display tick of
//!   max(value, 1) ms), Fn+display button key labels on/off.
//! - **Key labels** (off by default, the user's choice): while on, a key press shows the key's label (fw 1.13's image
//!   n = key index n) for 2 s from its first press, except in mode 3.
//! - **Sharing the chain:** the pictures of `screen.rs` show over the modes, and the crash alert keeps its pixel. The
//!   idle dimming and dark of `backlight.rs` apply here too.
//! - **Stored** in two bytes of the lighting's record (`backlight::encode`; `packed`/`restore`).

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::display::{self, VENDOR_IMAGE_COUNT};
use crate::effects::{self, COLOURS};
use crate::keymap::{
    VENDOR_DISPLAY_COLOUR, VENDOR_DISPLAY_DOWN, VENDOR_DISPLAY_FASTER, VENDOR_DISPLAY_LABELS, VENDOR_DISPLAY_MODE,
    VENDOR_DISPLAY_SLOWER, VENDOR_DISPLAY_TOGGLE, VENDOR_DISPLAY_UP,
};
use crate::led::{self, DISPLAY_COLS, DISPLAY_ROWS};
use crate::matrix::Event;
use crate::{flash, rt};

use super::{alert, backlight, screen};

const PIXELS: usize = DISPLAY_ROWS * DISPLAY_COLS;
type Pixels = [[u8; 3]; PIXELS];

pub const MODES: u8 = 5;
const LEVELS: u8 = 4;
const SPEEDS: u8 = 5;

/// fw 1.13's data (its own addresses; docs/display-fw113.md).
const EYES: u32 = 0x1304_8E3C;
const EYES_ORDER: u32 = 0x1304_52C4;
const EYES_STEPS: u8 = 13;
const DINO_PTRS: u32 = 0x1304_8EE4;
const DINO_FRAMES: u8 = 24;
const RAIN_PTRS: u32 = 0x1304_8F44;
const RAIN_FRAMES: u8 = 30;
const BGR_LEN: usize = PIXELS * 3;
/// The user's pictures (flash offsets): the custom picture's record sector, the GIF frames, and the settings record
/// whose byte 59 counts the GIF frames.
const CUSTOM_SECTOR: u32 = 0xFC000;
const GIF: u32 = 0xFD000;
const RGB565_LEN: usize = PIXELS * 2;
const GIF_MAX: u8 = 32;
const SETTINGS_SECTOR: u32 = 0xF0000;
const SETTINGS_LEN: u32 = 0x40;
const GIF_COUNT_AT: u32 = 59;

/// Mode 3's frame interval (ms): start and slowest, fastest, and the step per key press and per `RAIN_SLOW_MS` idle.
const RAIN_SLOWEST: u8 = 140;
const RAIN_FASTEST: u8 = 20;
const RAIN_SLOW_MS: u8 = 100;
const LABEL_MS: u64 = 2000;
/// A frame at most this often (fw 1.13: every 20 ms).
const FRAME_MS: u64 = 20;
const MAX_CATCH_UP_MS: u64 = 100;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Settings {
    on: bool,
    mode: u8,
    level: u8,
    speed: u8,
    rainbow: bool,
    colour: u8,
    labels: bool,
}

/// fw 1.13's defaults (`C1E2`–`C1E9`), but off, and without labels.
const DEFAULT: Settings = Settings { on: false, mode: 1, level: 2, speed: 2, rainbow: true, colour: 0, labels: false };

struct State {
    set: Settings,
    /// `mtime` up to which time has been counted (whole ms), the ms within the current display tick, ticks since the
    /// mode's last step.
    stepped: u64,
    ms_in_tick: u8,
    ticks: u16,
    /// Mode 1: hue phase, the step within a picture, the place in the order; modes 2, 3, 5: the frame.
    phase: u8,
    hold: u8,
    frame: u8,
    /// Mode 3: the interval, ms since the last frame, ms of the current slow-down step; keys held.
    rain_interval: u8,
    rain_ms: u8,
    rain_slow: u8,
    held: u8,
    /// The label: the image, the `mtime` it goes, and the hue turn (one more per press).
    label: Option<(u8, u64)>,
    label_turn: u8,
    /// The user's pictures: the custom picture's record offset, the number of GIF frames.
    custom_at: Option<u32>,
    gif_frames: u8,
    /// A changed picture waits; the last frame's `mtime` and idle level; anything lit; a screen picture showed.
    dirty: bool,
    last_frame: u64,
    shown_level: u32,
    lit: bool,
    covered: bool,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    set: DEFAULT,
    stepped: 0,
    ms_in_tick: 0,
    ticks: 0,
    phase: 0,
    hold: 0,
    frame: 0,
    rain_interval: RAIN_SLOWEST,
    rain_ms: 0,
    rain_slow: 0,
    held: 0,
    label: None,
    label_turn: 0,
    custom_at: None,
    gif_frames: 0,
    dirty: true,
    last_frame: 0,
    shown_level: 0,
    lit: false,
    covered: false,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

fn ticks(ms: u64) -> u64 {
    ms * (rt::mtime_hz() / 1000) as u64
}

impl State {
    /// fw 1.13's mode set-up (`0x1301DDC2`).
    fn restart(&mut self) {
        (self.ticks, self.ms_in_tick, self.phase, self.hold, self.frame) = (0, 0, 0, 0, 0);
        (self.rain_interval, self.rain_ms, self.rain_slow) = (RAIN_SLOWEST, 0, 0);
        self.label = None;
        self.dirty = true;
    }

    fn changed(&mut self) {
        self.dirty = true;
        backlight::save_soon();
    }

    /// One millisecond of fw 1.13's display counters (display tick = max(speed, 1) ms) and its mode steps.
    fn step_ms(&mut self) {
        if self.set.mode == 3 {
            self.rain_ms = self.rain_ms.saturating_add(1);
            if self.rain_ms >= self.rain_interval {
                self.rain_ms = 0;
                self.frame = (self.frame + 1) % RAIN_FRAMES;
                self.dirty = true;
            } else if self.held == 0 {
                self.rain_slow += 1;
                if self.rain_slow >= RAIN_SLOW_MS {
                    self.rain_slow = 0;
                    self.rain_interval = (self.rain_interval + 2).min(RAIN_SLOWEST);
                }
            }
            return;
        }
        self.ms_in_tick += 1;
        if self.ms_in_tick < self.set.speed.max(1) {
            return;
        }
        self.ms_in_tick = 0;
        self.ticks += 1;
        match self.set.mode {
            1 if self.ticks >= 6 => {
                self.ticks = 0;
                if self.set.rainbow {
                    self.phase = self.phase.wrapping_sub(1);
                }
                if self.hold + 1 < 10 {
                    self.hold += 1;
                } else {
                    self.hold = 0;
                    self.frame = (self.frame + 1) % EYES_STEPS;
                }
                self.dirty = true;
            }
            2 if self.ticks >= 30 => {
                self.ticks = 0;
                self.frame = (self.frame + 1) % DINO_FRAMES;
                self.dirty = true;
            }
            5 if self.gif_frames > 1 && self.ticks >= 30 => {
                self.ticks = 0;
                self.frame = if self.frame + 1 >= self.gif_frames { 0 } else { self.frame + 1 };
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn animated(&self) -> bool {
        self.set.on
            && self.set.level > 0
            && match self.set.mode {
                1 | 2 | 3 => true,
                5 => self.gif_frames > 1,
                _ => false,
            }
    }
}

/// The settings as stored in the lighting's record: bit 15 set (written by 0.35 or later), 0 on, 1–3 mode, 4–6 level,
/// 7 rainbow, 8–10 speed, 11–13 colour, 14 labels.
#[inline(never)]
pub fn packed() -> u16 {
    with_state(|s| {
        let t = s.set;
        1 << 15
            | t.on as u16
            | (t.mode as u16) << 1
            | (t.level as u16) << 4
            | (t.rainbow as u16) << 7
            | (t.speed as u16) << 8
            | (t.colour as u16) << 11
            | (t.labels as u16) << 14
    })
}

/// At start-up, from the lighting's record (`None`: no record, or one from before 0.35): the settings, and where the
/// user's pictures are. Logs what it found.
#[inline(never)]
pub fn restore(stored: Option<u16>) {
    let set = stored.filter(|v| v & 1 << 15 != 0).and_then(|v| {
        let f = |shift: u16, bits: u16| (v >> shift & ((1 << bits) - 1)) as u8;
        let t = Settings {
            on: f(0, 1) != 0,
            mode: f(1, 3),
            level: f(4, 3),
            rainbow: f(7, 1) != 0,
            speed: f(8, 3),
            colour: f(11, 3),
            labels: f(14, 1) != 0,
        };
        (t.mode <= MODES && t.level <= LEVELS && t.speed < SPEEDS).then_some(t)
    });
    let custom_at = last_record(CUSTOM_SECTOR, RGB565_LEN as u32);
    let gif_frames = last_record(SETTINGS_SECTOR, SETTINGS_LEN)
        .and_then(|at| {
            let mut n = [0u8];
            flash::read_raw(SETTINGS_SECTOR + at + GIF_COUNT_AT, &mut n).ok().map(|_| n[0])
        })
        .filter(|&n| n != 0xFF)
        .map_or(0, |n| n.min(GIF_MAX));
    with_state(|s| {
        s.set = set.unwrap_or(DEFAULT);
        s.custom_at = custom_at;
        s.gif_frames = gif_frames;
        s.stepped = rt::mtime();
        s.restart();
    });
    let mut l = Line::new();
    let _ = write!(l, "display: {}; custom picture ", Text(&with_state(|s| s.set)));
    let _ = match custom_at {
        Some(at) => write!(l, "at {:#x}", CUSTOM_SECTOR + at),
        None => write!(l, "none"),
    };
    let _ = write!(l, ", {gif_frames} GIF frame(s)");
    console::log_line(&l);
}

/// The offset of the last written record of an append-log sector of fw 1.13 (`size`-byte records from its start).
fn last_record(sector: u32, size: u32) -> Option<u32> {
    let mut last = None;
    let mut head = [0u8; 4];
    let mut at = 0;
    while at + size <= flash::SECTOR {
        // A record is written whole; its first bytes tell (a picture's first pixels may be white `FF FF`, so check
        // the whole record when they read erased).
        flash::read_raw(sector + at, &mut head).ok()?;
        let used = head != [0xFF; 4] || {
            let mut buf = [0u8; 64];
            (0..size).step_by(64).any(|o| {
                let n = (size - o).min(64) as usize;
                flash::read_raw(sector + at + o, &mut buf[..n]).is_ok() && buf[..n].iter().any(|&b| b != 0xFF)
            })
        };
        if used {
            last = Some(at);
        }
        at += size;
    }
    last
}

/// For the emulator's check (`LED_SELFTEST` 9 and 11 in main.rs): the display on in `mode` at level 4 with its first
/// frame drawn at once, at full idle brightness (RAM only, nothing saved).
#[inline(never)]
pub fn selftest(mode: u8) {
    with_state(|s| {
        s.set = Settings { on: true, mode, level: LEVELS, ..DEFAULT };
        s.restart();
        s.dirty = false;
        s.last_frame = rt::mtime();
    });
    render(256);
}

/// Something of the display is lit by the modes.
pub fn lit() -> bool {
    with_state(|s| s.lit)
}

/// Every matrix event: the key labels and mode 3's speed.
#[inline(never)]
pub fn key_event(e: &Event) {
    let index = e.row as usize * DISPLAY_COLS + e.col as usize;
    with_state(|s| {
        if e.down {
            s.held = s.held.saturating_add(1);
        } else {
            s.held = s.held.saturating_sub(1);
        }
        if !e.down || !s.set.on {
            return;
        }
        if s.set.mode == 3 {
            if s.rain_interval > RAIN_FASTEST + 1 {
                s.rain_interval -= 2;
            }
            s.rain_slow = 0;
        } else if s.set.labels && index < VENDOR_IMAGE_COUNT {
            let now = rt::mtime();
            let until = match s.label {
                Some((_, until)) if now < until => until,
                _ => now + ticks(LABEL_MS),
            };
            s.label = Some((index as u8, until));
            s.label_turn = s.label_turn.wrapping_add(1);
            s.dirty = true;
        }
    });
}

/// A vendor function key: the display's (`keymap::VENDOR_DISPLAY_*`); others are ignored.
#[inline(never)]
pub fn vendor_key(func: u8, down: bool) {
    let mut l = Line::new();
    with_state(|s| {
        let t = &mut s.set;
        let before = *t;
        match (func, down) {
            (VENDOR_DISPLAY_TOGGLE, false) => {
                t.on = !t.on;
                if t.on && t.level == 0 {
                    t.level = LEVELS;
                }
            }
            (VENDOR_DISPLAY_MODE, false) if t.on => t.mode = if t.mode >= MODES { 0 } else { t.mode + 1 },
            (VENDOR_DISPLAY_COLOUR, true) if t.on && t.mode != 0 && t.mode != 3 => {
                if t.rainbow {
                    (t.rainbow, t.colour) = (false, 0);
                } else if t.colour >= 7 {
                    t.rainbow = true;
                } else {
                    t.colour += 1;
                }
            }
            (VENDOR_DISPLAY_UP, true) if t.on => t.level = (t.level + 1).min(LEVELS),
            (VENDOR_DISPLAY_DOWN, true) if t.on => t.level = t.level.saturating_sub(1),
            (VENDOR_DISPLAY_FASTER, true) if t.on => t.speed = t.speed.saturating_sub(1),
            (VENDOR_DISPLAY_SLOWER, true) if t.on => t.speed = (t.speed + 1).min(SPEEDS - 1),
            (VENDOR_DISPLAY_LABELS, false) => t.labels = !t.labels,
            _ => return,
        }
        let after = *t;
        if after == before {
            return;
        }
        if after.mode != before.mode || after.on != before.on {
            s.restart();
        }
        s.changed();
        let _ = write!(l, "display: {}", Text(&after));
    });
    if !l.as_bytes().is_empty() {
        console::log_line(&l);
    }
}

/// When the polling loop must run again for the next frame (`u64::MAX`: nothing to do).
#[inline(never)]
pub fn wake_at() -> u64 {
    let Some((dirty, last_frame, label_until, animating, lit, shown_level)) = with_state(|s| {
        if !s.set.on && !s.lit {
            return None;
        }
        Some((s.dirty, s.last_frame, s.label.map(|(_, u)| u), s.lit && s.animated(), s.lit, s.shown_level))
    }) else {
        return u64::MAX;
    };
    if screen::active() {
        return u64::MAX;
    }
    let mut wake = u64::MAX;
    if dirty {
        wake = wake.min((last_frame + ticks(FRAME_MS)).max(led::ready_at()));
    }
    if let Some(until) = label_until {
        wake = wake.min(until);
    }
    if animating {
        wake = wake.min((last_frame + ticks(FRAME_MS)).max(led::ready_at()));
    } else if lit {
        wake = wake.min(backlight::idle_wake_at(shown_level, last_frame, FRAME_MS));
    }
    wake
}

/// From the polling loop, on every pass: nothing while the display is off and dark; else `step`.
#[inline(never)]
pub fn poll() {
    if with_state(|s| s.set.on || s.lit) {
        step();
    }
}

/// Count the elapsed milliseconds, and send a changed picture at most every `FRAME_MS` when the chain is ready and no
/// screen picture covers the display. In XIP like the effects: it runs only while the display is in use.
#[inline(never)]
fn step() {
    let now = rt::mtime();
    let covered = screen::active();
    let level = backlight::idle_brightness();
    let draw = with_state(|s| {
        let ms = ticks(1).max(1);
        let gap = now.saturating_sub(s.stepped);
        let n = if gap < ms { 0 } else { gap / ms };
        s.stepped = if n > MAX_CATCH_UP_MS { now } else { s.stepped + n * ms };
        if s.set.on && level > 0 {
            for _ in 0..n.min(MAX_CATCH_UP_MS) {
                s.step_ms();
            }
        }
        if s.label.is_some_and(|(_, until)| now >= until) {
            s.label = None;
            s.dirty = true;
        }
        if s.covered && !covered {
            s.dirty = true;
        }
        s.covered = covered;
        if level != s.shown_level && (s.lit || s.set.on) {
            s.dirty = true;
        }
        let want = s.dirty && !covered && now.saturating_sub(s.last_frame) >= ticks(FRAME_MS);
        (want && led::ready()).then(|| {
            s.dirty = false;
            s.last_frame = now;
            s.shown_level = level;
            s.lit || s.set.on
        })
    });
    if draw == Some(true) {
        render(level);
    }
}

/// Compose and send the display's picture now (`level`: the idle brightness in 256ths).
#[inline(never)]
fn render(level: u32) {
    let mut px: Pixels = [[0; 3]; PIXELS];
    let s = with_state(|s| Snapshot {
        set: s.set,
        phase: s.phase,
        frame: s.frame,
        label: s.label.map(|(n, _)| n),
        turn: s.label_turn,
        custom_at: s.custom_at,
    });
    if s.set.on && level > 0 {
        compose(&s, &mut px);
        // fw 1.13's display brightness (0–80) and the idle dimming.
        let bri = 20 * s.set.level as u32 * level / 256;
        for p in px.iter_mut() {
            *p = p.map(|c| (c as u32 * bri >> 8) as u8);
        }
    }
    let lit = px.iter().any(|p| *p != [0; 3]);
    led::set_display_rgb(&px, alert::shown().then_some(0));
    let was = with_state(|st| core::mem::replace(&mut st.lit, lit));
    if lit {
        led::show();
    } else if was {
        backlight::release();
    }
}

struct Snapshot {
    set: Settings,
    phase: u8,
    frame: u8,
    label: Option<u8>,
    turn: u8,
    custom_at: Option<u32>,
}

/// The picture at full brightness (fw 1.13's values 0–255; scaled by the caller).
fn compose(s: &Snapshot, px: &mut Pixels) {
    let fixed = COLOURS[s.set.colour as usize % 8];
    if let Some(n) = s.label {
        // `0x3000800A`: the fixed colour, or a hue per pixel from column · 16, moving 12 on with each press.
        if let Ok(image) = display::vendor_image(n as usize) {
            mono(&image, px, |_, c| {
                if s.set.rainbow { effects::wheel((c as u8 * 16).wrapping_add(s.turn.wrapping_mul(12))) } else { fixed }
            });
        }
        return;
    }
    match s.set.mode {
        1 => {
            let mut order = [0u8; 1];
            if display::vendor_bytes(EYES_ORDER + s.frame as u32, &mut order).is_err() {
                return;
            }
            let Ok(image) = display::vendor_mono(EYES + 24 * order[0] as u32) else { return };
            mono(&image, px, |r, _| {
                if s.set.rainbow {
                    effects::wheel(s.phase.wrapping_add(8 * r as u8))
                } else {
                    // fw 1.13: the breathing curve at 4 · row (wrapping after 126), as `p` stays 0 without the wheel.
                    let b = effects::breath((4 * r as u8) % 127) as u32;
                    fixed.map(|c| (c as u32 * b >> 8) as u8)
                }
            });
        }
        2 => bgr(DINO_PTRS, s.frame, px),
        3 => bgr(RAIN_PTRS, s.frame, px),
        4 => {
            if let Some(at) = s.custom_at {
                rgb565(CUSTOM_SECTOR + at, px);
            }
        }
        5 => rgb565(GIF + s.frame as u32 * RGB565_LEN as u32, px),
        _ => {}
    }
}

fn mono(image: &display::Image, px: &mut Pixels, colour: impl Fn(usize, usize) -> [u8; 3]) {
    for (r, bits) in image.iter().enumerate() {
        for c in 0..DISPLAY_COLS {
            if bits >> c & 1 != 0 {
                px[r * DISPLAY_COLS + c] = colour(r, c);
            }
        }
    }
}

/// A frame of 576 bytes, B, G, R per pixel, behind pointer `n` of the table at `ptrs`.
fn bgr(ptrs: u32, n: u8, px: &mut Pixels) {
    let mut p = [0u8; 4];
    if display::vendor_bytes(ptrs + 4 * n as u32, &mut p).is_err() {
        return;
    }
    let mut buf = [0u8; BGR_LEN];
    if display::vendor_bytes(u32::from_le_bytes(p), &mut buf).is_err() {
        return;
    }
    for (o, i) in px.iter_mut().zip(buf.chunks_exact(3)) {
        *o = [i[2], i[1], i[0]];
    }
}

/// A picture of 192 RGB565 pixels (u16 LE) at flash offset `at`, expanded as fw 1.13 does.
fn rgb565(at: u32, px: &mut Pixels) {
    let mut buf = [0u8; RGB565_LEN];
    if flash::read_raw(at, &mut buf).is_err() {
        return;
    }
    for (o, i) in px.iter_mut().zip(buf.chunks_exact(2)) {
        let v = u16::from_le_bytes([i[0], i[1]]);
        *o = [(v >> 8) as u8 & 0xF8, (v >> 5 << 2) as u8, (v << 3) as u8];
    }
}

/// The settings for the log and the console.
struct Text<'a>(&'a Settings);

impl core::fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let t = self.0;
        write!(f, "{}, mode {} level {} speed {} colour ", if t.on { "on" } else { "off" }, t.mode, t.level, t.speed)?;
        if t.rainbow { write!(f, "rainbow")? } else { write!(f, "{}", t.colour)? }
        write!(f, ", labels {}", if t.labels { "on" } else { "off" })
    }
}

const USAGE: &str =
    "usage: display [on|off|mode 0-5|level 0-4|speed 0-4|colour 0-7|colour rainbow|labels on|off]";

/// Console `display`: the settings, or change one (as the keys do; saved like them).
pub async fn command(args: &str) {
    let mut w = args.split_ascii_whitespace();
    let (a, b) = (w.next(), w.next());
    let num = |max: u8| b.and_then(|v| v.parse::<u8>().ok()).filter(|&v| v <= max);
    let ok = with_state(|s| {
        let before = s.set;
        let t = &mut s.set;
        match (a, b) {
            (None, _) => {}
            (Some("on"), None) => t.on = true,
            (Some("off"), None) => t.on = false,
            (Some("mode"), _) if num(MODES).is_some() => t.mode = num(MODES).unwrap_or(0),
            (Some("level"), _) if num(LEVELS).is_some() => t.level = num(LEVELS).unwrap_or(0),
            (Some("speed"), _) if num(SPEEDS - 1).is_some() => t.speed = num(SPEEDS - 1).unwrap_or(0),
            (Some("colour"), Some("rainbow")) => t.rainbow = true,
            (Some("colour"), _) if num(7).is_some() => (t.rainbow, t.colour) = (false, num(7).unwrap_or(0)),
            (Some("labels"), Some(v @ ("on" | "off"))) => t.labels = v == "on",
            _ => return false,
        }
        let after = s.set;
        if after != before {
            if after.mode != before.mode || after.on != before.on {
                s.restart();
            }
            s.changed();
        }
        true
    });
    if !ok {
        return outln!("{USAGE}");
    }
    let (set, at, n) = with_state(|s| (s.set, s.custom_at, s.gif_frames));
    outln!("display: {}", Text(&set));
    match at {
        Some(at) => outln!("custom picture at {:#x}, {n} GIF frame(s) at {GIF:#x}", CUSTOM_SECTOR + at),
        None => outln!("no custom picture, {n} GIF frame(s) at {GIF:#x}"),
    }
}
