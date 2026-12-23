//! Compact shared live audio spectrum renderer for both the 16×12 dot-matrix display (`dotmatrix.rs`)
//! and the 84 keys + 5 Esc logo LEDs (`backlight.rs`).
//!
//! Designed for Bank A XIP flash headroom: all mutable animation state lives in `.bss` (zero flash bytes),
//! display and key rendering share one pixel evaluator, colour themes use one unified 3-stop palette table,
//! and Headbopper head-only sprites are 4-bit symmetric-packed (72 bytes total for both characters).

use core::cell::RefCell;

use critical_section::Mutex;

use crate::effects;
use crate::led::{DISPLAY_COLS, DISPLAY_ROWS, FIRST_KEY, KEY_LEDS};

pub const STYLE_VU: u8 = 0;
pub const STYLE_THEME: u8 = 1;
pub const STYLE_SYNTH: u8 = 2;
pub const STYLE_MIRROR: u8 = 3;
pub const STYLE_FIRE: u8 = 4;
pub const STYLE_SCOPE: u8 = 5;
pub const STYLE_TUNNEL: u8 = 6;
pub const STYLE_RAIN: u8 = 7;
pub const STYLE_ROOSTER: u8 = 8;
pub const STYLE_SHADES: u8 = 9;
pub const MAX_STYLE: u8 = STYLE_SHADES;

pub const FLAG_CLEAR: u8 = 0x01;
pub const FLAG_DISPLAY: u8 = 0x02;
pub const FLAG_KEYS: u8 = 0x04;

pub const MAX_LEVEL: u8 = (DISPLAY_ROWS * 8) as u8;
pub const SPEC_TIMEOUT_MS: u64 = 2000;
pub const SPEC_PEAK_DECAY_MS: u8 = 120;

const KEYS: usize = 84;
const KEY_ROWS: usize = 6;

const PAL_VU: u8 = 0;
const PAL_SYNTH: u8 = 1;
const PAL_OCEAN: u8 = 2;
const PAL_SUNSET: u8 = 3;
const PAL_TOXIC: u8 = 4;
const PAL_AMBER: u8 = 5;
const PAL_RED: u8 = 6;
const MODE_RAINBOW: u8 = 7;
const MODE_KB: u8 = 8;
const MODE_FIRE: u8 = 9;

/// Shared 3-stop colour palettes (7 × 3 × 3 = 63 bytes in flash).
const PALETTES: [[[u8; 3]; 3]; 7] = [
    [[0, 220, 40], [255, 190, 0], [255, 25, 15]],     // 0: Classic VU
    [[0, 210, 255], [220, 25, 235], [255, 110, 210]], // 1: Synthwave
    [[0, 60, 255], [0, 215, 255], [200, 250, 255]],   // 2: Ocean / Cyan CRT
    [[140, 20, 220], [255, 80, 20], [255, 215, 0]],   // 3: Sunset / Plasma
    [[0, 140, 30], [0, 240, 85], [190, 255, 210]],    // 4: Toxic / Matrix Green
    [[180, 60, 0], [255, 150, 0], [255, 235, 140]],   // 5: Amber CRT
    [[160, 0, 15], [255, 30, 30], [255, 180, 160]],   // 6: Red Alert
];

/// Theme table indexed by `[style][theme]` (`0..=9`, `0..=4`) -> palette / special colour mode (50 bytes).
const THEME_TABLE: [[u8; 5]; 10] = [
    [PAL_VU, PAL_SYNTH, MODE_KB, PAL_OCEAN, PAL_SUNSET],         // 0: Spectrum Bars
    [MODE_KB; 5],                                                 // 1: legacy Theme
    [PAL_SYNTH; 5],                                               // 2: legacy Synth
    [MODE_RAINBOW, PAL_SYNTH, PAL_VU, PAL_OCEAN, MODE_KB],        // 3: Winamp Mirror
    [MODE_FIRE, PAL_OCEAN, PAL_TOXIC, PAL_SYNTH, MODE_KB],        // 4: Audio Fire
    [PAL_OCEAN, PAL_TOXIC, PAL_SYNTH, PAL_AMBER, MODE_KB],        // 5: Oscilloscope
    [MODE_RAINBOW, PAL_SYNTH, PAL_SUNSET, PAL_OCEAN, MODE_KB],    // 6: Milkdrop
    [PAL_TOXIC, PAL_OCEAN, PAL_RED, PAL_SYNTH, MODE_KB],          // 7: Matrix Rain
    [PAL_SYNTH; 5],                                               // 8: Headbopper
    [PAL_SYNTH; 5],                                               // 9: legacy Shades
];

