//! The lighting (0.25, modes 0.27): the 84 key LEDs and the five lights next to Esc (the vendor's "logo", LEDs 0–4),
//! with fw 1.13's modes, keys and Caps Lock indicator (docs/analysis-log.md, 2026-11-17 "fw 1.13's lighting"), our own
//! per-key colours as a custom mode, idle dimming, and the settings stored in flash. Off by default.
//!
//! - **Keys** (fw 1.13's Fn layer, `keymap::VENDOR_LIGHT_*`): Fn+Backspace on/off (on release; held 2 s it dismisses
//!   the crash alert instead, `alert.rs`), Fn+\ next mode (1–20, then custom, then dark, then 1), Fn+Enter next colour
//!   (8 fixed colours, then rainbow), Fn+Up/Fn+Down brightness, Fn+Right/Fn+Left faster/slower. The logo: Fn+RShift
//!   on/off, Fn+; next mode (0–4, and 0.28's `LOGO_FOLLOW`), Fn+' colour, Fn+=/Fn+- brightness, Fn+]/Fn+[ speed. As in
//!   fw 1.13 the keys do nothing while their zone is off, colour is ignored in modes 0, 2, 12 and custom, and a step
//!   that reaches a limit blinks the logo white three times. A mode change shows the mode's number and name on the
//!   display (`mode_label`, 0.28).
//! - **Rendering:** `ctrl87_fw::effects` steps the modes once per millisecond as fw 1.13 does and gives colours at
//!   full brightness; here they are scaled by the zone's level (`CAPS`) and the idle dimming, and a frame goes out at
//!   most every `FRAME_MS` and only when it changed, without waiting for the chain (`led::ready`).
//! - **Logo dithering** (0.29): while the lights next to Esc move (logo modes 1–3, and mode 5 while the keys move),
//!   each channel's scaled value keeps its fraction of an output step and carries it to the next frame (`dither`), so
//!   over frames the output averages the exact value instead of jumping between the cap's few steps. Frames then go
//!   out every `DITHER_FRAME_MS`. `backlight logo dither on|off` switches it (RAM only, on after a start).
//! - **Caps Lock:** LEDs 0–4 white `0x50` while the host's Caps Lock is on (fw 1.13's indicator), whatever the zones;
//!   the limit blink shows over it.
//! - **Idle:** `DIM_AFTER_S` after the last key press everything lit fades to `DIM_PERCENT`, `OFF_AFTER_S` after it to
//!   dark (then the chain powers down), each over `FADE_MS` (0.30; before, a jump) while the effects keep moving; the
//!   next key press lights it again at once (and is typed as usual). During a fade frames go out every
//!   `DITHER_FRAME_MS`, dithered on every LED (the keys' few output steps at a low level would show as jumps).
//! - **Custom colours:** on the console, `backlight I[-J]|all R G B` (key LEDs 5–88), or `backlight paint R G B`: the
//!   custom mode comes on and every key pressed afterwards takes the colour and is not sent to the host, until Esc (not
//!   painted) or `PAINT_MS` without a key.
//! - **Stored:** both zones' settings and the custom colours go to the settings sector (`flash::settings_sector`, bank
//!   A `0x6F000`) `SAVE_AFTER_MS` after the last change, on a pass with the radio clear for `SAVE_GUARD_US`. The sector
//!   is an append log of `SLOTS` records of `SLOT` bytes with a CRC-32; the last valid one counts, the sector is erased
//!   when full. A record of 0.25/0.26 (format 1: a level and per-LED colours) is read as the custom mode. The sector
//!   also holds `srf`'s pairing records and the wireless mode log (`save_wireless_mode`); every erase puts both back.
//! - **The chain:** shared with the display's pictures (`screen.rs`) and the crash alert's pixel (`alert.rs`). Each
//!   draws only its own LEDs; whoever finishes last turns the chain off (`release`).

/// Streaming IEEE 802.3 CRC-32 update (`!crc32_update(!0, data)` = zlib CRC-32).
pub fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    crc
}

/// zlib's CRC-32 (also the battery sector's records, `battery.rs`).
pub(crate) fn crc32(data: &[u8]) -> u32 {
    !crc32_update(!0, data)
}

#[cfg(feature = "feat-backlight")]
mod imp {
use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use crate::console::{self, Line};
use crate::effects::{self, COLOURS, KEYS, LOGO_LEDS, LOGO_MODES, Look, MODES, SPEEDS};
use crate::keymap::{
    VENDOR_LIGHT_COLOUR, VENDOR_LIGHT_DOWN, VENDOR_LIGHT_FASTER, VENDOR_LIGHT_MODE, VENDOR_LIGHT_SLOWER,
    VENDOR_LIGHT_TOGGLE, VENDOR_LIGHT_UP, VENDOR_LOGO_COLOUR, VENDOR_LOGO_DOWN, VENDOR_LOGO_FASTER, VENDOR_LOGO_MODE,
    VENDOR_LOGO_SLOWER, VENDOR_LOGO_TOGGLE, VENDOR_LOGO_UP,
};
use crate::led::{self, BACKLIGHT_LEDS as N};
use crate::matrix::{self, Event};
use crate::{flash, rt};

use super::super::{alert, battery, screen};
use super::crc32;

use crate::backlight_cfg::{
    BRIGHTNESS_LEVELS, IDLE_DEFAULT, IdleConfig, brightness_for_level, idle_cap, indicator_brightness,
    legacy_zone_level, level_for_brightness, scale_channel, valid_dim_percent, valid_idle_s,
};
#[cfg(feature = "rmk")]
use crate::backlight_cfg::{DIM_PCT_MAX, DIM_PCT_MIN, parse_idle_s, parse_rgb_hex, set_dim_after, set_off_after};

/// Each idle brightness transition fades linearly over this long (ms).
const FADE_MS: u64 = 1000;
/// Full brightness in `State::brightness`.
const FULL: u32 = 256;

pub const LEVELS: u8 = BRIGHTNESS_LEVELS;
/// Legacy 5-step max level (`format <= 5`).
const LEGACY_LEVELS: u8 = 5;
/// The static solid-colour mode (mode 4 in fw 1.13).
const STAT: u8 = 4;
/// The custom mode (our per-key colours), after fw 1.13's modes 1–20 (fw 1.13 numbers its custom modes `0xFD`).
const CUSTOM: u8 = MODES + 1;
/// The logo's mode of our own (0.28), after fw 1.13's 1–4: the five lights show Esc's colour, at the logo's level.
const LOGO_FOLLOW: u8 = LOGO_MODES + 1;
/// The limit blink: this many blinks of `BLINK_MS` on and `BLINK_MS` off.
const BLINKS: u8 = 3;
const BLINK_MS: u64 = 200;
/// Fn+Backspace held this long is the crash alert's dismissal (`alert.rs`), not the on/off toggle.
const TOGGLE_MAX_MS: u64 = 2000;

/// A frame goes out at most this often (fw 1.13: every 20 ms).
const FRAME_MS: u64 = 20;
/// While the logo dithers, a frame this often: as fast as the chain takes them (a frame takes 9 ms, then `LATCH_US`
/// low), so a carried step shows for 10 ms.
const DITHER_FRAME_MS: u64 = 10;
/// At most this many 1 ms effect steps per pass; a longer gap (the loop blocked) is skipped.
const MAX_CATCH_UP_MS: u64 = 100;

/// A change is saved this long after the last one, so a run of key presses or painted keys costs one write.
const SAVE_AFTER_MS: u64 = 5000;
/// A save waits for a pass on which the radio's next deadline is at least this far away (µs). A program takes 3 ms,
/// a program after an erase 20 ms (2026-11-17).
const SAVE_GUARD_US: i32 = 25_000;
/// After a failed save, the next try.
const RETRY_MS: u64 = 60_000;
/// Painting ends after this long without a key.
const PAINT_MS: u64 = 60_000;

const MAGIC: [u8; 4] = *b"C87L";
/// Format 6: magic (0..4), format=6 (4), flags (5: bit 0 keys on, 1 keys rainbow, 2 logo on, 3 logo rainbow),
/// per zone (keys, logo) level (0..=10), mode, speed and colour index (6..14), display flags u16 (14..16),
/// display slot u8 (16), display level u8 (0..=10) (17), keys continuous brightness (18), keys HSV H/S (19..21),
/// keys custom-HSV flag (21), idle dim_after_s u16 (22..24), idle off_after_s u16 (24..26), idle dim_percent u8 (26),
/// reserved (27), auto deep-sleep timeout deep_idle_s u16 (28..30), custom colours R G B for LEDs 5–88 (30..282),
/// CRC-32 (282..286).
const FORMAT: u8 = 6;
const HEADER: usize = 30;
const HEADER_4: usize = 22;
const HEADER_3: usize = 18;
const HEADER_2: usize = 16;
const RECORD: usize = HEADER + 3 * KEYS + 4;
const RECORD_4: usize = HEADER_4 + 3 * KEYS + 4;
const RECORD_3: usize = HEADER_3 + 3 * KEYS + 4;
const RECORD_2: usize = HEADER_2 + 3 * KEYS + 4;
/// Format 1 (0.25, 0.26): magic, 1, the level, two zero bytes; R G B for LEDs 0–88; the CRC-32.
const RECORD_1: usize = 8 + 3 * N + 4;
const MAX_RECORD: usize = RECORD;
const SLOT: u32 = 0x200;
const SLOTS: u32 = flash::SECTOR / SLOT;
const _: () = assert!(MAX_RECORD as u32 <= SLOT && RECORD_1 <= MAX_RECORD);
const _: () = assert!(crate::vialrgb::MAX_BRIGHTNESS == led::MAX_LEVEL);

/// One zone's settings.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Zone {
    on: bool,
    level: u8,
    /// Continuous brightness cap (`0..=led::MAX_LEVEL`).
    brightness: u8,
    /// Keys: 0 (dark), 1–20, `CUSTOM`; logo: 0 (dark), 1–4, `LOGO_FOLLOW`.
    mode: u8,
    /// 0 (fastest) to `SPEEDS` − 1.
    speed: u8,
    rainbow: bool,
    /// Index into `COLOURS`.
    colour: u8,
    /// `(H, S)` in VialRGB space (`0..=255`); synced from presets and set directly by VialRGB.
    hsv: [u8; 2],
    /// When true, `look()` uses `vialrgb::hsv_to_rgb(hsv)` instead of `COLOURS[colour]`.
    custom_hsv: bool,
}

impl Zone {
    fn set_level(&mut self, level: u8) {
        self.level = level.min(LEVELS);
        self.brightness = brightness_for_level(self.level);
    }

