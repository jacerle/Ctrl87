//! Dynamic **Display Slots** playback and **Key Labels** on the 16 × 12 display, read exclusively from the validated
//! Bank B **Asset Partition** (`assets.rs`, `docs/asset-partition.md`).
//!
//! - **Slots:** `0` = dark/off, `1..=slot_count` = loaded **Display Slots** (`Mono`, `Rgb565`, or `Rgb888`) with
//!   per-frame millisecond delays, optional frame-order tables, `MONO_GRADIENT` (vertical breathing gradient /
//!   scrolling rainbow rows), and `REACTIVE_SPEED` (typing-reactive speedup that suppresses key labels).
//! - **Keys:** Fn+PgDn on/off, display button (3,12) next slot (`0..=slot_count`), Fn+PgUp next colour (8 fixed
//!   colours + rainbow), Fn+Ins/Fn+Del brightness (levels 0–4), Fn+Home/Fn+End speed (0–4, default 2 = 1× nominal),
//!   Fn+display button key labels on/off.
//! - **Persistence:** stored in the lighting settings record (`0x6F000`, format 3) with an 8-bit slot index (up to 255
//!   slots) and backward-compatible decoding of format 2's 3-bit mode field.

#[cfg(feature = "feat-display")]
mod imp {
use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;

use crate::assets::{self, FLAG_MONO_GRADIENT, FLAG_REACTIVE_SPEED, SlotDescriptor, SlotEncoding};
use crate::backlight_cfg::{
    BRIGHTNESS_LEVELS, brightness_for_level, idle_cap, legacy_display_level, popup_brightness as popup_bri_for_level,
    scale_channel, to_legacy_display_level,
};
use crate::console::{self, Line};
use crate::display::{self, KEY_LABEL_COUNT};
use crate::effects::{self, COLOURS};
use crate::keymap::{
    VENDOR_DISPLAY_COLOUR, VENDOR_DISPLAY_DOWN, VENDOR_DISPLAY_FASTER, VENDOR_DISPLAY_LABELS, VENDOR_DISPLAY_MODE,
    VENDOR_DISPLAY_SLOWER, VENDOR_DISPLAY_TOGGLE, VENDOR_DISPLAY_UP,
};
use crate::led::{self, DISPLAY_COLS, DISPLAY_ROWS};
use crate::matrix::Event;
use crate::rt;

#[cfg(feature = "feat-spectrum")]
use super::super::spectrum_fx;
use super::super::{alert, backlight, screen};

const PIXELS: usize = DISPLAY_ROWS * DISPLAY_COLS;
type Pixels = [[u8; 3]; PIXELS];

const LEVELS: u8 = BRIGHTNESS_LEVELS;
const LEGACY_LEVELS: u8 = 4;
const SPEEDS: u8 = 5;

const RGB565_LEN: usize = PIXELS * 2;
const RGB888_LEN: usize = PIXELS * 3;
const MONO_LEN: usize = DISPLAY_ROWS * 2;

/// `REACTIVE_SPEED` minimum interval (ms) and idle slow-down period (ms).
const REACTIVE_FASTEST: u16 = 20;
const REACTIVE_SLOW_MS: u8 = 100;
const LABEL_MS: u64 = 2000;
/// A frame at most this often (50 fps).
const FRAME_MS: u64 = 20;
const MAX_CATCH_UP_MS: u64 = 100;
/// Fallback delay (ms) for multi-frame slots whose per-step and default delays are both 0.
const MIN_STEP_DELAY_MS: u16 = 16;
/// Live audio spectrum: max bar level (`12 rows * 8 sub-levels`), idle timeout, and peak decay period (ms).
#[cfg(feature = "feat-spectrum")]
const SPEC_MAX_LEVEL: u8 = (DISPLAY_ROWS * 8) as u8;
#[cfg(feature = "feat-spectrum")]
const SPEC_TIMEOUT_MS: u64 = 2000;
#[cfg(feature = "feat-spectrum")]
const SPEC_PEAK_DECAY_MS: u8 = 120;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Settings {
    on: bool,
    slot: u8,
    level: u8,
    speed: u8,
    rainbow: bool,
    colour: u8,
    labels: bool,
}

const DEFAULT: Settings = Settings { on: false, slot: 1, level: 8, speed: 2, rainbow: true, colour: 0, labels: false };

struct State {
    set: Settings,
    slot_count: u8,
    desc: Option<SlotDescriptor>,
    /// `mtime` up to which time has been counted (whole ms).
    stepped: u64,
    /// Elapsed ms on the current animation step, and current step's nominal delay (ms).
    step_ms: u32,
    cur_delay_ms: u16,
    /// Current playback step (`0..step_count`).
    step: u16,
    /// `MONO_GRADIENT` rainbow scroll tick accumulator (ms) and hue phase.
    phase_ms: u8,
    phase: u8,
    /// `REACTIVE_SPEED` current interval (ms), idle slow-down counter (ms), and held-key count.
    reactive_interval: u16,
    reactive_slow: u8,
    held: u8,
    /// Key label overlay: `(key_index, expire_mtime)` and hue turn counter.
    label: Option<(u8, u64)>,
    label_turn: u8,
    /// Live host-streamed 16-band audio spectrum overlay (`spec_until == 0` when inactive).
    #[cfg(feature = "feat-spectrum")]
    spec_until: u64,
    #[cfg(feature = "feat-spectrum")]
    spec_style: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_theme: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_bars: [u8; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peaks: [u8; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peak_ms: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_meta: spectrum_fx::Meta,
    /// Render bookkeeping.
    dirty: bool,
    last_frame: u64,
    shown_level: u32,
    lit: bool,
    covered: bool,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    set: DEFAULT,
    slot_count: 0,
    desc: None,
    stepped: 0,
    step_ms: 0,
    cur_delay_ms: 0,
    step: 0,
    phase_ms: 0,
    phase: 0,
    reactive_interval: 140,
    reactive_slow: 0,
    held: 0,
    label: None,
    label_turn: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_until: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_style: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_theme: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_bars: [0; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peaks: [0; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peak_ms: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_meta: spectrum_fx::Meta::ZERO,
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

fn step_delay_ms(desc: &assets::SlotDescriptor, step: u16) -> u16 {
    let d = assets::slot_step_delay_ms(desc, step);
    if d != 0 {
        d
    } else if desc.default_delay_ms != 0 {
        desc.default_delay_ms
    } else {
        MIN_STEP_DELAY_MS
    }
}

fn scaled_delay_ms(nominal_ms: u16, speed: u8) -> u32 {
    ((nominal_ms as u32) * (speed.max(1) as u32) / 2).max(1)
}

impl State {
    fn load_slot_descriptor(&mut self) {
        self.desc = if self.set.slot == 0 { None } else { assets::slot_descriptor(self.set.slot) };
    }

    fn restart(&mut self) {
        self.load_slot_descriptor();
        self.step_ms = 0;
        self.step = 0;
        self.phase_ms = 0;
        self.phase = 0;
        self.reactive_slow = 0;
        self.label = None;
        if let Some(desc) = self.desc {
            self.cur_delay_ms = step_delay_ms(&desc, 0);
            self.reactive_interval = desc.default_delay_ms.max(REACTIVE_FASTEST);
        } else {
            self.cur_delay_ms = 0;
            self.reactive_interval = 140;
        }
        self.dirty = true;
    }

    fn changed(&mut self) {
        self.dirty = true;
        backlight::save_soon();
    }

    fn is_reactive(&self) -> bool {
        self.desc.is_some_and(|d| d.flags & FLAG_REACTIVE_SPEED != 0)
    }

    /// Advance animation timers by 1 ms.
    fn step_ms(&mut self) {
        #[cfg(feature = "feat-spectrum")]
        if self.spec_until != 0 {
            self.spec_peak_ms = self.spec_peak_ms.saturating_add(1);
            if self.spec_peak_ms >= SPEC_PEAK_DECAY_MS {
                self.spec_peak_ms = 0;
                for c in 0..DISPLAY_COLS {
                    let bar_rows = self.spec_bars[c].saturating_add(7) / 8;
                    if self.spec_peaks[c] > bar_rows {
                        self.spec_peaks[c] -= 1;
                        self.dirty = true;
                    }
                }
            }
            if (spectrum_fx::uses_keyboard_theme(self.spec_style, self.spec_theme) && self.set.rainbow)
                || spectrum_fx::is_self_animated(self.spec_style)
            {
                self.phase_ms = self.phase_ms.saturating_add(1);
                if self.phase_ms >= 20 {
                    self.phase_ms = 0;
                    self.phase = self.phase.wrapping_add(1);
                    self.dirty = true;
                }
            }
            return;
        }
        let Some(desc) = self.desc else {
            return;
        };
        let steps = desc.step_count();

        if desc.flags & FLAG_REACTIVE_SPEED != 0 {
            self.step_ms = self.step_ms.saturating_add(1);
            if self.step_ms >= self.reactive_interval as u32 {
                self.step_ms = 0;
                if steps > 1 {
                    self.step = (self.step + 1) % steps;
                }
                self.dirty = true;
            } else if self.held == 0 {
                self.reactive_slow += 1;
                if self.reactive_slow >= REACTIVE_SLOW_MS {
                    self.reactive_slow = 0;
                    let slowest = desc.default_delay_ms.max(REACTIVE_FASTEST);
                    self.reactive_interval = (self.reactive_interval + 2).min(slowest);
                }
            }
            return;
        }

        // Scroll rainbow rows for Mono gradient slots (every 6 display ticks = 6 * max(speed, 1) ms).
        if desc.flags & FLAG_MONO_GRADIENT != 0 && self.set.rainbow {
            self.phase_ms = self.phase_ms.saturating_add(1);
            let tick_ms = 6u8.saturating_mul(self.set.speed.max(1));
            if self.phase_ms >= tick_ms {
                self.phase_ms = 0;
                self.phase = self.phase.wrapping_sub(1);
                self.dirty = true;
            }
        }

        if steps > 1 {
            let target = scaled_delay_ms(self.cur_delay_ms, self.set.speed);
            self.step_ms = self.step_ms.saturating_add(1);
            if self.step_ms >= target {
                self.step_ms = 0;
                self.step = (self.step + 1) % steps;
                self.cur_delay_ms = step_delay_ms(&desc, self.step);
                self.dirty = true;
            }
        }
    }

    fn animated(&self) -> bool {
        if !self.set.on || self.set.level == 0 {
            return false;
        }
        #[cfg(feature = "feat-spectrum")]
        if self.spec_until != 0 {
            return (spectrum_fx::uses_keyboard_theme(self.spec_style, self.spec_theme) && self.set.rainbow)
                || spectrum_fx::is_self_animated(self.spec_style)
                || self.spec_peaks.iter().zip(self.spec_bars.iter()).any(|(&p, &b)| p > b.saturating_add(7) / 8);
        }
        let Some(desc) = self.desc else {
            return false;
        };
        if desc.flags & FLAG_REACTIVE_SPEED != 0 {
            return true;
        }
        if desc.flags & FLAG_MONO_GRADIENT != 0 && self.set.rainbow {
            return true;
        }
        desc.step_count() > 1
    }
}

/// Settings for the lighting record (format 6):
/// - `u16` flags: bit 15 set, 0 on, 1–3 legacy 3-bit slot (clamped to 0..7), 4–6 legacy 3-bit level (0..=4),
///   7 rainbow, 8–10 speed, 11–13 colour, 14 labels;
/// - `u8` slot: full 8-bit active Display Slot index (`0..=255`);
/// - `u8` level: full 10-step perceptual display brightness level (`0..=10`).
#[inline(never)]
pub fn packed() -> (u16, u8, u8) {
    with_state(|s| {
        let t = s.set;
        let flags = 1 << 15
            | t.on as u16
            | ((t.slot.min(7)) as u16) << 1
            | (to_legacy_display_level(t.level) as u16) << 4
            | (t.rainbow as u16) << 7
            | (t.speed as u16) << 8
            | (t.colour as u16) << 11
            | (t.labels as u16) << 14;
        (flags, t.slot, t.level)
    })
}

/// Channel brightness (`1..=0x10`) for status popups (`screen.rs`) and crash alert (`alert.rs`), following display level.
pub fn popup_brightness() -> u8 {
    with_state(|s| popup_bri_for_level(s.set.level))
}

/// At start-up, restore display settings from the lighting record (`None`: no record, or format 1) and clamp the
/// active slot to the validated Bank B Asset Partition's `slot_count`.
#[inline(never)]
pub fn restore(stored: Option<(u16, Option<u8>, Option<u8>)>) {
    let slot_count = assets::slot_count();
    let set = stored.filter(|(v, _, _)| v & (1 << 15) != 0).and_then(|(v, slot_opt, level_opt)| {
        let f = |shift: u16, bits: u16| (v >> shift & ((1 << bits) - 1)) as u8;
        let slot = slot_opt.unwrap_or_else(|| f(1, 3));
        let level = match level_opt {
            Some(l) if l <= LEVELS => l,
            Some(_) => return None,
            None => {
                let raw = f(4, 3);
                if raw > LEGACY_LEVELS {
                    return None;
                }
                legacy_display_level(raw)
            }
        };
        let t = Settings {
            on: f(0, 1) != 0,
            slot,
            level,
            rainbow: f(7, 1) != 0,
            speed: f(8, 3),
            colour: f(11, 3),
            labels: f(14, 1) != 0,
        };
        (t.speed < SPEEDS).then_some(t)
    });

    let mut restored = set.unwrap_or(DEFAULT);
    // If saved slot exceeds available slots in the new Asset Partition, fall back to slot 1 (or 0 if none).
    if slot_count == 0 {
        restored.slot = 0;
    } else if restored.slot > slot_count {
        restored.slot = 1;
    }

    with_state(|s| {
        s.slot_count = slot_count;
        s.set = restored;
        s.stepped = rt::mtime();
        s.restart();
    });
    let mut l = Line::new();
    let _ = write!(l, "display: {} ({slot_count} slot(s) in bank B)", Text(&with_state(|s| s.set)));
    console::log_line(&l);
}

/// For the emulator's check (`LED_SELFTEST` 9/11/13/15 in `app/mod.rs`): display on in `slot` at level 4 with its first
/// frame drawn at once, at full idle brightness (RAM only, nothing saved).
#[inline(never)]
pub fn selftest(slot: u8) {
    with_state(|s| {
        s.slot_count = assets::slot_count();
        s.set = Settings { on: true, slot, level: LEVELS, ..DEFAULT };
        s.restart();
        s.dirty = false;
        s.last_frame = rt::mtime();
    });
    render(256, false);
}

/// Something of the display is lit by the Display Slots or Key Labels.
pub fn lit() -> bool {
    with_state(|s| s.lit)
}

/// Every matrix event: Key Labels and `REACTIVE_SPEED` speedup.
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
        if s.is_reactive() {
            if s.reactive_interval > REACTIVE_FASTEST + 1 {
                s.reactive_interval -= 2;
            }
            s.reactive_slow = 0;
        } else if s.set.labels && index < KEY_LABEL_COUNT {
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
        let max_slot = s.slot_count;
        let reactive = s.is_reactive();
        let t = &mut s.set;
        let before = *t;
        match (func, down) {
            (VENDOR_DISPLAY_TOGGLE, false) => {
                t.on = !t.on;
                if t.on && t.level == 0 {
                    t.level = LEVELS;
                }
            }
            (VENDOR_DISPLAY_MODE, false) if t.on => {
                t.slot = if max_slot == 0 || t.slot >= max_slot { 0 } else { t.slot + 1 };
            }
            (VENDOR_DISPLAY_COLOUR, true) if t.on && t.slot != 0 && !reactive => {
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
        if after.slot != before.slot || after.on != before.on {
            s.restart();
        }
        s.changed();
        let _ = write!(l, "display: {}", Text(&after));
    });
    if !l.as_bytes().is_empty() {
        console::log_line(&l);
    }
}

/// Update the live 16-band audio spectrum overlay (`bars[c]` in `0..=96`, 8 sub-levels per row).
/// Automatically times out back to the active Bank B slot after `SPEC_TIMEOUT_MS` without updates.
#[cfg(feature = "feat-spectrum")]
#[inline(never)]
pub fn set_spectrum(style: u8, theme: u8, bars: &[u8; DISPLAY_COLS], meta: [u8; 4]) {
    let until = rt::mtime() + ticks(SPEC_TIMEOUT_MS);
    let (style, theme) = spectrum_fx::normalize_style_theme(style, theme);
    let meta = spectrum_fx::Meta::from_bytes_or_bars(meta, bars);
    with_state(|s| {
        s.spec_until = until;
        s.spec_style = style.min(spectrum_fx::MAX_STYLE);
        s.spec_theme = theme;
        s.spec_meta = meta;
        for c in 0..DISPLAY_COLS {
            let v = bars[c].min(SPEC_MAX_LEVEL);
            s.spec_bars[c] = v;
            let rows = v.saturating_add(7) / 8;
            if rows > s.spec_peaks[c] {
                s.spec_peaks[c] = rows;
            }
        }
        s.dirty = true;
    });
}

#[cfg(not(feature = "feat-spectrum"))]
pub fn set_spectrum(_style: u8, _theme: u8, _bars: &[u8; DISPLAY_COLS], _meta: [u8; 4]) {}

/// Immediately end the live audio spectrum overlay and return to the active Bank B slot.
#[cfg(feature = "feat-spectrum")]
#[inline(never)]
pub fn clear_spectrum() {
    with_state(|s| {
        if s.spec_until != 0 {
            s.spec_until = 0;
            s.spec_peaks = [0; DISPLAY_COLS];
            s.dirty = true;
        }
    });
}

#[cfg(not(feature = "feat-spectrum"))]
pub fn clear_spectrum() {}

/// When the polling loop must run again for the next frame (`u64::MAX`: nothing to do).
#[inline(never)]
pub fn wake_at() -> u64 {
    let Some((dirty, last_frame, label_until, spec_until, animating, lit, shown_level)) = with_state(|s| {
        if !s.set.on && !s.lit {
            return None;
        }
        #[cfg(feature = "feat-spectrum")]
        let spec_until = (s.spec_until != 0).then_some(s.spec_until);
        #[cfg(not(feature = "feat-spectrum"))]
        let spec_until: Option<u64> = None;
        Some((
            s.dirty,
            s.last_frame,
            s.label.map(|(_, u)| u),
            spec_until,
            s.lit && s.animated(),
            s.lit,
            s.shown_level,
        ))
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
    if let Some(until) = spec_until {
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

#[inline(never)]
fn step() {
    let now = rt::mtime();
    let covered = screen::active();
    let (level, turning_off) = backlight::idle_level();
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
        #[cfg(feature = "feat-spectrum")]
        if s.spec_until != 0 && now >= s.spec_until {
            s.spec_until = 0;
            s.spec_peaks = [0; DISPLAY_COLS];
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
            #[cfg(feature = "feat-spectrum")]
            if s.spec_until != 0 {
                spectrum_fx::step_fx(s.spec_style, &s.spec_bars, s.spec_meta);
            }
            s.dirty = false;
            s.last_frame = now;
            s.shown_level = level;
            s.lit || s.set.on
        })
    });
    if draw == Some(true) {
        render(level, turning_off);
    }
}

#[inline(never)]
fn render(level: u32, turning_off: bool) {
    let mut px: Pixels = [[0; 3]; PIXELS];
    let s = with_state(|s| Snapshot {
        set: s.set,
        desc: s.desc,
        phase: s.phase,
        step: s.step,
        label: s.label.map(|(n, _)| n),
        turn: s.label_turn,
        #[cfg(feature = "feat-spectrum")]
        spec_active: s.spec_until != 0,
        #[cfg(feature = "feat-spectrum")]
        spec_style: s.spec_style,
        #[cfg(feature = "feat-spectrum")]
        spec_theme: s.spec_theme,
        #[cfg(feature = "feat-spectrum")]
        spec_bars: s.spec_bars,
        #[cfg(feature = "feat-spectrum")]
        spec_peaks: s.spec_peaks,
        #[cfg(feature = "feat-spectrum")]
        spec_meta: s.spec_meta,
    });
    if s.set.on && level > 0 && s.set.level > 0 {
        compose(&s, &mut px);
        let cap = idle_cap(brightness_for_level(s.set.level), level, turning_off);
        for p in px.iter_mut() {
            *p = p.map(|c| scale_channel(c, cap));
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
    desc: Option<SlotDescriptor>,
    phase: u8,
    step: u16,
    label: Option<u8>,
    turn: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_active: bool,
    #[cfg(feature = "feat-spectrum")]
    spec_style: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_theme: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_bars: [u8; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peaks: [u8; DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_meta: spectrum_fx::Meta,
}

#[cfg(feature = "feat-spectrum")]
#[inline(never)]
fn draw_spectrum(s: &Snapshot, px: &mut Pixels, fixed: [u8; 3]) {
    spectrum_fx::draw_display(
        s.spec_style,
        s.spec_theme,
        &s.spec_bars,
        &s.spec_peaks,
        s.spec_meta,
        s.set.rainbow,
        s.phase,
        fixed,
        px,
    );
}

fn compose(s: &Snapshot, px: &mut Pixels) {
    let fixed = COLOURS[s.set.colour as usize % 8];
    #[cfg(feature = "feat-spectrum")]
    if s.spec_active {
        draw_spectrum(s, px, fixed);
        return;
    }
    if let Some(n) = s.label {
        if let Ok(image) = display::key_label(n as usize) {
            draw_mono(&image, px, s.set.rainbow, s.turn.wrapping_mul(12), true, fixed);
        }
        return;
    }
    let Some(desc) = s.desc else {
        return;
    };
    let frame_idx = assets::slot_frame_index(&desc, s.step) as u32;
    let frame_off = desc.data_off + frame_idx * desc.encoding.frame_bytes();
    let mut buf = [0u8; RGB888_LEN];
    let len = desc.encoding.frame_bytes() as usize;
    if assets::read_bytes(frame_off, &mut buf[..len]).is_err() {
        return;
    }
    match desc.encoding {
        SlotEncoding::Mono => {
            let mut image = [0u16; DISPLAY_ROWS];
            for (row, pair) in image.iter_mut().zip(buf[..MONO_LEN].chunks_exact(2)) {
                *row = u16::from_le_bytes([pair[0], pair[1]]);
            }
            draw_mono(&image, px, s.set.rainbow, s.phase, false, fixed);
        }
        SlotEncoding::Rgb565 => {
            for (o, i) in px.iter_mut().zip(buf[..RGB565_LEN].chunks_exact(2)) {
                let v = u16::from_le_bytes([i[0], i[1]]);
                *o = [(v >> 8) as u8 & 0xF8, (v >> 5 << 2) as u8, (v << 3) as u8];
            }
        }
        SlotEncoding::Rgb888 => {
            for (o, i) in px.iter_mut().zip(buf.chunks_exact(3)) {
                *o = [i[0], i[1], i[2]];
            }
        }
    }
}

#[inline(never)]
fn draw_mono(
    image: &display::Image,
    px: &mut Pixels,
    rainbow: bool,
    phase: u8,
    by_col: bool,
    fixed: [u8; 3],
) {
    for (r, bits) in image.iter().enumerate() {
        for c in 0..DISPLAY_COLS {
            if bits >> c & 1 != 0 {
                px[r * DISPLAY_COLS + c] = if rainbow {
                    let step = if by_col { (c as u8) * 16 } else { (r as u8) * 8 };
                    effects::wheel(phase.wrapping_add(step))
                } else {
                    fixed
                };
            }
        }
    }
}

struct Text<'a>(&'a Settings);

impl core::fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let t = self.0;
        write!(f, "{}, slot {} level {} speed {} colour ", if t.on { "on" } else { "off" }, t.slot, t.level, t.speed)?;
        if t.rainbow { write!(f, "rainbow")? } else { write!(f, "{}", t.colour)? }
        write!(f, ", labels {}", if t.labels { "on" } else { "off" })
    }
}

const USAGE: &str = "usage: display [on|off|slot 0-N|level 0-10|speed 0-4|colour 0-7|colour rainbow|labels on|off|spec off|<0-9> <32hex> [flags] [meta8hex]]";

#[cfg(feature = "feat-spectrum")]
fn parse_hex_u8(hex: &str) -> Option<u8> {
    let b = hex.as_bytes();
    match b.len() {
        1 => hex_nibble(b[0]),
        2 => Some((hex_nibble(b[0])? << 4) | hex_nibble(b[1])?),
        _ => None,
    }
}

#[cfg(feature = "feat-spectrum")]
fn parse_hex_meta(hex: &str) -> Option<[u8; 4]> {
    let b = hex.as_bytes();
    if b.len() != 8 {
        return None;
    }
    let mut out = [0u8; 4];
    for i in 0..4 {
        out[i] = (hex_nibble(b[i * 2])? << 4) | hex_nibble(b[i * 2 + 1])?;
    }
    Some(out)
}

#[cfg(feature = "feat-spectrum")]
fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(feature = "feat-spectrum")]
fn parse_hex_bars(hex: &str) -> Option<[u8; DISPLAY_COLS]> {
    let b = hex.as_bytes();
    if b.len() != DISPLAY_COLS * 2 {
        return None;
    }
    let mut out = [0u8; DISPLAY_COLS];
    for i in 0..DISPLAY_COLS {
        out[i] = (hex_nibble(b[i * 2])? << 4) | hex_nibble(b[i * 2 + 1])?;
    }
    Some(out)
}

/// Console `display`: show settings and loaded slot count, or change one.
pub async fn command(args: &str) {
    let mut w = args.split_ascii_whitespace();
    let (a, b) = (w.next(), w.next());
    if a == Some("spec") {
        #[cfg(feature = "feat-spectrum")]
        {
            if b == Some("off") {
                clear_spectrum();
                backlight::clear_spectrum();
                return outln!("display: spectrum off");
            }
            if let (Some(style), Some(bars)) = (b.and_then(|v| v.parse::<u8>().ok()), w.next().and_then(parse_hex_bars)) {
                if style <= spectrum_fx::MAX_STYLE {
                    let flags = w.next().and_then(parse_hex_u8).unwrap_or(spectrum_fx::FLAG_DISPLAY);
                    let meta = w.next().and_then(parse_hex_meta).unwrap_or([0; 4]);
                    let (clear, disp, keys) = spectrum_fx::decode_flags(flags);
                    let theme = spectrum_fx::decode_theme(flags);
                    if clear {
                        clear_spectrum();
                        backlight::clear_spectrum();
                    } else {
                        if disp {
                            set_spectrum(style, theme, &bars, meta);
                        } else {
                            clear_spectrum();
                        }
                        if keys {
                            backlight::set_spectrum(style, theme, &bars, meta);
                        } else {
                            backlight::clear_spectrum();
                        }
                    }
                    return;
                }
            }
            return outln!("{USAGE}");
        }
        #[cfg(not(feature = "feat-spectrum"))]
        {
            let _ = (&mut w, b);
            return outln!("display: spectrum disabled");
        }
    }
    let n = b.and_then(|v| v.parse::<u8>().ok());
    let ok = with_state(|s| {
        let max_slot = s.slot_count;
        let before = s.set;
        let t = &mut s.set;
        match (a, b, n) {
            (None, _, _) => {}
            (Some("on"), None, _) => t.on = true,
            (Some("off"), None, _) => t.on = false,
            (Some("mode" | "slot"), _, Some(v)) if v <= max_slot => t.slot = v,
            (Some("level"), _, Some(v)) if v <= LEVELS => t.level = v,
            (Some("speed"), _, Some(v)) if v < SPEEDS => t.speed = v,
            (Some("colour"), Some("rainbow"), _) => t.rainbow = true,
            (Some("colour"), _, Some(v)) if v <= 7 => (t.rainbow, t.colour) = (false, v),
            (Some("labels"), Some(v @ ("on" | "off")), _) => t.labels = v == "on",
            _ => return false,
        }
        if s.set != before {
            if s.set.slot != before.slot || s.set.on != before.on {
                s.restart();
            }
            s.changed();
        }
        true
    });
    if !ok {
        return outln!("{USAGE}");
    }
    let (set, slots) = with_state(|s| (s.set, s.slot_count));
    outln!("display: {} ({slots} slot(s) in bank B)", Text(&set));
}
} // mod imp

#[cfg(feature = "feat-display")]
pub use imp::*;

#[cfg(not(feature = "feat-display"))]
mod stub {
    use crate::led::DISPLAY_COLS;
    use crate::matrix::Event;

    pub fn packed() -> (u16, u8, u8) { (0x8000, 0, 0) }
    pub fn popup_brightness() -> u8 { 0x20 }
    pub fn restore(_stored: Option<(u16, Option<u8>, Option<u8>)>) {}
    pub fn selftest(_slot: u8) {}
    pub fn lit() -> bool { false }
    pub fn key_event(_e: &Event) {}
    pub fn vendor_key(_func: u8, _down: bool) {}
    pub fn set_spectrum(_style: u8, _theme: u8, _bars: &[u8; DISPLAY_COLS], _meta: [u8; 4]) {}
    pub fn clear_spectrum() {}
    pub fn wake_at() -> u64 { u64::MAX }
    pub fn poll() {}

    pub async fn command(args: &str) {
        #[cfg(feature = "feat-spectrum")]
        {
            let mut w = args.split_ascii_whitespace();
            if w.next() == Some("spec") {
                let b = w.next();
                if b == Some("off") {
                    super::super::backlight::clear_spectrum();
                    return outln!("display: spectrum off");
                }
                let hex_nibble = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                };
                let parse_hex_u8 = |s: &str| {
                    let x = s.as_bytes();
                    (x.len() == 2).then(|| Some((hex_nibble(x[0])? << 4) | hex_nibble(x[1])?)).flatten()
                };
                let parse_bars = |s: &str| {
                    let x = s.as_bytes();
                    if x.len() != DISPLAY_COLS * 2 { return None; }
                    let mut out = [0u8; DISPLAY_COLS];
                    for i in 0..DISPLAY_COLS {
                        out[i] = (hex_nibble(x[i * 2])? << 4) | hex_nibble(x[i * 2 + 1])?;
                    }
                    Some(out)
                };
                let parse_meta = |s: &str| {
                    let x = s.as_bytes();
                    if x.len() != 8 { return None; }
                    let mut out = [0u8; 4];
                    for i in 0..4 {
                        out[i] = (hex_nibble(x[i * 2])? << 4) | hex_nibble(x[i * 2 + 1])?;
                    }
                    Some(out)
                };
                if let (Some(style), Some(bars)) = (b.and_then(|v| v.parse::<u8>().ok()), w.next().and_then(parse_bars)) {
                    if style <= super::super::spectrum_fx::MAX_STYLE {
                        let flags = w.next().and_then(parse_hex_u8).unwrap_or(super::super::spectrum_fx::FLAG_DISPLAY);
                        let meta = w.next().and_then(parse_meta).unwrap_or([0; 4]);
                        let (clear, _, keys) = super::super::spectrum_fx::decode_flags(flags);
                        let theme = super::super::spectrum_fx::decode_theme(flags);
                        if !clear && keys {
                            super::super::backlight::set_spectrum(style, theme, &bars, meta);
                        } else {
                            super::super::backlight::clear_spectrum();
                        }
                        return;
                    }
                }
            }
        }
        let _ = args;
        outln!("display: disabled");
    }
}

#[cfg(not(feature = "feat-display"))]
pub use stub::*;