#[derive(Clone, Copy)]
pub struct Meta {
    pub bass: u8,
    pub mid: u8,
    pub high: u8,
    pub beat: u8,
}

impl Meta {
    pub const ZERO: Self = Self { bass: 0, mid: 0, high: 0, beat: 0 };

    pub fn from_bytes_or_bars(raw: [u8; 4], bars: &[u8; DISPLAY_COLS]) -> Self {
        if raw != [0; 4] {
            return Self { bass: raw[0], mid: raw[1], high: raw[2], beat: raw[3] };
        }
        let bass = (((bars[0] as u16 + bars[1] as u16 + bars[2] as u16 + bars[3] as u16) * 255) / 384).min(255) as u8;
        let mid = (((bars[5] as u16 + bars[6] as u16 + bars[7] as u16 + bars[8] as u16) * 255) / 384).min(255) as u8;
        let high =
            (((bars[12] as u16 + bars[13] as u16 + bars[14] as u16 + bars[15] as u16) * 255) / 384).min(255) as u8;
        Self { bass, mid, high, beat: bass.saturating_sub(64).saturating_mul(2) }
    }
}

#[inline]
pub const fn decode_flags(flags: u8) -> (bool, bool, bool) {
    if flags & FLAG_CLEAR != 0 {
        return (true, false, false);
    }
    let disp = flags & FLAG_DISPLAY != 0;
    let keys = flags & FLAG_KEYS != 0;
    if !disp && !keys { (false, true, false) } else { (false, disp, keys) }
}

/// Upper nibble of `flags` (`0..=15`) selects the per-visualization colour theme / character.
#[inline]
pub const fn decode_theme(flags: u8) -> u8 {
    flags >> 4
}

/// Map legacy standalone styles (`STYLE_THEME`, `STYLE_SYNTH`, `STYLE_SHADES`) onto canonical `(style, theme)`.
#[inline]
pub const fn normalize_style_theme(style: u8, theme: u8) -> (u8, u8) {
    match style {
        STYLE_THEME => (STYLE_VU, 2),
        STYLE_SYNTH => (STYLE_VU, 1),
        STYLE_SHADES => (STYLE_ROOSTER, 1),
        _ => (style, theme),
    }
}

#[inline]
const fn theme_mode(style: u8, theme: u8) -> u8 {
    let s = if style as usize >= THEME_TABLE.len() { 0 } else { style as usize };
    let t = if theme as usize >= 5 { 0 } else { theme as usize };
    THEME_TABLE[s][t]
}

/// Whether `(style, theme)` follows the keyboard's live display/key colour or rainbow.
#[inline]
pub const fn uses_keyboard_theme(style: u8, theme: u8) -> bool {
    theme_mode(style, theme) == MODE_KB
}

#[inline]
pub const fn is_self_animated(style: u8) -> bool {
    matches!(style, STYLE_MIRROR | STYLE_FIRE | STYLE_TUNNEL | STYLE_RAIN | STYLE_ROOSTER | STYLE_SHADES)
}

#[inline(never)]
fn scale_rgb(rgb: [u8; 3], v: u8) -> [u8; 3] {
    let v = v as u16;
    [
        ((rgb[0] as u16 * v) >> 8) as u8,
        ((rgb[1] as u16 * v) >> 8) as u8,
        ((rgb[2] as u16 * v) >> 8) as u8,
    ]
}