    fn set_preset_colour(&mut self, colour: u8) {
        self.colour = colour % 8;
        self.custom_hsv = false;
        self.hsv = crate::vialrgb::preset_hsv(self.colour);
    }

    fn look(&self) -> Look {
        let colour = if self.custom_hsv {
            crate::vialrgb::hsv_to_rgb(self.hsv[0], self.hsv[1])
        } else {
            COLOURS[self.colour as usize % 8]
        };
        Look { mode: self.mode, speed: self.speed, rainbow: self.rainbow, colour }
    }
}

const KEYS_DEFAULT: Zone = Zone {
    on: false,
    level: 7,
    brightness: brightness_for_level(7),
    mode: 1,
    speed: 1,
    rainbow: true,
    colour: 0,
    hsv: [0, 255],
    custom_hsv: false,
};
const LOGO_DEFAULT: Zone = Zone {
    on: false,
    level: 7,
    brightness: brightness_for_level(7),
    mode: 1,
    speed: 3,
    rainbow: true,
    colour: 0,
    hsv: [0, 255],
    custom_hsv: false,
};
const WHITE: [u8; 3] = [0xFF; 3];
/// The dither remainders at start-up (256ths of an output step): LED `i` starts at `51 i mod 256`, so the five lights
/// next to Esc (and neighbouring keys) do not step up in the same frame; the three channels of a light together, so
/// its hue does not flicker.
const DITHER_START: [[u8; 3]; N] = {
    let mut r = [[0; 3]; N];
    let mut i = 0;
    while i < N {
        r[i] = [(i * 51 % 256) as u8; 3];
        i += 1;
    }
    r
};


#[derive(Clone, Copy, PartialEq, Eq)]
enum Idle {
    Active,
    Dimmed,
    Dark,
}

struct State {
    keys: Zone,
    logo: Zone,
    idle_cfg: IdleConfig,
    custom: [[u8; 3]; KEYS],
    fx_keys: effects::Keys,
    fx_logo: effects::Logo,
    /// `mtime` up to which the effects have been stepped (whole ms).
    stepped: u64,
    last_frame: u64,
    /// What the chain shows of LEDs 0..N (the last frame sent), and whether any of it is lit.
    sent: [[u8; 3]; N],
    lit: bool,
    /// Dither the logo while it moves (`backlight logo dither`), and each channel's carried remainder (LEDs 0..N; the
    /// keys only during an idle fade).
    dither: bool,
    rest: [[u8; 3]; N],
    /// Caps Lock and the brightness (`brightness`) as the last composed frame showed them.
    shown_caps: bool,
    shown_level: u32,
    /// Compose a frame on the next pass (a setting changed, or a frame is waiting for the chain).
    dirty: bool,
    /// `mtime` of the last key press.
    activity: u64,
    /// The limit blink: blinks left and the `mtime` at which the current one started.
    blink: Option<(u8, u64)>,
    /// `mtime` when Fn+Backspace went down.
    toggle_down: Option<u64>,
    /// `mtime` from which unsaved changes may be saved.
    save_due: Option<u64>,
    /// The settings sector's next free slot (`SLOTS`: full, erase first); `None` without a settings sector.
    next_slot: Option<u32>,
    /// The colour keys take and the `mtime` at which painting ends.
    paint: Option<([u8; 3], u64)>,
    /// Bitmask of keys whose press was consumed by paint mode, so their matching release is suppressed too.
    paint_suppressed: [u16; matrix::ROWS],
    /// Live host-streamed 16-band audio spectrum overlay (`spec_until == 0` when inactive).
    #[cfg(feature = "feat-spectrum")]
    spec_until: u64,
    #[cfg(feature = "feat-spectrum")]
    spec_style: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_theme: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_bars: [u8; led::DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peaks: [u8; led::DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peak_ms: u8,
    #[cfg(feature = "feat-spectrum")]
    spec_meta: super::super::spectrum_fx::Meta,
    saves: u32,
    erases: u32,
    last_save_us: u32,
    save_error: Option<flash::Error>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    keys: KEYS_DEFAULT,
    logo: LOGO_DEFAULT,
    idle_cfg: IDLE_DEFAULT,
    custom: [WHITE; KEYS],
    fx_keys: effects::Keys::new(),
    fx_logo: effects::Logo::new(),
    stepped: 0,
    last_frame: 0,
    sent: [[0; 3]; N],
    dither: true,
    rest: DITHER_START,
    lit: false,
    shown_caps: false,
    shown_level: FULL,
    dirty: true,
    activity: 0,
    blink: None,
    toggle_down: None,
    save_due: None,
    next_slot: None,
    paint: None,
    paint_suppressed: [0; matrix::ROWS],
    #[cfg(feature = "feat-spectrum")]
    spec_until: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_style: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_theme: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_bars: [0; led::DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peaks: [0; led::DISPLAY_COLS],
    #[cfg(feature = "feat-spectrum")]
    spec_peak_ms: 0,
    #[cfg(feature = "feat-spectrum")]
    spec_meta: super::super::spectrum_fx::Meta::ZERO,
    saves: 0,
    erases: 0,
    last_save_us: 0,
    save_error: None,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

/// `ms` in `mtime` ticks. The rate per ms is a 32-bit division (cheap on every pass; a 64-bit one is a library call),
/// off by at most 999 ticks per second of the rate (6 ppm at 160 MHz).
fn ticks(ms: u64) -> u64 {
    ms * (rt::mtime_hz() / 1000) as u64
}

impl State {
    /// A setting changed: compose a frame now, save `SAVE_AFTER_MS` later.
    fn changed(&mut self) {
        self.dirty = true;
        self.save_due = Some(rt::mtime() + ticks(SAVE_AFTER_MS));
    }

    /// The key zone's look changed (mode, colour, on/off): restart its effect, as fw 1.13 does.
    fn restart_keys(&mut self) {
        let look = self.keys.look();
        self.fx_keys.reset(&look);
        self.changed();
    }

    fn restart_logo(&mut self) {
        let look = self.logo.look();
        self.fx_logo.reset(&look);
        self.changed();
    }

    fn keys_animated(&self) -> bool {
        self.keys.on && self.keys.brightness > 0 && (1..=MODES).contains(&self.keys.mode)
    }

    fn logo_animated(&self) -> bool {
        self.logo.on && self.logo.brightness > 0 && (1..=LOGO_MODES).contains(&self.logo.mode)
    }

    /// The logo's colours change over time, so its frames are dithered: logo modes 1–3 (4 is static), and mode 5
    /// while the keys move.
    fn logo_dithered(&self) -> bool {
        self.dither
            && self.logo.on
            && self.logo.brightness > 0
            && match self.logo.mode {
                LOGO_FOLLOW => self.keys_animated(),
                m => (1..LOGO_MODES).contains(&m),
            }
    }

    /// How often a frame goes out while something moves or fades; Caps Lock covers the logo.
    fn frame_ms(&self, caps: bool, fading: bool) -> u64 {
        if fading || (self.logo_dithered() && !caps) { DITHER_FRAME_MS } else { FRAME_MS }
    }

    fn idle(&self, now: u64) -> Idle {
        let quiet = now.saturating_sub(self.activity);
        let dim_s = self.idle_cfg.dim_after_s as u64;
        let off_s = self.idle_cfg.off_after_s as u64;
        if off_s > 0 && quiet >= ticks(off_s * 1000 + FADE_MS) {
            Idle::Dark
        } else if dim_s > 0 && quiet >= ticks(dim_s * 1000) {
            Idle::Dimmed
        } else {
            Idle::Active
        }
    }

    /// The idle brightness now, in 256ths of full (`FULL`): full, an optional linear fade over `FADE_MS` to
    /// `dim_percent` from `dim_after_s`, and an optional fade to 0 from `off_after_s`.
    fn brightness(&self, now: u64) -> u32 {
        let quiet = now.saturating_sub(self.activity);
        let dim_s = self.idle_cfg.dim_after_s as u64;
        let off_s = self.idle_cfg.off_after_s as u64;
        let dim = self.idle_cfg.dim_percent as u32 * FULL / 100;
        let fade = |start_s: u64, from: u32, to: u32| {
            let t = quiet - ticks(start_s * 1000);
            let len = ticks(FADE_MS).max(1);
            if t >= len { to } else { from - ((from - to) as u64 * t / len) as u32 }
        };
        if off_s > 0 && quiet >= ticks(off_s * 1000) {
            let from = if dim_s > 0 && dim_s < off_s { dim } else { FULL };
            fade(off_s, from, 0)
        } else if dim_s > 0 && quiet >= ticks(dim_s * 1000) {
            fade(dim_s, FULL, dim)
        } else {
            FULL
        }
    }

    /// Whether the idle shutoff (`off_after_s`) fade/dark phase has begun.
    fn turning_off(&self, now: u64) -> bool {
        let off_s = self.idle_cfg.off_after_s as u64;
        off_s > 0 && now.saturating_sub(self.activity) >= ticks(off_s * 1000)
    }

    /// Inside an idle fade, or its end not shown yet.
    fn fading(&self, now: u64) -> bool {
        let quiet = now.saturating_sub(self.activity);
        let within = |start_s: u64| {
            start_s > 0 && (ticks(start_s * 1000)..ticks(start_s * 1000 + FADE_MS)).contains(&quiet)
        };
        within(self.idle_cfg.dim_after_s as u64)
            || within(self.idle_cfg.off_after_s as u64)
            || self.brightness(now) != self.shown_level
    }

    /// Next `mtime` at which an idle transition begins (`u64::MAX` when none remains).
    fn next_idle_at(&self, now: u64) -> u64 {
        let dim_s = self.idle_cfg.dim_after_s as u64;
        let off_s = self.idle_cfg.off_after_s as u64;
        match self.idle(now) {
            Idle::Active => {
                if dim_s > 0 && (off_s == 0 || dim_s < off_s) {
                    self.activity + ticks(dim_s * 1000)
                } else if off_s > 0 {
                    self.activity + ticks(off_s * 1000)
                } else {
                    u64::MAX
                }
            }
            Idle::Dimmed => {
                if off_s > 0 {
                    self.activity + ticks(off_s * 1000)
                } else {
                    u64::MAX
                }
            }
            Idle::Dark => u64::MAX,
        }
    }

    /// The limit blink's LEDs 0–4 now: `Some(lit)` while it runs.
    fn blink_lit(&mut self, now: u64) -> Option<bool> {
        let (left, start) = self.blink?;
        let t = now.saturating_sub(start);
        if t >= ticks(2 * BLINK_MS) {
            self.blink = (left > 1).then_some((left - 1, now));
            return self.blink.map(|_| true);
        }
        Some(t < ticks(BLINK_MS))
    }

    /// Key `k`'s colour (LED 5 + `k`) at full brightness, dark while the keys are off.
    fn key_colour(&self, k: usize) -> [u8; 3] {
        if !self.keys.on || self.keys.brightness == 0 {
            return [0; 3];
        }
        match self.keys.mode {
            CUSTOM => self.custom[k],
            STAT if !effects::tables_loaded() => self.keys.look().colour,
            m if (1..=MODES).contains(&m) => self.fx_keys.colours()[k],
            _ => [0; 3],
        }
    }

    /// LEDs 0..N as they should show now, at idle brightness `level` (`brightness`); `fading`: dither every LED.
    #[inline(never)]
    fn compose(&mut self, now: u64, caps: bool, level: u32, fading: bool) -> [[u8; 3]; N] {
        let mut out = [[0u8; 3]; N];
        if level == 0 {
            return out;
        }
        let off = self.turning_off(now);
        #[cfg(feature = "feat-spectrum")]
        let spec_active = self.spec_until != 0;
        #[cfg(not(feature = "feat-spectrum"))]
        let spec_active = false;
        if spec_active {
            #[cfg(feature = "feat-spectrum")]
            {
                let mut keys_rgb = [[0u8; 3]; KEYS];
                let mut logo_rgb = [[0u8; 3]; LOGO_LEDS];
                let fixed = self.keys.look().colour;
                super::super::spectrum_fx::draw_keys(
                    self.spec_style,
                    self.spec_theme,
                    &self.spec_bars,
                    &self.spec_peaks,
                    self.spec_meta,
                    self.keys.rainbow,
                    fixed,
                    &mut keys_rgb,
                    &mut logo_rgb,
                );
                let key_bri = if self.keys.brightness > 0 { self.keys.brightness } else { led::MAX_LEVEL / 2 };
                let key_cap = idle_cap(key_bri.min(led::MAX_LEVEL), level, off);
                for k in 0..KEYS {
                    let i = led::FIRST_KEY + k;
                    out[i] = if fading { dither(keys_rgb[k], key_cap, &mut self.rest[i]) } else { scale(keys_rgb[k], key_cap) };
                }
                let logo_bri = if self.logo.brightness > 0 { self.logo.brightness } else { key_bri };
                let logo_cap = idle_cap(logo_bri.min(led::MAX_LEVEL), level, off);
                for i in 0..LOGO_LEDS {
                    out[i] = if fading { dither(logo_rgb[i], logo_cap, &mut self.rest[i]) } else { scale(logo_rgb[i], logo_cap) };
                }
            }
        } else {
            // In 256ths of an output step.
            if self.keys.on && self.keys.brightness > 0 {
                let cap = idle_cap(self.keys.brightness.min(led::MAX_LEVEL), level, off);
                for k in 0..KEYS {
                    let c = self.key_colour(k);
                    let i = led::FIRST_KEY + k;
                    out[i] = if fading { dither(c, cap, &mut self.rest[i]) } else { scale(c, cap) };
                }
            }
            if self.logo.on && self.logo.brightness > 0 {
                let cap = idle_cap(self.logo.brightness.min(led::MAX_LEVEL), level, off);
                let dithered = fading || self.logo_dithered();
                for i in 0..LOGO_LEDS {
                    let c = if self.logo.mode == LOGO_FOLLOW {
                        self.key_colour(0)
                    } else if self.logo_animated() {
                        self.fx_logo.colours()[i]
                    } else {
                        continue;
                    };
                    out[i] = if dithered { dither(c, cap, &mut self.rest[i]) } else { scale(c, cap) };
                }
            }
        }
        let ind_bri = indicator_brightness(self.logo.on, self.logo.brightness, self.keys.on, self.keys.brightness);
        let indicator = scale(WHITE, ind_bri as u32 * level);
        match self.blink_lit(now) {
            Some(lit) => out[..LOGO_LEDS].fill(if lit { indicator } else { [0; 3] }),
            None if caps => out[..LOGO_LEDS].fill(indicator),
            None => {}
        }
        out
    }

    #[cfg(feature = "feat-spectrum")]
    fn spec_animated(&self) -> bool {
        self.spec_until != 0
            && (super::super::spectrum_fx::is_self_animated(self.spec_style)
                || (super::super::spectrum_fx::uses_keyboard_theme(self.spec_style, self.spec_theme) && self.keys.rainbow)
                || self.spec_peaks.iter().zip(self.spec_bars.iter()).any(|(&p, &b)| p > b.saturating_add(7) / 8))
    }

    #[cfg(not(feature = "feat-spectrum"))]
    fn spec_animated(&self) -> bool {
        false
    }
}

/// `c · cap / 255` per channel, `cap` in 256ths of an output step, rounded.
fn scale(rgb: [u8; 3], cap: u32) -> [u8; 3] {
    rgb.map(|c| scale_channel(c, cap))
}

/// `c · cap / 255` per channel (`cap` in 256ths of an output step) plus the remainder carried in `rest`, rounded down
/// to whole steps; the new remainder goes back to `rest`. Over frames the output averages `c · cap / 255` (first-order
/// sigma-delta) and never exceeds `cap`'s whole steps.
fn dither(rgb: [u8; 3], cap: u32, rest: &mut [u8; 3]) -> [u8; 3] {
    core::array::from_fn(|i| {
        let v = (rgb[i] as u32 * cap + 127) / 255 + rest[i] as u32;
        rest[i] = v as u8;
        (v >> 8) as u8
    })
}

fn encode(s: &State) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[..4].copy_from_slice(&MAGIC);
    r[4] = FORMAT;
    r[5] = s.keys.on as u8 | (s.keys.rainbow as u8) << 1 | (s.logo.on as u8) << 2 | (s.logo.rainbow as u8) << 3;
    for (i, z) in [s.keys, s.logo].iter().enumerate() {
        r[6 + 4 * i..10 + 4 * i].copy_from_slice(&[z.level, z.mode, z.speed, z.colour]);
    }
    let (d_flags, d_slot, d_level) = super::super::dotmatrix::packed();
    r[14..16].copy_from_slice(&d_flags.to_le_bytes());
    r[16] = d_slot;
    r[17] = d_level;
    r[18] = s.keys.brightness.min(led::MAX_LEVEL);
    r[19] = s.keys.hsv[0];
    r[20] = s.keys.hsv[1];
    r[21] = s.keys.custom_hsv as u8;
    r[22..24].copy_from_slice(&s.idle_cfg.dim_after_s.to_le_bytes());
    r[24..26].copy_from_slice(&s.idle_cfg.off_after_s.to_le_bytes());
    r[26] = s.idle_cfg.dim_percent;
    r[27] = 0;
    #[cfg(feature = "rmk")]
    let deep_idle_s = super::super::power::DEEP_IDLE_S.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "rmk"))]
    let deep_idle_s = super::super::power::DEFAULT_DEEP_IDLE_S;
    r[28..30].copy_from_slice(&deep_idle_s.to_le_bytes());
    for (i, c) in s.custom.iter().enumerate() {
        r[HEADER + 3 * i..HEADER + 3 * i + 3].copy_from_slice(c);
    }
    let crc = crc32(&r[..RECORD - 4]);
    r[RECORD - 4..].copy_from_slice(&crc.to_le_bytes());
    r
}

