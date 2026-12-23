//! Compact shared live audio spectrum renderer for both the 16×12 dot-matrix display (`dotmatrix.rs`)
//! and the 84 keys + 5 Esc logo LEDs (`backlight.rs`).
//!
//! Designed for Bank A XIP flash headroom: all mutable animation state lives in `.bss` (zero flash bytes),
//! display and key rendering share one pixel evaluator, and Headbopper sprites are 4-bit symmetric-packed
//! (192 bytes total for both characters).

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

const SPEC_PALETTE: [[[u8; 3]; 3]; 2] = [
    [[0, 220, 40], [255, 190, 0], [255, 25, 15]],     // VU
    [[0, 210, 255], [220, 25, 235], [255, 110, 210]], // Synthwave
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

#[inline]
pub const fn is_self_animated(style: u8) -> bool {
    matches!(style, STYLE_MIRROR | STYLE_FIRE | STYLE_TUNNEL | STYLE_RAIN | STYLE_ROOSTER | STYLE_SHADES)
}

fn scale_rgb(rgb: [u8; 3], v: u8) -> [u8; 3] {
    let v = v as u16;
    [
        ((rgb[0] as u16 * v) >> 8) as u8,
        ((rgb[1] as u16 * v) >> 8) as u8,
        ((rgb[2] as u16 * v) >> 8) as u8,
    ]
}

fn fire_color(v: u8) -> [u8; 3] {
    if v < 85 {
        [v.saturating_mul(3), 0, 0]
    } else if v < 170 {
        [255, (v - 85).saturating_mul(3), 0]
    } else {
        [255, 255, (v - 170).saturating_mul(3)]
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
    tunnel_phase: u8,
    phase: u8,
    tick: u16,
    rng: u32,
}

static FX: Mutex<RefCell<FxState>> = Mutex::new(RefCell::new(FxState {
    fire: [0; DISPLAY_ROWS * DISPLAY_COLS],
    rain_y: [0; DISPLAY_COLS],
    rain_bri: [0; DISPLAY_COLS],
    tunnel_phase: 0,
    phase: 0,
    tick: 0,
    rng: 0,
}));

/// Advance shared autonomous animation state (fire, rain, tunnel, phase) by one frame.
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
                fx.tunnel_phase = fx.tunnel_phase.wrapping_add(5u8.saturating_add(meta.bass >> 4));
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

// === Hotline Miami Headbopper: 4-bit symmetric-packed sprites (48 bytes/frame, 192 bytes total!) ===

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
    [240, 238, 250],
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

/// Packs left half (cols 0..8) of a 16×12 symmetric sprite into 48 bytes (2 pixels/byte).
const fn pack_half(rows: [&[u8; 8]; 12]) -> [u8; 48] {
    let mut out = [0u8; 48];
    let mut r = 0;
    while r < 12 {
        let mut c = 0;
        while c < 8 {
            out[r * 4 + (c / 2)] = (pal_idx(rows[r][c + 1]) << 4) | pal_idx(rows[r][c]);
            c += 2;
        }
        r += 1;
    }
    out
}

/// `[0]`: Rooster up, `[1]`: Rooster headbang, `[2]`: Shades up, `[3]`: Shades headbang.
/// Mid-bop uses `[0]` / `[2]` shifted down by 1 row!
const SPRITES: [[u8; 48]; 4] = [
    pack_half([
        b"......RR",
        b".....RRR",
        b"....FFFF",
        b"...FFEFW",
        b"...FFFFY",
        b"...FFFYY",
        b"....ffFF",
        b"....CCff",
        b"...JJCjY",
        b"..JJJJjY",
        b"..JJJJjY",
        b"..JJJJjY",
    ]),
    pack_half([
        b"........",
        b"........",
        b".....RRR",
        b"....FFFF",
        b"...FFWWW",
        b"...FFFYY",
        b"....ffYY",
        b"...CCCff",
        b"..JJJCjY",
        b"..JJJJjY",
        b"..JJJJjY",
        b"..JJJJjY",
    ]),
    pack_half([
        b".....HHH",
        b"....HHHH",
        b"...HHSSS",
        b"...HGGWG",
        b"...hSSSS",
        b"....hSSs",
        b".....hSS",
        b"....CCSS",
        b"...JJCjC",
        b"..JJJJjC",
        b"..JJJJjC",
        b"..JJJJjC",
    ]),
    pack_half([
        b"........",
        b"........",
        b"....HHHH",
        b"...HHHHH",
        b"...HGGWG",
        b"...hGGgS",
        b"....hSSs",
        b"...CCCWW",
        b"..JJJCjC",
        b"..JJJJjC",
        b"..JJJJjC",
        b"..JJJJjC",
    ]),
];

/// Unified pixel colour evaluator for both 16×12 display (`rows = 12`) and 16×6 keys (`rows = 6`).
#[inline(never)]
fn eval_pixel(
    style: u8,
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
    match style {
        STYLE_VU | STYLE_THEME | STYLE_SYNTH | STYLE_ROOSTER | STYLE_SHADES => {
            let lvl = if rows == 12 { bar } else { bar >> 1 };
            let full = (lvl >> 3) as usize;
            let rem = (lvl & 7) as u16;
            let pk = (if rows == 12 { peak } else { peak >> 1 }) as usize;
            if pk > 0 && h == pk - 1 && h >= full {
                [255, 255, 255]
            } else if h < full || (h == full && rem > 0) {
                let base = if style == STYLE_THEME {
                    if rainbow { effects::wheel(phase.wrapping_add((c as u8) << 4)) } else { fixed }
                } else {
                    let band = if rows == 12 {
                        if h <= 5 { 0 } else if h <= 8 { 1 } else { 2 }
                    } else if h <= 2 {
                        0
                    } else if h == 3 {
                        1
                    } else {
                        2
                    };
                    SPEC_PALETTE[usize::from(style != STYLE_VU)][band]
                };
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
            scale_rgb(effects::wheel(phase.wrapping_add((dist as u8) * 28).wrapping_add(140)), bri)
        }
        STYLE_FIRE => {
            let fr = if rows == 12 { r } else { r * 2 + 1 };
            let v = fx.fire[fr * DISPLAY_COLS + c];
            if v > 10 { fire_color(v) } else { [0; 3] }
        }
        STYLE_SCOPE => {
            let y8 = (((MAX_LEVEL as u16 - bar as u16) * ((rows as u16 - 1) * 8)) / MAX_LEVEL as u16) as i16;
            let dist = ((r as i16) * 8 - y8).abs();
            if dist < 10 {
                let glow = ((10 - dist) * 25).min(255) as u8;
                scale_rgb(if dist < 4 { [190, 255, 255] } else { [0, 215, 255] }, glow)
            } else if rows == 12 && r == 5 {
                [10, 28, 36]
            } else {
                [0; 3]
            }
        }
        STYLE_TUNNEL => {
            let dx = ((c as i32) * 2 - 15).abs();
            let dy = if rows == 12 { (r as i32) * 2 - 11 } else { (r as i32) * 4 - 10 }.abs();
            let dist = (((dx + dy) * 3 + dx.max(dy) * 4) >> 3) as u8;
            let a = dist.wrapping_mul(16).wrapping_sub(fx.tunnel_phase) & 0x7F;
            let wave = if a < 64 { a * 4 } else { (127 - a) * 4 };
            let energy =
                64u16.saturating_add((meta.bass as u16 * 3) / 4).saturating_add(meta.mid as u16 / 2).min(255);
            let v = ((wave as u16 * energy) >> 8) as u8;
            scale_rgb(effects::wheel(phase.wrapping_add(dist.wrapping_mul(14)).wrapping_add(meta.high >> 2)), v)
        }
        STYLE_RAIN => {
            let head = (fx.rain_y[c] >> if rows == 12 { 3 } else { 4 }) as i16;
            let k = head - r as i16;
            let tail = if rows == 12 { 5 } else { 3 };
            if k >= 0 && k < tail {
                let bri = fx.rain_bri[c].max(64);
                let fade = ((tail - k) as u16 * bri as u16 / tail as u16) as u8;
                scale_rgb(if k == 0 { [190, 255, 210] } else { [0, 240, 85] }, fade)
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
            draw_hotline(style == STYLE_SHADES, bars, meta, fx.tick, px);
            return;
        }
        for r in 0..DISPLAY_ROWS {
            for c in 0..DISPLAY_COLS {
                let p = eval_pixel(
                    style,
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
    tick: u16,
    px: &mut [[u8; 3]; DISPLAY_ROWS * DISPLAY_COLS],
) {
    let pulse = 56u16.saturating_add((meta.beat as u16 * 115) >> 8).min(255) as u8;
    for r in 0..DISPLAY_ROWS {
        let from_bottom = (DISPLAY_ROWS - 1 - r) as u16;
        let bg = if r < 4 { [35, 5, 65] } else if r < 8 { [110, 15, 90] } else { [160, 45, 35] };
        let bg_scaled = scale_rgb(bg, if r & 1 == 0 { pulse } else { ((pulse as u16 * 184) >> 8) as u8 });
        for c in 0..DISPLAY_COLS {
            let bar_rows = (bars[c].min(MAX_LEVEL) as u16 * 10) / MAX_LEVEL as u16;
            px[r * DISPLAY_COLS + c] = if (c <= 2 || c >= 13) && from_bottom < bar_rows {
                scale_rgb(if c <= 2 { [0, 230, 255] } else { [255, 35, 165] }, 192u8.saturating_add(meta.beat >> 2))
            } else {
                bg_scaled
            };
        }
    }

    let base_idx = usize::from(shades) * 2;
    let (sp_idx, y_shift) = if meta.beat > 140 {
        (base_idx + 1, 0usize)
    } else if meta.bass > 90 || meta.beat > 50 {
        (base_idx, 1usize)
    } else {
        (base_idx, 0usize)
    };
    let sprite = &SPRITES[sp_idx];
    let sway: i16 = match (tick >> 4) & 3 {
        1 => 1,
        3 => -1,
        _ => 0,
    };
    let flash = meta.beat > 165;

    for r in y_shift..DISPLAY_ROWS {
        let sr = r - y_shift;
        for c in 0..DISPLAY_COLS {
            let sc = if c < 8 { c } else { 15 - c };
            let byte = sprite[sr * 4 + (sc >> 1)];
            let idx = if sc & 1 == 0 { byte & 0x0F } else { byte >> 4 };
            if idx == 0 {
                continue;
            }
            let dc = c as i16 + sway;
            if !(0..DISPLAY_COLS as i16).contains(&dc) {
                continue;
            }
            let mut rgb = HOTLINE_PAL[idx as usize];
            if flash && (idx == 5 || idx == 15) {
                rgb = [255, 255, 255];
            } else if flash && idx == 10 {
                rgb = [255, 220, 60];
            }
            px[r * DISPLAY_COLS + dc as usize] = rgb;
        }
    }
}

/// Render onto the 84 key LEDs (`keys_out`) and 5 Esc logo LEDs (`logo_out`).
#[inline(never)]
pub fn draw_keys(
    style: u8,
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
                // Average Spacebar (LED 81) across columns 3..=8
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
                    eval_pixel(style, r, c, KEY_ROWS, bar, peaks[c], meta, rainbow, fx.phase, fixed, fx);
            }
        }

        // 5 Esc logo LEDs (0 = top .. 4 = bottom) as a vertical bass VU strip
        let logo_lvl = (meta.bass as u16 * 40 / 255) as usize;
        let full = logo_lvl >> 3;
        let rem = (logo_lvl & 7) as u16;
        for i in 0..5 {
            let h = 4 - i;
            if h < full || (h == full && rem > 0) {
                let base = if style == STYLE_THEME {
                    if rainbow { effects::wheel(fx.phase.wrapping_add((h as u8) * 32)) } else { fixed }
                } else if style == STYLE_FIRE {
                    fire_color(((h as u8) + 1) * 50)
                } else if style == STYLE_RAIN {
                    [0, 240, 85]
                } else if style == STYLE_SCOPE {
                    [0, 215, 255]
                } else {
                    SPEC_PALETTE[usize::from(style != STYLE_VU)][if h <= 2 { 0 } else if h == 3 { 1 } else { 2 }]
                };
                logo_out[i] = if h < full { base } else { base.map(|ch| ((ch as u16 * rem) >> 3) as u8) };
            }
        }
    });
}