#[inline(never)]
fn resolve_color(mode: u8, t: u8, rainbow: bool, phase: u8, fixed: [u8; 3]) -> [u8; 3] {
    match mode {
        MODE_RAINBOW => effects::wheel(phase.wrapping_add(t)),
        MODE_KB => if rainbow { effects::wheel(phase.wrapping_add(t)) } else { fixed },
        MODE_FIRE => {
            if t < 85 {
                [t.saturating_mul(3), 0, 0]
            } else if t < 170 {
                [255, (t - 85).saturating_mul(3), 0]
            } else {
                [255, 255, (t - 170).saturating_mul(3)]
            }
        }
        p => {
            let pal = PALETTES[(p as usize).min(PALETTES.len() - 1)];
            let (a, b, f) = if t < 128 { (pal[0], pal[1], (t << 1) as u16) } else { (pal[1], pal[2], ((t - 128) << 1) as u16) };
            let inv = 255 - f;
            [
                ((a[0] as u16 * inv + b[0] as u16 * f) >> 8) as u8,
                ((a[1] as u16 * inv + b[1] as u16 * f) >> 8) as u8,
                ((a[2] as u16 * inv + b[2] as u16 * f) >> 8) as u8,
            ]
        }
    }
}

fn prng_next(state: &mut u32) -> u8 {
    let mut x = if *state == 0 { 0x1357_9BDF } else { *state };
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x >> 24) as u8
}

// === Shared .bss animation state (0 flash bytes!) ===

struct FxState {
    fire: [u8; DISPLAY_ROWS * DISPLAY_COLS],
    rain_y: [u8; DISPLAY_COLS],
    rain_bri: [u8; DISPLAY_COLS],
    rings: [u8; 4],
    ring_slot: u8,
    last_beat: u8,
    tunnel_phase: u8,
    phase: u8,
    tick: u16,
    rng: u32,
}

static FX: Mutex<RefCell<FxState>> = Mutex::new(RefCell::new(FxState {
    fire: [0; DISPLAY_ROWS * DISPLAY_COLS],
    rain_y: [0; DISPLAY_COLS],
    rain_bri: [0; DISPLAY_COLS],
    rings: [0; 4],
    ring_slot: 0,
    last_beat: 0,
    tunnel_phase: 0,
    phase: 0,
    tick: 0,
    rng: 0,
}));

/// Advance shared autonomous animation state (fire, rain, milkdrop shockwaves, phase) by one frame.
#[inline(never)]
pub fn step_fx(style: u8, bars: &[u8; DISPLAY_COLS], meta: Meta) {
    critical_section::with(|cs| {
        let fx = &mut *FX.borrow_ref_mut(cs);
        fx.tick = fx.tick.wrapping_add(1);
        fx.phase = fx.phase.wrapping_add(2);
        match style {
            STYLE_FIRE => {
                for c in 0..DISPLAY_COLS {
                    let seed = (bars[c].min(MAX_LEVEL) as u16 * 3)
                        .saturating_add((prng_next(&mut fx.rng) & 0x1F) as u16)
                        .min(255) as u8;
                    fx.fire[(DISPLAY_ROWS - 1) * DISPLAY_COLS + c] = seed;
                }
                for r in 0..(DISPLAY_ROWS - 1) {
                    for c in 0..DISPLAY_COLS {
                        let below = fx.fire[(r + 1) * DISPLAY_COLS + c] as u16;
                        let bl = fx.fire[(r + 1) * DISPLAY_COLS + c.saturating_sub(1)] as u16;
                        let br = fx.fire[(r + 1) * DISPLAY_COLS + (c + 1).min(DISPLAY_COLS - 1)] as u16;
                        let cool = 16 + (prng_next(&mut fx.rng) & 0x17) as u16;
                        fx.fire[r * DISPLAY_COLS + c] = ((below * 5 + bl * 2 + br * 2) / 9).saturating_sub(cool) as u8;
                    }
                }
            }
            STYLE_TUNNEL => {
                fx.tunnel_phase = fx.tunnel_phase.wrapping_add(2u8.saturating_add(meta.mid >> 5));
                for r in fx.rings.iter_mut() {
                    if *r != 0 {
                        let nr = r.saturating_add(14);
                        *r = if nr >= 235 { 0 } else { nr };
                    }
                }
                if (meta.beat > 105 && fx.last_beat <= 105) || (meta.bass > 175 && (fx.tick & 3) == 0) {
                    fx.rings[(fx.ring_slot & 3) as usize] = 8;
                    fx.ring_slot = fx.ring_slot.wrapping_add(1);
                }
                fx.last_beat = meta.beat;
            }
            STYLE_RAIN => {
                for c in 0..DISPLAY_COLS {
                    let bar = bars[c].min(MAX_LEVEL);
                    let ny = fx.rain_y[c].saturating_add(1 + (bar >> 4));
                    if ny > 136 || (fx.tick == 1 && c > 0) {
                        fx.rain_y[c] = prng_next(&mut fx.rng) & 0x3F;
                        fx.rain_bri[c] = (bar as u16 * 3).min(255) as u8;
                    } else {
                        fx.rain_y[c] = ny;
                        fx.rain_bri[c] = fx.rain_bri[c].max((bar as u16 * 3).min(255) as u8);
                    }
                }
            }
            _ => {}
        }
    });
}