/// The settings a record holds: both zones, the custom colours, the display's settings
/// (`(flags, Some(slot), Some(level))` for format 6, `(flags, Some(slot), None)` for formats 3–5,
/// `(flags, None, None)` for legacy format 2), the lighting idle config, and the optional deep-sleep timeout.
type Stored = (Zone, Zone, [[u8; 3]; KEYS], (u16, Option<u8>, Option<u8>), IdleConfig, Option<u16>);

fn crc_ok(r: &[u8]) -> bool {
    let (data, crc) = r.split_at(r.len() - 4);
    crc.try_into().is_ok_and(|c| crc32(data) == u32::from_le_bytes(c))
}


/// A record of format 6 (10-step perceptual levels), format 5 (idle dim/off + deep sleep), format 4 (VialRGB
/// continuous brightness + HSV), format 3, format 2 (legacy 3-bit display mode), or format 1 (0.25/0.26).
fn decode(r: &[u8; MAX_RECORD]) -> Option<Stored> {
    if r[..4] != MAGIC {
        return None;
    }
    let mut custom = [WHITE; KEYS];
    let decode_zones = |r: &[u8], legacy: bool| {
        let max_lvl = if legacy { LEGACY_LEVELS } else { LEVELS };
        let zone = |i: usize, on: bool, rainbow: bool, modes: u8| {
            let [raw_level, mode, speed, colour] = [r[6 + 4 * i], r[7 + 4 * i], r[8 + 4 * i], r[9 + 4 * i]];
            let level = if legacy { legacy_zone_level(raw_level) } else { raw_level };
            (raw_level <= max_lvl && mode <= modes && speed < SPEEDS && colour < 8).then_some(Zone {
                on,
                level,
                brightness: brightness_for_level(level),
                mode,
                speed,
                rainbow,
                colour,
                hsv: crate::vialrgb::preset_hsv(colour),
                custom_hsv: false,
            })
        };
        let keys = zone(0, r[5] & 1 != 0, r[5] & 2 != 0, CUSTOM)?;
        let logo = zone(1, r[5] & 4 != 0, r[5] & 8 != 0, LOGO_FOLLOW)?;
        Some((keys, logo))
    };
    match r[4] {
        f @ (FORMAT | 5 | 4 | 3 | 2) => {
            let (rec_len, hdr_len, slot, d_level) = match f {
                FORMAT => (RECORD, HEADER, Some(r[16]), Some(r[17])),
                5 => (RECORD, HEADER, Some(r[16]), None),
                4 => (RECORD_4, HEADER_4, Some(r[16]), None),
                3 => (RECORD_3, HEADER_3, Some(r[16]), None),
                _ => (RECORD_2, HEADER_2, None, None),
            };
            if !crc_ok(&r[..rec_len]) || d_level.is_some_and(|l| l > LEVELS) {
                return None;
            }
            let (mut keys, logo) = decode_zones(r, f < FORMAT)?;
            if f >= 4 {
                if r[18] > led::MAX_LEVEL || r[21] > 1 {
                    return None;
                }
                keys.brightness = r[18];
                if f < FORMAT {
                    keys.level = level_for_brightness(keys.brightness);
                }
                keys.hsv = [r[19], r[20]];
                keys.custom_hsv = r[21] != 0;
            }
            let (idle_cfg, deep_idle) = if f >= 5 {
                let dim_after_s = u16::from_le_bytes([r[22], r[23]]);
                let off_after_s = u16::from_le_bytes([r[24], r[25]]);
                let dim_percent = r[26];
                let deep_idle_s = u16::from_le_bytes([r[28], r[29]]);
                if !(valid_idle_s(dim_after_s)
                    && valid_idle_s(off_after_s)
                    && valid_dim_percent(dim_percent)
                    && valid_idle_s(deep_idle_s))
                {
                    return None;
                }
                (IdleConfig { dim_after_s, off_after_s, dim_percent }, Some(deep_idle_s))
            } else {
                (IDLE_DEFAULT, None)
            };
            for (i, c) in custom.iter_mut().enumerate() {
                c.copy_from_slice(&r[hdr_len + 3 * i..hdr_len + 3 * i + 3]);
            }
            Some((keys, logo, custom, (u16::from_le_bytes([r[14], r[15]]), slot, d_level), idle_cfg, deep_idle))
        }
        1 if crc_ok(&r[..RECORD_1]) && r[5] <= LEGACY_LEVELS => {
            for (i, c) in custom.iter_mut().enumerate() {
                let at = 8 + 3 * (led::FIRST_KEY + i);
                c.copy_from_slice(&r[at..at + 3]);
            }
            let level = legacy_zone_level(r[5].max(1));
            let keys = Zone {
                on: r[5] > 0,
                level,
                brightness: brightness_for_level(level),
                mode: CUSTOM,
                ..KEYS_DEFAULT
            };
            Some((keys, LOGO_DEFAULT, custom, (0, None, None), IDLE_DEFAULT, None))
        }
        _ => None,
    }
}