// === Hotline Miami Headbopper: 4-bit symmetric-packed 16×9 head-only sprites (36 bytes each, 72 bytes total!) ===

const HEAD_ROWS: usize = 9;

const HOTLINE_PAL: [[u8; 3]; 16] = [
    [0, 0, 0],
    [255, 35, 165],
    [170, 15, 110],
    [255, 175, 130],
    [210, 115, 85],
    [0, 240, 255],
    [15, 20, 45],
    [255, 255, 255],
    [0, 200, 230],
    [130, 30, 220],
    [255, 50, 140],
    [255, 25, 45],
    [255, 205, 0],
    [245, 242, 255],
    [185, 175, 210],
    [0, 245, 255],
];

const fn pal_idx(ch: u8) -> u8 {
    match ch {
        b'H' => 1,
        b'h' => 2,
        b'S' => 3,
        b's' => 4,
        b'G' => 5,
        b'g' => 6,
        b'W' => 7,
        b'J' => 8,
        b'j' => 9,
        b'C' => 10,
        b'R' => 11,
        b'Y' => 12,
        b'F' => 13,
        b'f' => 14,
        b'E' => 15,
        _ => 0,
    }
}

/// Packs left half (cols 0..8) of a 16×9 symmetric head sprite into 36 bytes (2 pixels/byte).
const fn pack_head(rows: [&[u8; 8]; HEAD_ROWS]) -> [u8; 36] {
    let mut out = [0u8; 36];
    let mut r = 0;
    while r < HEAD_ROWS {
        let mut c = 0;
        while c < 8 {
            out[r * 4 + (c / 2)] = (pal_idx(rows[r][c + 1]) << 4) | pal_idx(rows[r][c]);
            c += 2;
        }
        r += 1;
    }
    out
}

/// `[0]`: Rooster Mask head (16×9, no shoulders), `[1]`: Neon Shades head (16×9, no shoulders).
const HEAD_SPRITES: [[u8; 36]; 2] = [
    pack_head([
        b".....RRR",
        b"....RRRR",
        b"..FFFFFF",
        b".FFFEWFF",
        b".FFFFFFY",
        b".ffffFYY",
        b"..fffYYY",
        b"...fffRR",
        b"....ffff",
    ]),
    pack_head([
        b"...HHHHH",
        b"..HHHHHH",
        b".hhSSSSS",
        b".GGGGGGG",
        b".GgWWGgS",
        b"..GGGGGg",
        b"..hSSSSS",
        b"...sSSWW",
        b"....ssss",
    ]),
];

/// Unified pixel colour evaluator for both 16×12 display (`rows = 12`) and 16×6 keys (`rows = 6`).
#[inline(never)]
fn eval_pixel(
    style: u8,
    theme: u8,
    r: usize,
    c: usize,
    rows: usize,
    bar: u8,
    peak: u8,
    meta: Meta,
    rainbow: bool,
    phase: u8,
    fixed: [u8; 3],
    fx: &FxState,
) -> [u8; 3] {
    let h = (rows - 1) - r;
    let mode = theme_mode(style, theme);
    match style {
        STYLE_VU | STYLE_THEME | STYLE_SYNTH | STYLE_ROOSTER | STYLE_SHADES => {
            let lvl = if rows == 12 { bar } else { bar >> 1 };
            let full = (lvl >> 3) as usize;
            let rem = (lvl & 7) as u16;
            let pk = (if rows == 12 { peak } else { peak >> 1 }) as usize;
            if pk > 0 && h == pk - 1 && h >= full {
                [255, 255, 255]
            } else if h < full || (h == full && rem > 0) {
                let t = if mode == MODE_KB {
                    (c as u8) << 4
                } else {
                    let band = if rows == 12 {
                        if h <= 5 { 0 } else if h <= 8 { 128 } else { 255 }
                    } else if h <= 2 {
                        0
                    } else if h == 3 {
                        128
                    } else {
                        255
                    };
                    band
                };
                let base = resolve_color(mode, t, rainbow, phase, fixed);
                if h < full { base } else { base.map(|ch| ((ch as u16 * rem) >> 3) as u8) }
            } else if style == STYLE_ROOSTER || style == STYLE_SHADES {
                scale_rgb([90, 10, 80], 50u8.saturating_add(meta.beat >> 1))
            } else {
                [0; 3]
            }
        }
        STYLE_MIRROR => {
            let half_rows = rows >> 1;
            let dist = if r < half_rows { half_rows - 1 - r } else { r - half_rows };
            let reach = (bar as usize * half_rows * 8) / MAX_LEVEL as usize;
            let full = reach >> 3;
            let rem = (reach & 7) as u8;
            let bri = if dist < full {
                255
            } else if dist == full && rem > 0 {
                rem << 5
            } else {
                return [0; 3];
            };
            let t = if mode == MODE_RAINBOW {
                ((dist as u8) * 28).wrapping_add(140)
            } else if mode == MODE_KB {
                (c as u8) << 4
            } else {
                ((dist as u16 * 255) / half_rows.max(1) as u16) as u8
            };
            scale_rgb(resolve_color(mode, t, rainbow, phase, fixed), bri)
        }
        STYLE_FIRE => {
            let fr = if rows == 12 { r } else { r * 2 + 1 };
            let v = fx.fire[fr * DISPLAY_COLS + c];
            if v > 10 {
                let rgb = resolve_color(mode, v, rainbow, phase, fixed);
                if mode == MODE_FIRE { rgb } else { scale_rgb(rgb, v) }
            } else {
                [0; 3]
            }
        }
        STYLE_SCOPE => {
            let max_y = (rows.saturating_sub(2)) as u16;
            let y0 = (((MAX_LEVEL as u16 - bar as u16) * max_y + MAX_LEVEL as u16 / 2) / MAX_LEVEL as u16) as usize;
            if r == y0 || r == y0 + 1 {
                resolve_color(mode, if mode == MODE_KB { (c as u8) << 4 } else { 224 }, rainbow, phase, fixed)
            } else {
                [0; 3]
            }
        }
        STYLE_TUNNEL => {
            let dx = ((c as i32) * 2 - 15).abs();
            let dy = if rows == 12 { (r as i32) * 2 - 11 } else { (r as i32) * 4 - 10 }.abs();
            let base_d = (((dx + dy) * 3 + dx.max(dy) * 4) * 2).min(255) as u8;
            let warped_d = base_d.saturating_sub(bar >> 1);

            let mut ring_v = 0u16;
            for &rr in &fx.rings {
                if rr != 0 {
                    let diff = warped_d.abs_diff(rr);
                    if diff < 34 {
                        ring_v = ring_v.saturating_add(((34 - diff) as u16) * 8);
                    }
                }
            }
            let core_v = if base_d < 52 {
                ((52 - base_d) as u16 * (meta.bass as u16 + (meta.beat as u16 >> 1))) / 52
            } else {
                0
            };
            let a = warped_d.wrapping_sub(fx.tunnel_phase) & 0x7F;
            let wave = if a < 64 { a * 4 } else { (127 - a) * 4 };
            let band_energy = ((bar as u16 * 180) / MAX_LEVEL as u16).saturating_add(meta.mid as u16 >> 2);
            let plasma_v = (wave as u16 * band_energy) >> 8;

            let v = ring_v.max(core_v).saturating_add(plasma_v >> 1).min(255) as u8;
            if v < 12 {
                return [0; 3];
            }
            let t = (warped_d >> 1).wrapping_add(meta.high >> 2);
            let rgb = resolve_color(mode, t, rainbow, phase, fixed);
            scale_rgb(rgb, v)
        }
        STYLE_RAIN => {
            let head = (fx.rain_y[c] >> if rows == 12 { 3 } else { 4 }) as i16;
            let k = head - r as i16;
            let tail = if rows == 12 { 5 } else { 3 };
            if k >= 0 && k < tail {
                let bri = fx.rain_bri[c].max(64);
                let fade = ((tail - k) as u16 * bri as u16 / tail as u16) as u8;
                let t = if mode == MODE_KB { (c as u8) << 4 } else if k == 0 { 255 } else { 128 };
                scale_rgb(resolve_color(mode, t, rainbow, phase, fixed), fade)
            } else {
                [0; 3]
            }
        }
        _ => [0; 3],
    }
}