/// At start-up: validate the Bank B Asset Partition, load the Lighting Tables, read the last valid record of the
/// settings sector, and log what was found.
#[inline(never)]
pub fn load() {
    let assets_res = crate::assets::init();
    let tables_res = effects::load_tables();
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = match assets_res {
            Ok(info) => write!(l, "assets: bank B valid ({} B, {} display slot(s))", info.total_len, info.slot_count),
            Err(e) => write!(l, "assets: bank B unavailable ({})", e.as_str()),
        };
        console::log_line(&l);
        let mut l = Line::new();
        let _ = match tables_res {
            Ok(()) => l.write_str("lighting: effect tables loaded from bank B asset partition"),
            Err(e) => write!(l, "lighting: no effect tables ({e})"),
        };
        console::log_line(&l);
    }
    #[cfg(not(feature = "diag-logs"))]
    let _ = (assets_res, tables_res);
    let now = rt::mtime();
    with_state(|s| {
        s.stepped = now;
        s.activity = now;
    });
    let Some(sector) = flash::settings_sector() else {
        console::log(b"backlight: no settings sector (unknown boot bank): defaults, changes not saved\r\n");
        super::super::dotmatrix::restore(None);
        return;
    };
    let mut buf = [0u8; MAX_RECORD];
    let mut used = 0;
    let mut found = None;
    for slot in 0..SLOTS {
        if flash::read_raw(sector + slot * SLOT, &mut buf).is_err() || buf[..4] == [0xFF; 4] {
            break;
        }
        used = slot + 1;
        if let Some(r) = decode(&buf) {
            found = Some((slot, buf[4], r));
        }
    }
    with_state(|s| {
        s.next_slot = Some(used);
        if let Some((_, _, (keys, logo, custom, _, idle_cfg, deep_idle))) = found {
            s.keys = keys;
            s.logo = logo;
            s.custom = custom;
            s.idle_cfg = idle_cfg;
            #[cfg(feature = "rmk")]
            if let Some(deep) = deep_idle {
                super::super::power::DEEP_IDLE_S.store(deep, core::sync::atomic::Ordering::Relaxed);
            }
            #[cfg(not(feature = "rmk"))]
            let _ = deep_idle;
        }
        let (keys, logo) = (s.keys.look(), s.logo.look());
        s.fx_keys.reset(&keys);
        s.fx_logo.reset(&logo);
    });
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = match found {
            Some((slot, format, (keys, logo, _, _, _, _))) => write!(
                l,
                "backlight: record {} of {SLOTS} (format {format}) in the settings sector {sector:#x}: keys {}, logo {}",
                slot + 1,
                ZoneText(&keys, CUSTOM),
                ZoneText(&logo, 0)
            ),
            None if used == 0 => write!(l, "backlight: settings sector {sector:#x} empty: defaults (off)"),
            None => write!(l, "backlight: no valid record in {used} used slot(s) of {sector:#x}: defaults (off)"),
        };
        console::log_line(&l);
    }
    super::super::dotmatrix::restore(found.map(|(_, _, (_, _, _, display, _, _))| display));
}

/// A zone for the log and the console: `off` or `mode M level L speed S colour C|rainbow`.
struct ZoneText<'a>(&'a Zone, u8);

impl core::fmt::Display for ZoneText<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let z = self.0;
        write!(f, "{}, mode ", if z.on { "on" } else { "off" })?;
        if z.mode == self.1 && self.1 != 0 {
            write!(f, "custom")?;
        } else {
            write!(f, "{}", z.mode)?;
        }
        write!(f, " level {} speed {} colour ", z.level, z.speed)?;
        if z.rainbow { write!(f, "rainbow") } else { write!(f, "{}", z.colour) }
    }
}

/// Something of LEDs 0..N is lit in the frame.
pub fn shown() -> bool {
    with_state(|s| s.lit)
}

/// A picture or the alert pixel was taken away (its LEDs already dark in the frame): send the frame if anything is
/// still lit, else turn the chain off.
pub fn release() {
    if shown() || screen::active() || alert::shown() || super::super::dotmatrix::lit() { led::show() } else { led::off() }
}

/// The display's settings changed (`dotmatrix.rs`): save the record `SAVE_AFTER_MS` later, like a lighting change.
pub fn save_soon() {
    with_state(|s| s.save_due = Some(rt::mtime() + ticks(SAVE_AFTER_MS)));
}

/// The idle dimming now (`0..=256`) and whether the shutoff (`off_after_s`) phase has begun.
pub fn idle_level() -> (u32, bool) {
    let now = rt::mtime();
    with_state(|s| (s.brightness(now), s.turning_off(now)))
}

/// When a consumer following `idle_brightness()` must wake next (`u64::MAX` once idle-dark).
pub fn idle_wake_at(shown_level: u32, last_frame: u64, frame_ms: u64) -> u64 {
    let now = rt::mtime();
    let (fade_due, idle_at) = with_state(|s| {
        let quiet = now.saturating_sub(s.activity);
        let within = |start_s: u64| {
            start_s > 0 && (ticks(start_s * 1000)..ticks(start_s * 1000 + FADE_MS)).contains(&quiet)
        };
        if within(s.idle_cfg.dim_after_s as u64)
            || within(s.idle_cfg.off_after_s as u64)
            || s.brightness(now) != shown_level
        {
            (true, 0)
        } else {
            (false, s.next_idle_at(now))
        }
    });
    if fade_due { (last_frame + ticks(frame_ms)).max(led::ready_at()) } else { idle_at }
}

/// Whether `backlight paint` is currently active.
pub fn painting() -> bool {
    with_state(|s| s.paint.is_some())
}

/// Every matrix event: a key press counts as activity (it ends the idle dimming), and the reactive modes see it.
pub fn key_event(e: &Event) {
    let Some(i) = led::key_led(e.row as usize, e.col as usize) else { return };
    with_state(|s| {
        if e.down {
            if s.idle(rt::mtime()) != Idle::Active {
                s.dirty = true;
            }
            s.activity = rt::mtime();
        }
        if s.keys_animated() {
            let look = s.keys.look();
            s.fx_keys.key(i, e.down, &look);
        }
    });
}

/// Next value of a stepped setting, and whether it reached its limit (fw 1.13 blinks then).
fn step(v: u8, up: bool, max: u8) -> (u8, bool) {
    let n = if up { v.saturating_add(1).min(max) } else { v.saturating_sub(1) };
    (n, n == 0 || n == max)
}

fn next_colour(z: &mut Zone) {
    if z.rainbow {
        z.rainbow = false;
        z.set_preset_colour(0);
    } else if z.colour >= 7 {
        z.rainbow = true;
        z.set_preset_colour(z.colour);
    } else {
        z.set_preset_colour(z.colour + 1);
    }
}

/// Handle a 32-byte VIA lighting HID packet (`0x07`, `0x08`, `0x09`) via `crate::vialrgb`.
/// Returns `true` if handled.
#[inline(never)]
pub fn vialrgb_packet(data: &mut [u8; 32]) -> bool {
    struct BacklightBackend;
    impl crate::vialrgb::VialRgbBackend for BacklightBackend {
        fn get_state(&self) -> crate::vialrgb::State {
            with_state(|s| crate::vialrgb::State {
                on: s.keys.on,
                mode: s.keys.mode,
                speed: s.keys.speed,
                brightness: s.keys.brightness,
                rainbow: s.keys.rainbow,
                hsv: s.keys.hsv,
            })
        }
        fn set_state(&mut self, st: crate::vialrgb::State) {
            with_state(|s| {
                let prev = s.keys;
                s.keys.on = st.on;
                s.keys.mode = st.mode;
                s.keys.speed = st.speed.min(SPEEDS - 1);
                s.keys.brightness = st.brightness.min(led::MAX_LEVEL);
                s.keys.level = level_for_brightness(s.keys.brightness);
                s.keys.rainbow = st.rainbow;
                if st.hsv != prev.hsv {
                    s.keys.hsv = st.hsv;
                    s.keys.custom_hsv = true;
                }
                let look_changed = s.keys.on != prev.on
                    || s.keys.mode != prev.mode
                    || s.keys.rainbow != prev.rainbow
                    || s.keys.hsv != prev.hsv
                    || s.keys.custom_hsv != prev.custom_hsv;
                if look_changed {
                    s.restart_keys();
                } else {
                    s.changed();
                }
            });
        }
        fn save(&mut self) {
            with_state(|s| {
                s.save_due = Some(rt::mtime());
            });
        }
    }
    let mut backend = BacklightBackend;
    crate::vialrgb::handle_packet(data, &mut backend)
}

/// A vendor function key of the Fn layer went down or up: the lighting functions (`keymap::VENDOR_LIGHT_*`,
/// `VENDOR_LOGO_*`); others are ignored.
#[inline(never)]
pub fn vendor_key(func: u8, down: bool) {
    let now = rt::mtime();
    let mut announce = None;
    let what = with_state(|s| -> Option<&'static str> {
        let (k, g) = (s.keys, s.logo);
        let keys_on = k.on && k.mode != 0;
        let logo_on = g.on && g.mode != 0;
        let mut limit = false;
        let what = match (func, down) {
            (VENDOR_LIGHT_TOGGLE, true) => {
                s.toggle_down = Some(now);
                return None;
            }
            (VENDOR_LIGHT_TOGGLE, false) => {
                if s.toggle_down.take().is_none_or(|t| now - t >= ticks(TOGGLE_MAX_MS)) {
                    return None;
                }
                s.keys.on = !k.on;
                if s.keys.on && s.keys.brightness == 0 {
                    s.keys.set_level(LEVELS);
                }
                s.restart_keys();
                "keys on/off (Fn+Backspace)"
            }
            (VENDOR_LIGHT_MODE, false) if k.on => {
                s.keys.mode = match k.mode {
                    m if m < MODES => m + 1,
                    MODES => CUSTOM,
                    _ => 0,
                };
                s.restart_keys();
                announce = Some((false, s.keys.mode));
                "keys mode (Fn+\\)"
            }
            (VENDOR_LIGHT_COLOUR, true) if keys_on && ![2, 12, CUSTOM].contains(&k.mode) => {
                next_colour(&mut s.keys);
                s.restart_keys();
                "keys colour (Fn+Enter)"
            }
            (VENDOR_LIGHT_UP | VENDOR_LIGHT_DOWN, true) if keys_on => {
                let (next_lvl, lim) = step(k.level, func == VENDOR_LIGHT_UP, LEVELS);
                limit = lim;
                s.keys.set_level(next_lvl);
                s.changed();
                "keys brightness (Fn+Up/Down)"
            }
            (VENDOR_LIGHT_FASTER | VENDOR_LIGHT_SLOWER, true) if keys_on && k.mode != CUSTOM => {
                (s.keys.speed, limit) = step(k.speed, func == VENDOR_LIGHT_SLOWER, SPEEDS - 1);
                s.changed();
                "keys speed (Fn+Right/Left)"
            }
            (VENDOR_LOGO_TOGGLE, false) => {
                s.logo.on = !g.on;
                if s.logo.on && s.logo.brightness == 0 {
                    s.logo.set_level(LEVELS);
                }
                s.restart_logo();
                "logo on/off (Fn+RShift)"
            }
            (VENDOR_LOGO_MODE, false) if g.on => {
                s.logo.mode = if g.mode >= LOGO_FOLLOW { 0 } else { g.mode + 1 };
                s.restart_logo();
                announce = Some((true, s.logo.mode));
                "logo mode (Fn+;)"
            }
            (VENDOR_LOGO_COLOUR, true) if logo_on && g.mode != 2 && g.mode != LOGO_FOLLOW => {
                next_colour(&mut s.logo);
                s.restart_logo();
                "logo colour (Fn+')"
            }
            (VENDOR_LOGO_UP | VENDOR_LOGO_DOWN, true) if logo_on => {
                let (next_lvl, lim) = step(g.level, func == VENDOR_LOGO_UP, LEVELS);
                limit = lim;
                s.logo.set_level(next_lvl);
                s.changed();
                "logo brightness (Fn+=/-)"
            }
            (VENDOR_LOGO_FASTER | VENDOR_LOGO_SLOWER, true) if logo_on && g.mode != LOGO_FOLLOW => {
                (s.logo.speed, limit) = step(g.speed, func == VENDOR_LOGO_SLOWER, SPEEDS - 1);
                s.changed();
                "logo speed (Fn+]/[)"
            }
            _ => return None,
        };
        if limit {
            s.blink = Some((BLINKS, now));
        }
        Some(what)
    });
    if let Some(what) = what {
        let mut l = Line::new();
        let (keys, logo) = with_state(|s| (s.keys, s.logo));
        let _ = write!(l, "lighting: {what}: keys {}; logo {}", ZoneText(&keys, CUSTOM), ZoneText(&logo, 0));
        console::log_line(&l);
    }
    if let Some((logo, mode)) = announce {
        screen::mode(logo, mode);
    }
}