/// Render onto the 16×12 dot-matrix pixel buffer.
#[inline(never)]
pub fn draw_display(
    style: u8,
    theme: u8,
    bars: &[u8; DISPLAY_COLS],
    peaks: &[u8; DISPLAY_COLS],
    meta: Meta,
    rainbow: bool,
    phase: u8,
    fixed: [u8; 3],
    px: &mut [[u8; 3]; DISPLAY_ROWS * DISPLAY_COLS],
) {
    critical_section::with(|cs| {
        let fx = &*FX.borrow_ref(cs);
        if style == STYLE_ROOSTER || style == STYLE_SHADES {
            draw_hotline(theme != 0 || style == STYLE_SHADES, bars, meta, px);
            return;
        }
        if style == STYLE_SCOPE {
            let mode = theme_mode(STYLE_SCOPE, theme);
            let sample_y = |b: u8| -> usize {
                let clamped = b.min(MAX_LEVEL) as u16;
                (((MAX_LEVEL as u16 - clamped) * 10 + MAX_LEVEL as u16 / 2) / MAX_LEVEL as u16) as usize
            };
            for c in 0..DISPLAY_COLS {
                let y0 = sample_y(bars[c]);
                let t_col = (c as u8) << 4;
                let core = resolve_color(mode, if mode == MODE_KB { t_col } else { 255 }, rainbow, phase, fixed);
                let glow = resolve_color(mode, if mode == MODE_KB { t_col } else { 128 }, rainbow, phase, fixed);
                let (lo, hi) = if c > 0 {
                    let py = sample_y(bars[c - 1]);
                    (y0.min(py), (y0.max(py) + 1).min(DISPLAY_ROWS - 1))
                } else {
                    (y0, (y0 + 1).min(DISPLAY_ROWS - 1))
                };
                for r in 0..DISPLAY_ROWS {
                    let rgb = if r == y0 || r == y0 + 1 {
                        core
                    } else if r >= lo && r <= hi {
                        scale_rgb(glow, 195)
                    } else if r == 5 || r == 6 {
                        scale_rgb(glow, 22)
                    } else {
                        continue;
                    };
                    px[r * DISPLAY_COLS + c] = rgb;
                }
            }
            return;
        }
        for r in 0..DISPLAY_ROWS {
            for c in 0..DISPLAY_COLS {
                let p = eval_pixel(
                    style,
                    theme,
                    r,
                    c,
                    DISPLAY_ROWS,
                    bars[c].min(MAX_LEVEL),
                    peaks[c],
                    meta,
                    rainbow,
                    phase,
                    fixed,
                    fx,
                );
                if p != [0; 3] {
                    px[r * DISPLAY_COLS + c] = p;
                }
            }
        }
    });
}