/// What the display shows when a mode changes (`screen::mode`): the mode's number, with an `L` before it for the logo,
/// and a four-letter name of our own; the custom mode only its name. `buf` holds the number.
pub fn mode_label(logo: bool, mode: u8, buf: &mut [u8; 3]) -> (Option<&str>, &'static str) {
    const KEY_NAMES: [&str; MODES as usize + 1] = [
        "OFF", "WAVE", "CYCL", "BRTH", "STAT", "REAC", "RIPL", "SPIN", "FALL", "SHOW", "FNTN", "WING", "HUES", "RAIN",
        "TRIG", "SWEP", "PULS", "SNAK", "CROS", "TWIN", "DFLY",
    ];
    const LOGO_NAMES: [&str; LOGO_FOLLOW as usize + 1] = ["OFF", "WAVE", "CYCL", "BRTH", "STAT", "ESC"];
    let names: &[&'static str] = if logo { &LOGO_NAMES } else { &KEY_NAMES };
    let Some(&name) = names.get(mode as usize) else {
        return (None, if logo { "" } else { "CUST" });
    };
    let mut n = 0;
    if logo {
        buf[0] = b'L';
        n = 1;
    }
    if mode >= 10 {
        buf[n] = b'0' + mode / 10;
        n += 1;
    }
    buf[n] = b'0' + mode % 10;
    (core::str::from_utf8(&buf[..=n]).ok(), name)
}

/// While painting, a key press takes the paint colour and is not passed on (true); Esc ends painting. Releases of keys
/// whose press was consumed are also suppressed so release-triggered vendor keys do not fire.
pub fn paint_key(e: &Event) -> bool {
    enum Paint {
        Off,
        Ended,
        Painted(usize),
        NoLed,
    }
    let (row, col) = (e.row as usize, e.col as usize);
    if row >= matrix::ROWS || col >= matrix::COLS {
        return false;
    }
    let bit = 1u16 << col;
    if !e.down {
        return with_state(|s| {
            if s.paint_suppressed[row] & bit != 0 {
                s.paint_suppressed[row] &= !bit;
                true
            } else {
                false
            }
        });
    }
    let paint = with_state(|s| {
        let Some((rgb, _)) = s.paint else { return Paint::Off };
        s.paint_suppressed[row] |= bit;
        if (row, col) == (0, 0) {
            s.paint = None;
            return Paint::Ended;
        }
        s.paint = Some((rgb, rt::mtime() + ticks(PAINT_MS)));
        let Some(i) = led::key_led(row, col) else { return Paint::NoLed };
        s.custom[i - led::FIRST_KEY] = rgb;
        s.changed();
        Paint::Painted(i)
    });
    let mut l = Line::new();
    let _ = match paint {
        Paint::Off => return false,
        Paint::NoLed => return true,
        Paint::Painted(i) => write!(l, "backlight: key ({row},{col}) = LED {i} painted"),
        Paint::Ended => write!(l, "backlight: painting ended (Esc)"),
    };
    console::log_line(&l);
    true
}

/// Update the live 16-band audio spectrum overlay on the 84 keys and 5 Esc logo LEDs.
/// Automatically times out back to normal key lighting after `SPEC_TIMEOUT_MS` without updates.
#[cfg(feature = "feat-spectrum")]
#[inline(never)]
pub fn set_spectrum(style: u8, theme: u8, bars: &[u8; led::DISPLAY_COLS], meta: [u8; 4]) {
    let until = rt::mtime() + ticks(super::super::spectrum_fx::SPEC_TIMEOUT_MS);
    let (style, theme) = super::super::spectrum_fx::normalize_style_theme(style, theme);
    let meta = super::super::spectrum_fx::Meta::from_bytes_or_bars(meta, bars);
    with_state(|s| {
        s.spec_until = until;
        s.spec_style = style.min(super::super::spectrum_fx::MAX_STYLE);
        s.spec_theme = theme;
        s.spec_meta = meta;
        for c in 0..led::DISPLAY_COLS {
            let v = bars[c].min(super::super::spectrum_fx::MAX_LEVEL);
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
pub fn set_spectrum(_style: u8, _theme: u8, _bars: &[u8; led::DISPLAY_COLS], _meta: [u8; 4]) {}

/// Immediately end the live audio spectrum overlay on the keys and return to normal key lighting.
#[cfg(feature = "feat-spectrum")]
#[inline(never)]
pub fn clear_spectrum() {
    with_state(|s| {
        if s.spec_until != 0 {
            s.spec_until = 0;
            s.spec_peaks = [0; led::DISPLAY_COLS];
            s.dirty = true;
        }
    });
}

#[cfg(not(feature = "feat-spectrum"))]
pub fn clear_spectrum() {}

/// The `mtime` by which the polling loop must run again for the lighting (the idle sleep's limit): the next frame
/// while something moves or fades, the next idle step while something is lit, else never.
pub fn wake_at() -> u64 {
    enum Need {
        Dirty,
        Frame(u64),
        At(u64),
    }
    let need = with_state(|s| {
        if s.dirty {
            return Need::Dirty;
        }
        #[cfg(feature = "feat-spectrum")]
        let spec_until = s.spec_until;
        #[cfg(not(feature = "feat-spectrum"))]
        let spec_until = 0u64;
        if !s.lit && spec_until == 0 {
            return Need::At(u64::MAX);
        }
        let now = rt::mtime();
        // Only while lit: nothing fades in.
        let fading = s.lit && s.fading(now);
        if fading || s.spec_animated() || s.keys_animated() || s.logo_animated() || s.blink.is_some() {
            let next = s.last_frame + ticks(s.frame_ms(s.shown_caps, fading));
            let at = if spec_until != 0 { next.min(spec_until) } else { next };
            Need::Frame(at)
        } else {
            let idle_at = if s.lit { s.next_idle_at(now) } else { u64::MAX };
            let at = if spec_until != 0 { idle_at.min(spec_until) } else { idle_at };
            Need::At(at)
        }
    });
    match need {
        Need::Dirty => led::ready_at(),
        Need::Frame(at) => at.max(led::ready_at()),
        Need::At(at) => at,
    }
}

/// From the polling loop, on every pass: end painting after `PAINT_MS`, step the effects, send a changed frame when
/// the chain is ready, save when due.
pub fn poll() {
    let now = rt::mtime();
    if with_state(|s| s.paint.take_if(|(_, until)| now >= *until).is_some()) {
        console::log(b"backlight: painting ended (no key for 60 s)\r\n");
    }
    let caps = super::super::host_leds() & 2 != 0;
    let frame = with_state(|s| {
        // Usually less than a millisecond since the last pass: no 64-bit division then.
        let ms = ticks(1).max(1);
        let gap = now.saturating_sub(s.stepped);
        let n = if gap < ms { 0 } else { gap / ms };
        s.stepped = if n > MAX_CATCH_UP_MS { now } else { s.stepped + n * ms };
        #[cfg(feature = "feat-spectrum")]
        if s.spec_until != 0 && now >= s.spec_until {
            s.spec_until = 0;
            s.spec_peaks = [0; led::DISPLAY_COLS];
            s.dirty = true;
        }
        let idle = s.idle(now);
        let steps = if idle == Idle::Dark { 0 } else { n.min(MAX_CATCH_UP_MS) };
        #[cfg(feature = "feat-spectrum")]
        let spec_active = s.spec_until != 0;
        #[cfg(not(feature = "feat-spectrum"))]
        let spec_active = false;
        if spec_active {
            #[cfg(feature = "feat-spectrum")]
            for _ in 0..steps {
                s.spec_peak_ms = s.spec_peak_ms.saturating_add(1);
                if s.spec_peak_ms >= super::super::spectrum_fx::SPEC_PEAK_DECAY_MS {
                    s.spec_peak_ms = 0;
                    for c in 0..led::DISPLAY_COLS {
                        let bar_rows = s.spec_bars[c].saturating_add(7) / 8;
                        if s.spec_peaks[c] > bar_rows {
                            s.spec_peaks[c] -= 1;
                            s.dirty = true;
                        }
                    }
                }
            }
        } else {
            if s.keys_animated() {
                let look = s.keys.look();
                (0..steps).for_each(|_| s.fx_keys.tick_ms(&look));
            }
            if s.logo_animated() {
                let look = s.logo.look();
                (0..steps).for_each(|_| s.fx_logo.tick_ms(&look));
            }
        }
        // A new frame when a setting changed, every `frame_ms` while something moves or fades, and when Caps Lock
        // changed.
        let fading = s.lit && s.fading(now);
        let moving = fading || s.spec_animated() || s.keys_animated() || s.logo_animated() || s.blink.is_some();
        let due = moving && now.saturating_sub(s.last_frame) >= ticks(s.frame_ms(caps, fading));
        if !(s.dirty || due || caps != s.shown_caps) {
            return None;
        }
        // Compose only when the frame can go out at once (the chain is between transfers), so that every dithered
        // frame is shown; until then try again on the next pass.
        if !led::ready() {
            s.dirty = true;
            return None;
        }
        #[cfg(feature = "feat-spectrum")]
        if s.spec_until != 0 {
            super::super::spectrum_fx::step_fx(s.spec_style, &s.spec_bars, s.spec_meta);
        }
        let level = s.brightness(now);
        let out = s.compose(now, caps, level, fading);
        (s.shown_caps, s.shown_level, s.last_frame) = (caps, level, now);
        s.dirty = false;
        (out != s.sent).then_some(out)
    });
    if let Some(out) = frame {
        for (i, &c) in out.iter().enumerate() {
            let _ = led::set(i, i, c);
        }
        let lit = out.iter().any(|c| *c != [0; 3]);
        with_state(|s| {
            s.sent = out;
            s.lit = lit;
        });
        if lit { led::show() } else { release() }
    }
    let due = with_state(|s| s.save_due.is_some_and(|t| now >= t));
    if due && battery::radio_clear_for(SAVE_GUARD_US) {
        save();
    }
}

/// Write the current settings as the next record (erasing the sector first when it is full).
fn save() {
    let Some((record, slot)) = with_state(|s| {
        s.save_due = None;
        s.next_slot.map(|slot| (encode(s), slot))
    }) else {
        return;
    };
    let Some(sector) = flash::settings_sector() else { return };
    let start = rt::mtime();
    let erase = slot >= SLOTS;
    let slot = if erase { 0 } else { slot };
    let result = if erase {
        erase_and_write(sector, Some(&record), None, None, None)
    } else {
        flash::program(sector + slot * SLOT, &record)
    };
    let us = ((rt::mtime() - start) * 1_000_000 / rt::mtime_hz() as u64) as u32;
    with_state(|s| {
        s.last_save_us = us;
        s.erases += erase as u32;
        match result {
            Ok(()) => {
                s.saves += 1;
                s.save_error = None;
                s.next_slot = Some(slot + 1);
            }
            Err(e) => {
                s.save_error = Some(e);
                // Start over on a freshly erased sector; keep the change for the retry, unless a newer one comes.
                s.next_slot = Some(SLOTS);
                s.save_due.get_or_insert(rt::mtime() + ticks(RETRY_MS));
            }
        }
    });
    let mut l = Line::new();
    let _ = match result {
        Ok(()) => write!(
            l,
            "backlight: saved (record {} of {SLOTS}{}, {} ms)",
            slot + 1,
            if erase { ", sector erased first" } else { "" },
            us / 1000
        ),
        Err(e) => write!(l, "backlight: save failed ({e}); trying again on an erased sector in 60 s"),
    };
    console::log_line(&l);
}

/// Erase `settings_sector()` and write back the current lighting state (if one was saved before), `pair`, `mode` and
/// `afh` (`None`: what the sector holds now). For `srf` when all 7 pairing slots are full, and for
/// `save_wireless_mode`/`save_afh_map` when their logs are full.
pub(crate) fn rewrite_sector(
    pair: Option<crate::srf::PairInfo>,
    mode: Option<u8>,
    afh_word: Option<u32>,
) -> Result<(), flash::Error> {
    let Some(sector) = flash::settings_sector() else {
        return Err(flash::Error::OutOfBounds);
    };
    let record = with_state(|s| (s.next_slot.unwrap_or(0) > 0).then(|| encode(s)));
    let result = erase_and_write(sector, record.as_ref().map(|r| &r[..]), pair, mode, afh_word);
    // After an error, the next save starts over on an erased sector (as in `save`).
    with_state(|s| s.next_slot = Some(if result.is_ok() { record.is_some() as u32 } else { SLOTS }));
    result
}

/// Erase `sector`, then write `record` (a lighting record) at slot 0, `pair` (at `0x6FF20`), `mode` (the wireless
/// mode log's first entry) and `afh_word` (the AFH map log's first entry); `None` keeps what the sector held.
fn erase_and_write(
    sector: u32,
    record: Option<&[u8]>,
    pair: Option<crate::srf::PairInfo>,
    mode: Option<u8>,
    afh_word: Option<u32>,
) -> Result<(), flash::Error> {
    let pair = pair.or_else(crate::srf::PairInfo::from_store);
    let mode = mode.or_else(saved_wireless_mode);
    let afh_word = afh_word.or_else(|| afh_log().map(|(_, _, w)| w).filter(|&w| w >> 24 == 0xA5));
    flash::erase_sector(sector)?;
    if let Some(r) = record {
        flash::program(sector, r)?;
    }
    if let Some(p) = pair {
        p.write_at_slot0(sector)?;
    }
    if let Some(m) = mode {
        flash::program(sector + MODE_LOG, &[mode_tag(m)])?;
    }
    if let Some(w) = afh_word {
        flash::program(sector + AFH_LOG, &w.to_le_bytes())?;
    }
    Ok(())
}

/// Append-only wireless mode log in the unused tail of slot 0 (`0x6F180..0x6F200`, after the longest record
/// `RECORD_1`): one byte `0xF0 | mode` per change (`0` = 2.4G, `1..=3` = BT1..BT3); the last one counts.
const MODE_LOG: u32 = 0x180;
const MODE_LOG_LEN: usize = 128;
const _: () = assert!(MAX_RECORD as u32 <= MODE_LOG && MODE_LOG + MODE_LOG_LEN as u32 <= SLOT);

fn mode_tag(mode: u8) -> u8 {
    0xF0 | (mode & 3)
}

/// The settings sector, the log's first free entry and the entry before it (`0xFF`: none).
fn mode_log() -> Option<(u32, usize, u8)> {
    let sector = flash::settings_sector()?;
    let mut log = [0xFF; MODE_LOG_LEN];
    flash::read_raw(sector + MODE_LOG, &mut log).ok()?;
    let next = log.iter().position(|&b| b == 0xFF).unwrap_or(MODE_LOG_LEN);
    Some((sector, next, if next > 0 { log[next - 1] } else { 0xFF }))
}

/// The wireless mode last recorded by `save_wireless_mode`, if any.
pub fn saved_wireless_mode() -> Option<u8> {
    let (_, _, last) = mode_log()?;
    (last & 0xFC == 0xF0).then_some(last & 3)
}

/// Record the wireless mode for the next start (`0` = 2.4G, `1..=3` = BT1..BT3), unless it is already the last entry.
/// A full log is started over on an erased sector (`rewrite_sector`, about 25 ms once every 128 changes).
pub fn save_wireless_mode(mode: u8) {
    let Some((sector, next, last)) = mode_log() else { return };
    let tag = mode_tag(mode);
    if last == tag {
        return;
    }
    let _ = if next < MODE_LOG_LEN {
        flash::program(sector + MODE_LOG + next as u32, &[tag])
    } else {
        rewrite_sector(None, Some(mode), None)
    };
}

/// Append-only AFH channel-map log in the unused tail of slot 1 (`0x6F380..0x6F400`): 32 entries of 4 bytes
/// (`0xA5 << 24 | mask`, 18-bit slot mask from `afh::map_to_slots`, little-endian); the last valid one counts.
const AFH_LOG: u32 = SLOT + 0x180;
const AFH_LOG_ENTRIES: usize = 32;
const _: () = assert!(RECORD_1 as u32 <= 0x180 && 0x180 + (AFH_LOG_ENTRIES * 4) as u32 <= SLOT);

#[inline(never)]
fn afh_log() -> Option<(u32, usize, u32)> {
    let sector = flash::settings_sector()?;
    let mut log = [0xFFu8; AFH_LOG_ENTRIES * 4];
    flash::read_raw(sector + AFH_LOG, &mut log).ok()?;
    let (mut next, mut last) = (0usize, u32::MAX);
    for c in log.chunks_exact(4) {
        let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        if w == u32::MAX {
            break;
        }
        last = w;
        next += 1;
    }
    Some((sector, next, last))
}

/// The last settled AFH channel map saved before deep sleep, if any.
pub fn saved_afh_map() -> Option<[u8; 5]> {
    let (_, _, last) = afh_log()?;
    let mask = last & 0x3_FFFF;
    (last >> 24 == 0xA5 && mask.count_ones() >= 2).then(|| crate::afh::slots_to_map(mask))
}

/// Persist the settled AFH channel map for the next wake, unless it is wide/invalid or already the last entry.
pub fn save_afh_map(map: [u8; 5]) {
    let mask = crate::afh::map_to_slots(map);
    if map == crate::srf::CHANNEL_MAP_WIDE || mask.count_ones() < 2 {
        return;
    }
    let Some((sector, next, last)) = afh_log() else { return };
    let word = 0xA500_0000 | mask;
    if last == word {
        return;
    }
    let _ = if next < AFH_LOG_ENTRIES {
        flash::program(sector + AFH_LOG + (next * 4) as u32, &word.to_le_bytes())
    } else {
        rewrite_sector(None, None, Some(word))
    };
}

/// For the emulator (`BACKLIGHT_SELFTEST`): verifies legacy v3 record decode and `STAT` without Lighting Tables,
/// then sets keys on in the custom mode at level 3 with Esc (LED 5) orange and saves a v4 record at once.
/// True once that save is done (the emulator stops at the answer).
pub fn selftest() -> bool {
    with_state(|s| {
        if s.save_due.is_none() {
            if s.saves > 0 {
                return true;
            }
            // Verify legacy v3 backward-compatible decode (keys legacy level 4 -> perceptual level 9, custom_hsv = false).
            let mut v3 = [0u8; MAX_RECORD];
            v3[..4].copy_from_slice(&MAGIC);
            v3[4] = 3;
            v3[5] = 1; // keys on, rainbow false
            v3[6..10].copy_from_slice(&[4, 4, 2, 3]); // legacy level 4, STAT, speed 2, green
            v3[10..14].copy_from_slice(&[3, 1, 3, 0]);
            let crc = crc32(&v3[..RECORD_3 - 4]);
            v3[RECORD_3 - 4..RECORD_3].copy_from_slice(&crc.to_le_bytes());
            let Some((v3_keys, _, _, _, _, _)) = decode(&v3) else { return false };
            if !(v3_keys.on && v3_keys.level == 9 && v3_keys.brightness == brightness_for_level(9) && !v3_keys.custom_hsv)
            {
                return false;
            }

            // Verify STAT renders without Lighting Tables when custom HSV is set.
            if !effects::tables_loaded() {
                s.keys = Zone {
                    on: true,
                    mode: STAT,
                    brightness: 0x30,
                    hsv: [85, 255],
                    custom_hsv: true,
                    rainbow: false,
                    ..KEYS_DEFAULT
                };
                if s.key_colour(0) != [0, 255, 0] {
                    return false;
                }
            }

            s.keys = Zone { on: true, level: 7, brightness: brightness_for_level(7), mode: CUSTOM, ..KEYS_DEFAULT };
            s.custom[0] = [0xFF, 0x80, 0x00];
            s.restart_keys();
            s.save_due = Some(rt::mtime());
        }
        false
    })
}

const USAGE: &str = "usage: backlight [on|off | level N | mode N|custom | speed N | colour N|rainbow | I[-J]|all R G B | \
                     paint R G B | paint off | logo on|off|level N|mode N|speed N|colour N|rainbow | \
                     logo dither on|off]";

fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

fn rgb(w: &[&str]) -> Option<[u8; 3]> {
    match w {
        &[r, g, b] => {
            let c = [number(r)?, number(g)?, number(b)?];
            c.iter().all(|&v| v <= 255).then(|| c.map(|v| v as u8))
        }
        _ => None,
    }
}

/// One zone's setting from the console; `Err` is the message for a bad value.
fn set_zone(z: &mut Zone, w: &[&str], modes: u8, custom: u8) -> Result<(), &'static str> {
    let n = |v: &str, max: u32| number(v).filter(|&v| v <= max).map(|v| v as u8);
    match w {
        ["on"] => {
            z.on = true;
            if z.brightness == 0 {
                z.set_level(LEVELS);
            }
        }
        ["off"] => z.on = false,
        ["level", v] => z.set_level(n(v, LEVELS as u32).ok_or("level: 0 to 10")?),
        ["mode", "custom"] if custom != 0 => z.mode = custom,
        ["mode", v] => z.mode = n(v, modes as u32).ok_or("mode: 0 (dark) to the last mode")?,
        ["speed", v] => z.speed = n(v, SPEEDS as u32 - 1).ok_or("speed: 0 (fastest) to 4")?,
        ["colour", "rainbow"] => z.rainbow = true,
        ["colour", v] => {
            let c = n(v, 7).ok_or("colour: 0-7 (red, orange, yellow, green, cyan, blue, purple, white)")?;
            z.rainbow = false;
            z.set_preset_colour(c);
        }
        _ => return Err(USAGE),
    }
    Ok(())
}

/// `backlight`: change a setting; then the state.
pub async fn command(args: &str) {
    let mut words = [""; 5];
    let mut n = 0;
    for word in args.split_ascii_whitespace() {
        if n == words.len() {
            return outln!("{USAGE}");
        }
        words[n] = word;
        n += 1;
    }
    let result = match &words[..n] {
        [] => Ok(()),
        ["paint", "off"] => Ok(with_state(|s| s.paint = None)),
        ["paint", c @ ..] => match rgb(c) {
            Some(c) => Ok(with_state(|s| {
                s.paint = Some((c, rt::mtime() + ticks(PAINT_MS)));
                if !s.keys.on || s.keys.mode != CUSTOM {
                    s.keys.on = true;
                    s.keys.mode = CUSTOM;
                    if s.keys.brightness == 0 {
                        s.keys.set_level(s.keys.level.max(1));
                    }
                    s.restart_keys();
                }
            })),
            None => Err(USAGE),
        },
        // RAM only: for comparing the logo with and without dithering on silicon.
        ["logo", "dither", v @ ("on" | "off")] => Ok(with_state(|s| {
            s.dither = *v == "on";
            s.dirty = true;
        })),
        ["logo", w @ ..] => with_state(|s| {
            let r = set_zone(&mut s.logo, w, LOGO_FOLLOW, 0);
            if r.is_ok() {
                s.restart_logo();
            }
            r
        }),
        w @ ["on" | "off" | "level" | "mode" | "speed" | "colour", ..] => with_state(|s| {
            let r = set_zone(&mut s.keys, w, CUSTOM, CUSTOM);
            if r.is_ok() {
                s.restart_keys();
            }
            r
        }),
        [spec, c @ ..] => {
            let range = match *spec {
                "all" => Some((led::FIRST_KEY, N - 1)),
                _ => {
                    let (a, b) = spec.split_once('-').unwrap_or((spec, spec));
                    number(a).zip(number(b)).map(|(a, b)| (a as usize, b as usize))
                }
            };
            match (range, rgb(c)) {
                (Some((a, b)), Some(c)) if led::FIRST_KEY <= a && a <= b && b < N => Ok(with_state(|s| {
                    s.custom[a - led::FIRST_KEY..=b - led::FIRST_KEY].fill(c);
                    s.changed();
                })),
                (Some(_), Some(_)) => Err("backlight: key LEDs 5-88"),
                _ => Err(USAGE),
            }
        }
    };
    if let Err(e) = result {
        return outln!("{e}");
    }
    let now = rt::mtime();
    let (keys, logo, dither, idle, idle_cfg, quiet, tables) = with_state(|s| {
        (s.keys, s.logo, s.dither, s.idle(now), s.idle_cfg, now.saturating_sub(s.activity), effects::tables_loaded())
    });
    outln!(
        "keys: {}; logo: {}, dither {}",
        ZoneText(&keys, CUSTOM),
        ZoneText(&logo, 0),
        if dither { "on" } else { "off" }
    );
    outln!(
        "idle: {} ({} s since the last key; dim after {} s to {} %, dark after {} s); \
         caps lock {}; effect tables {}; LEDs 0-88 lit: {}",
        match idle {
            Idle::Active => "active",
            Idle::Dimmed => "dimmed",
            Idle::Dark => "dark",
        },
        quiet / rt::mtime_hz() as u64,
        idle_cfg.dim_after_s,
        idle_cfg.dim_percent,
        idle_cfg.off_after_s,
        if super::super::host_leds() & 2 != 0 { "on" } else { "off" },
        if tables { "loaded" } else { "missing" },
        shown()
    );
    let (save_due, next_slot, paint, saves, erases, last_us, error) =
        with_state(|s| (s.save_due, s.next_slot, s.paint, s.saves, s.erases, s.last_save_us, s.save_error));
    let mut l = Line::new();
    let _ = match (next_slot, save_due) {
        (None, _) => write!(l, "not saved: no settings sector"),
        (Some(_), Some(t)) => write!(l, "changes not saved yet (due in {} ms)", t.saturating_sub(now) * 1000 / rt::mtime_hz() as u64),
        (Some(slot), None) if slot >= SLOTS => write!(l, "saved; the sector is full, the next save erases it"),
        (Some(slot), None) => write!(l, "saved; the next save is record {} of {SLOTS}", slot + 1),
    };
    let _ = write!(l, "; saves {saves}, erases {erases} since start-up, last {last_us} us");
    if let Some(e) = error {
        let _ = write!(l, ", last save failed: {e}");
    }
    console::out_line(&l).await;
    if let Some((c, until)) = paint {
        outln!(
            "painting {} {} {}: keys take this colour until Esc ({} s left without a key)",
            c[0],
            c[1],
            c[2],
            until.saturating_sub(now) / rt::mtime_hz() as u64
        );
    }
}


/// Compact `logo [on|off|mode 0-5|level 0-10|speed 0-4|colour 0-7|colour rainbow]` command for `ctrl87-rmk`.
#[cfg(feature = "rmk")]
pub async fn logo_command_rmk(args: &str) {
    let mut words = [""; 3];
    let mut n = 0;
    for w in args.split_ascii_whitespace() {
        if n == words.len() {
            return outln!("usage: logo [on|off|mode 0-5|level 0-10|speed 0-4|colour 0-7|colour rainbow]");
        }
        words[n] = w;
        n += 1;
    }
    if n > 0 {
        let res = with_state(|s| {
            let r = set_zone(&mut s.logo, &words[..n], LOGO_FOLLOW, 0);
            if r.is_ok() {
                s.restart_logo();
            }
            r
        });
        if let Err(e) = res {
            return outln!("{e}");
        }
    }
    let logo = with_state(|s| s.logo);
    outln!("logo: {}", ZoneText(&logo, 0));
}

/// Compact `backlight [on|off | level 0-10 | idle ... | custom ...]` command for `ctrl87-rmk`:
/// - `backlight` -> prints `keys: ...` and `idle: ...`
/// - `backlight on|off | level 0..10` -> toggles or sets key backlight brightness
/// - `backlight idle [dim off|10..3600 | off off|10..3600 | pct 5..90]`
/// - `backlight custom [get | set IDX HEX | fill RRGGBB | mode]`
#[cfg(feature = "rmk")]
pub async fn command_rmk(args: &str) {
    let mut w = args.split_ascii_whitespace();
    let (a, b, c, d, e) = (w.next(), w.next(), w.next(), w.next(), w.next());
    if matches!(
        (a, b, c),
        (None, ..) | (Some("on" | "off"), None, ..) | (Some("level"), Some(_), None)
    ) {
        let mut show_idle = false;
        let keys = match (a, b) {
            (None, _) => {
                show_idle = true;
                with_state(|s| s.keys)
            }
            (Some(op), _) if op == "on" || op == "off" => with_state(|s| {
                s.keys.on = op == "on";
                if s.keys.on && s.keys.brightness == 0 {
                    s.keys.set_level(LEVELS);
                }
                s.restart_keys();
                s.keys
            }),
            (Some("level"), Some(v)) => {
                let Some(lvl) = v.parse::<u8>().ok().filter(|&l| l <= LEVELS) else {
                    return outln!("level: 0..{LEVELS}");
                };
                with_state(|s| {
                    s.keys.set_level(lvl);
                    s.changed();
                    s.keys
                })
            }
            _ => unreachable!(),
        };
        outln!("keys: {}", ZoneText(&keys, CUSTOM));
        if show_idle {
            let cfg = with_state(|s| s.idle_cfg);
            outln!("idle: dim={}s off={}s pct={}%", cfg.dim_after_s, cfg.off_after_s, cfg.dim_percent);
        }
        return;
    }
    match (a, b, c, d, e) {
        (Some("idle"), None, ..) => {
            let cfg = with_state(|s| s.idle_cfg);
            outln!("idle: dim={}s off={}s pct={}%", cfg.dim_after_s, cfg.off_after_s, cfg.dim_percent);
        }
        (Some("idle"), Some("dim"), Some(v), None, _) => {
            let Some(dim) = parse_idle_s(v) else { return outln!("dim: off|10..3600") };
            let cfg = with_state(|s| {
                set_dim_after(&mut s.idle_cfg, dim);
                s.changed();
                s.idle_cfg
            });
            outln!("idle: dim={}s off={}s pct={}%", cfg.dim_after_s, cfg.off_after_s, cfg.dim_percent);
        }
        (Some("idle"), Some("off"), Some(v), None, _) => {
            let Some(off) = parse_idle_s(v) else { return outln!("off: off|10..3600") };
            let cfg = with_state(|s| {
                set_off_after(&mut s.idle_cfg, off);
                s.changed();
                s.idle_cfg
            });
            outln!("idle: dim={}s off={}s pct={}%", cfg.dim_after_s, cfg.off_after_s, cfg.dim_percent);
        }
        (Some("idle"), Some("pct"), Some(v), None, _) => {
            let Some(pct) = v.parse::<u8>().ok().filter(|&p| valid_dim_percent(p)) else {
                return outln!("pct: {DIM_PCT_MIN}..{DIM_PCT_MAX}");
            };
            let cfg = with_state(|s| {
                s.idle_cfg.dim_percent = pct;
                s.changed();
                s.idle_cfg
            });
            outln!("idle: dim={}s off={}s pct={}%", cfg.dim_after_s, cfg.off_after_s, cfg.dim_percent);
        }
        (Some("custom"), None | Some("get"), None, ..) => {
            let custom = with_state(|s| s.custom);
            for base in (0..KEYS).step_by(14) {
                let mut l = Line::new();
                let _ = write!(l, "custom {base}: ");
                for c in &custom[base..(base + 14).min(KEYS)] {
                    let _ = write!(l, "{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
                }
                let _ = l.write_str("\r\n");
                console::out_line(&l).await;
            }
        }
        (Some("custom"), Some("set"), Some(idx_s), Some(hex), None) => {
            let Some(idx) = idx_s.parse::<usize>().ok().filter(|&i| i < KEYS) else {
                return outln!("custom: idx 0..83");
            };
            let hb = hex.as_bytes();
            let count = hb.len() / 6;
            if hb.len() % 6 != 0 || !(1..=8).contains(&count) || idx + count > KEYS {
                return outln!("custom: 1..8 RRGGBB entries fitting in 0..84");
            }
            let mut parsed = [[0u8; 3]; 8];
            for i in 0..count {
                let Some(c) = parse_rgb_hex(&hb[i * 6..i * 6 + 6]) else {
                    return outln!("custom: bad hex");
                };
                parsed[i] = c;
            }
            with_state(|s| {
                s.custom[idx..idx + count].copy_from_slice(&parsed[..count]);
                s.changed();
            });
            outln!("custom: ok");
        }
        (Some("custom"), Some("fill"), Some(hex), None, _) => {
            let Some(c) = parse_rgb_hex(hex.as_bytes()) else { return outln!("custom: RRGGBB") };
            with_state(|s| {
                s.custom.fill(c);
                s.changed();
            });
            outln!("custom: ok");
        }
        (Some("custom"), Some("mode"), None, ..) => {
            with_state(|s| {
                s.keys.on = true;
                s.keys.mode = CUSTOM;
                if s.keys.brightness == 0 {
                    s.keys.set_level(s.keys.level.max(1));
                }
                s.restart_keys();
            });
            outln!("custom: mode on");
        }
        _ => outln!("usage: backlight [on|off | level 0-10 | idle [dim|off|pct V] | custom [get|set IDX HEX|fill RRGGBB|mode]]"),
    }
}
} // mod imp

#[cfg(feature = "feat-backlight")]
pub use imp::*;

#[cfg(not(feature = "feat-backlight"))]
mod stub {
    use crate::flash;
    use crate::led;
    use crate::matrix::Event;
    use super::super::{alert, screen};

    pub const LEVELS: u8 = crate::backlight_cfg::BRIGHTNESS_LEVELS;
    const SLOT: u32 = 512;
    const MODE_LOG: u32 = 0x180;
    const MODE_LOG_LEN: usize = 128;
    const AFH_LOG: u32 = SLOT + 0x180;
    const AFH_LOG_ENTRIES: usize = 32;

    fn mode_tag(mode: u8) -> u8 { 0xF0 | (mode & 3) }

    fn mode_log() -> Option<(u32, usize, u8)> {
        let sector = flash::settings_sector()?;
        let mut log = [0xFF; MODE_LOG_LEN];
        flash::read_raw(sector + MODE_LOG, &mut log).ok()?;
        let next = log.iter().position(|&b| b == 0xFF).unwrap_or(MODE_LOG_LEN);
        Some((sector, next, if next > 0 { log[next - 1] } else { 0xFF }))
    }

    fn afh_log() -> Option<(u32, usize, u32)> {
        let sector = flash::settings_sector()?;
        let mut log = [0xFFu8; AFH_LOG_ENTRIES * 4];
        flash::read_raw(sector + AFH_LOG, &mut log).ok()?;
        let (mut next, mut last) = (0usize, u32::MAX);
        for c in log.chunks_exact(4) {
            let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            if w == u32::MAX { break; }
            last = w;
            next += 1;
        }
        Some((sector, next, last))
    }

    pub(crate) fn rewrite_sector(
        pair: Option<crate::srf::PairInfo>,
        mode: Option<u8>,
        afh_word: Option<u32>,
    ) -> Result<(), flash::Error> {
        let Some(sector) = flash::settings_sector() else {
            return Err(flash::Error::OutOfBounds);
        };
        let pair = pair.or_else(crate::srf::PairInfo::from_store);
        let mode = mode.or_else(saved_wireless_mode);
        let afh_word = afh_word.or_else(|| afh_log().map(|(_, _, w)| w).filter(|&w| w >> 24 == 0xA5));
        flash::erase_sector(sector)?;
        if let Some(p) = pair { p.write_at_slot0(sector)?; }
        if let Some(m) = mode { flash::program(sector + MODE_LOG, &[mode_tag(m)])?; }
        if let Some(w) = afh_word { flash::program(sector + AFH_LOG, &w.to_le_bytes())?; }
        Ok(())
    }

    pub fn saved_wireless_mode() -> Option<u8> {
        let (_, _, last) = mode_log()?;
        (last & 0xFC == 0xF0).then_some(last & 3)
    }

    pub fn save_wireless_mode(mode: u8) {
        let Some((sector, next, last)) = mode_log() else { return };
        let tag = mode_tag(mode);
        if last == tag { return; }
        let _ = if next < MODE_LOG_LEN {
            flash::program(sector + MODE_LOG + next as u32, &[tag])
        } else {
            rewrite_sector(None, Some(mode), None)
        };
    }

    pub fn saved_afh_map() -> Option<[u8; 5]> {
        let (_, _, last) = afh_log()?;
        let mask = last & 0x3_FFFF;
        (last >> 24 == 0xA5 && mask.count_ones() >= 2).then(|| crate::afh::slots_to_map(mask))
    }

    pub fn save_afh_map(map: [u8; 5]) {
        let mask = crate::afh::map_to_slots(map);
        if map == crate::srf::CHANNEL_MAP_WIDE || mask.count_ones() < 2 { return; }
        let Some((sector, next, last)) = afh_log() else { return };
        let word = 0xA500_0000 | mask;
        if last == word { return; }
        let _ = if next < AFH_LOG_ENTRIES {
            flash::program(sector + AFH_LOG + (next * 4) as u32, &word.to_le_bytes())
        } else {
            rewrite_sector(None, None, Some(word))
        };
    }

    pub fn load() {
        super::super::dotmatrix::restore(None);
    }
    pub fn shown() -> bool { false }
    pub fn release() {
        if screen::active() || alert::shown() || super::super::dotmatrix::lit() { led::show() } else { led::off() }
    }
    pub fn save_soon() {}
    pub fn idle_level() -> (u32, bool) { (256, false) }
    pub fn idle_wake_at(_shown_level: u32, _last_frame: u64, _frame_ms: u64) -> u64 { u64::MAX }
    pub fn painting() -> bool { false }
    pub fn key_event(_e: &Event) {}
    pub fn vialrgb_packet(_data: &mut [u8; 32]) -> bool { false }
    pub fn vendor_key(_func: u8, _down: bool) {}
    pub fn mode_label(_logo: bool, _mode: u8, _buf: &mut [u8; 3]) -> (Option<&str>, &'static str) { (None, "") }
    pub fn paint_key(_e: &Event) -> bool { false }
    pub fn set_spectrum(_style: u8, _theme: u8, _bars: &[u8; led::DISPLAY_COLS], _meta: [u8; 4]) {}
    pub fn clear_spectrum() {}
    pub fn wake_at() -> u64 { u64::MAX }
    pub fn poll() {}
    pub fn selftest() -> bool { true }
    pub async fn command(_args: &str) { outln!("backlight: disabled"); }
    #[cfg(feature = "rmk")]
    pub async fn logo_command_rmk(_args: &str) { outln!("logo: disabled"); }
    #[cfg(feature = "rmk")]
    pub async fn command_rmk(_args: &str) { outln!("backlight: disabled"); }
}

#[cfg(not(feature = "feat-backlight"))]
pub use stub::*;