fn draw_hotline(
    shades: bool,
    bars: &[u8; DISPLAY_COLS],
    meta: Meta,
    px: &mut [[u8; 3]; DISPLAY_ROWS * DISPLAY_COLS],
) {
    let pulse = 56u16.saturating_add((meta.beat as u16 * 130) >> 8).min(255) as u8;
    for r in 0..DISPLAY_ROWS {
        let from_bottom = (DISPLAY_ROWS - 1 - r) as u16;
        let bg = if r < 4 { [35, 5, 65] } else if r < 8 { [110, 15, 90] } else { [160, 45, 35] };
        let bg_scaled = scale_rgb(bg, if r & 1 == 0 { pulse } else { ((pulse as u16 * 184) >> 8) as u8 });
        for c in 0..DISPLAY_COLS {
            let bar_rows = (bars[c].min(MAX_LEVEL) as u16 * 11) / MAX_LEVEL as u16;
            px[r * DISPLAY_COLS + c] = if (c <= 1 || c >= 14) && from_bottom < bar_rows {
                scale_rgb(if c <= 1 { [0, 230, 255] } else { [255, 35, 165] }, 192u8.saturating_add(meta.beat >> 2))
            } else {
                bg_scaled
            };
        }
    }

    // 9-row head-only sprite bobs cleanly up and down (0..=3 rows) to the rhythm of the music.
    let punch = meta.beat.max(meta.bass);
    let y_shift: usize = if meta.beat > 155 || punch > 210 {
        3
    } else if meta.beat > 95 || punch > 150 {
        2
    } else if meta.beat > 40 || punch > 90 {
        1
    } else {
        0
    };
    let sprite = &HEAD_SPRITES[usize::from(shades)];
    let flash = meta.beat > 155;

    for sr in 0..HEAD_ROWS {
        let dr = sr + y_shift;
        if dr >= DISPLAY_ROWS {
            break;
        }
        for c in 0..DISPLAY_COLS {
            let sc = if c < 8 { c } else { 15 - c };
            let byte = sprite[sr * 4 + (sc >> 1)];
            let idx = if sc & 1 == 0 { byte & 0x0F } else { byte >> 4 };
            if idx == 0 {
                continue;
            }
            let mut rgb = HOTLINE_PAL[idx as usize];
            if flash && (idx == 5 || idx == 15) {
                rgb = [255, 255, 255];
            } else if flash && idx == 12 {
                rgb = [255, 240, 120];
            }
            px[dr * DISPLAY_COLS + c] = rgb;
        }
    }
}

/// Render onto the 84 key LEDs (`keys_out`) and 5 Esc logo LEDs (`logo_out`).
#[inline(never)]
pub fn draw_keys(
    style: u8,
    theme: u8,
    bars: &[u8; DISPLAY_COLS],
    peaks: &[u8; DISPLAY_COLS],
    meta: Meta,
    rainbow: bool,
    fixed: [u8; 3],
    keys_out: &mut [[u8; 3]; KEYS],
    logo_out: &mut [[u8; 3]; 5],
) {
    critical_section::with(|cs| {
        let fx = &*FX.borrow_ref(cs);
        for r in 0..KEY_ROWS {
            for c in 0..DISPLAY_COLS {
                let led = KEY_LEDS[r][c];
                if led == 0xFF || (led as usize) < FIRST_KEY || (led as usize) >= FIRST_KEY + KEYS {
                    continue;
                }
                let k = (led as usize) - FIRST_KEY;
                let bar = if led == 81 {
                    let mut sum = 0u16;
                    for sc in 3..=8 {
                        sum += bars[sc].min(MAX_LEVEL) as u16;
                    }
                    (sum / 6) as u8
                } else {
                    bars[c].min(MAX_LEVEL)
                };
                keys_out[k] =
                    eval_pixel(style, theme, r, c, KEY_ROWS, bar, peaks[c], meta, rainbow, fx.phase, fixed, fx);
            }
        }

        // 5 Esc logo LEDs (0 = top .. 4 = bottom) as a vertical bass VU strip
        let mode = theme_mode(style, theme);
        let logo_lvl = (meta.bass as u16 * 40 / 255) as usize;
        let full = logo_lvl >> 3;
        let rem = (logo_lvl & 7) as u16;
        for i in 0..5 {
            let h = 4 - i;
            if h < full || (h == full && rem > 0) {
                let t = ((h as u8) + 1) * 50;
                let base = resolve_color(mode, t, rainbow, fx.phase, fixed);
                logo_out[i] = if h < full { base } else { base.map(|ch| ((ch as u16 * rem) >> 3) as u8) };
            }
        }
    });
}
