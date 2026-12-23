//! Pure validation and parsing helpers for CTRL87 lighting idle timeouts and custom per-key RGB hex commands.
//! Kept dependency-free so `tools/build-firmware.sh` runs its unit tests on the host in milliseconds.

pub const DEFAULT_DIM_AFTER_S: u16 = 60;
pub const DEFAULT_OFF_AFTER_S: u16 = 120;
pub const DEFAULT_DIM_PERCENT: u8 = 25;
pub const IDLE_MIN_S: u16 = 10;
pub const IDLE_MAX_S: u16 = 3600;
pub const DIM_PCT_MIN: u8 = 5;
pub const DIM_PCT_MAX: u8 = 90;

/// Number of lit perceptual brightness steps (`0` = dark, `1..=BRIGHTNESS_LEVELS` = lit).
pub const BRIGHTNESS_LEVELS: u8 = 10;
/// Perceptual brightness caps (`1..=0x50`) for levels `1..=10` (gamma ~2.2 curve from WS2812 floor `1` to `80`).
pub const BRIGHTNESS_STEPS: [u8; BRIGHTNESS_LEVELS as usize] = [1, 2, 4, 7, 12, 19, 29, 42, 59, 80];

/// Legacy 0..=5 key/logo level -> nearest 10-step perceptual level (`format <= 5`).
const LEGACY_ZONE_MAP: [u8; 6] = [0, 4, 6, 7, 9, 10];
/// Legacy 0..=4 display level -> nearest 10-step perceptual level (`format <= 5`).
const LEGACY_DISPLAY_MAP: [u8; 5] = [0, 6, 8, 9, 10];

/// Hardware channel cap (`0..=0x50`) for perceptual level `0..=BRIGHTNESS_LEVELS`.
pub const fn brightness_for_level(level: u8) -> u8 {
    if level == 0 {
        0
    } else if level > BRIGHTNESS_LEVELS {
        BRIGHTNESS_STEPS[BRIGHTNESS_LEVELS as usize - 1]
    } else {
        BRIGHTNESS_STEPS[level as usize - 1]
    }
}

/// Nearest perceptual level (`0..=BRIGHTNESS_LEVELS`) for a continuous brightness cap (`0..=0x50`).
pub fn level_for_brightness(brightness: u8) -> u8 {
    if brightness == 0 {
        return 0;
    }
    let mut best = 1u8;
    let mut best_diff = u8::MAX;
    for (i, &c) in BRIGHTNESS_STEPS.iter().enumerate() {
        let d = brightness.abs_diff(c);
        if d < best_diff {
            best_diff = d;
            best = i as u8 + 1;
        }
    }
    best
}

/// Map a legacy 0..=5 key/logo level (`format <= 5`) to the nearest 10-step perceptual level.
pub const fn legacy_zone_level(old_level: u8) -> u8 {
    LEGACY_ZONE_MAP[if old_level > 5 { 5 } else { old_level as usize }]
}

/// Map a legacy 0..=4 display level (`format <= 5`) to the nearest 10-step perceptual level.
pub const fn legacy_display_level(old_level: u8) -> u8 {
    LEGACY_DISPLAY_MAP[if old_level > 4 { 4 } else { old_level as usize }]
}

/// Approximate 10-step display level (`0..=10`) back into legacy 0..=4 range for the 3-bit flags field.
pub const fn to_legacy_display_level(level: u8) -> u8 {
    match level {
        0 => 0,
        1..=6 => 1,
        7..=8 => 2,
        9 => 3,
        _ => 4,
    }
}

/// Scale an 8-bit colour channel `c` by `cap` (in 256ths of an output step), rounded.
#[inline(never)]
pub fn scale_channel(c: u8, cap: u32) -> u8 {
    (((c as u32 * cap + 127) / 255 + 128) >> 8) as u8
}

/// Effective channel cap (in 256ths of an output step) for hardware brightness `bri` under idle `level` (`0..=256`).
/// During dimming (`!turning_off`), a lit surface (`bri > 0`) never drops below hardware step `1` (`256`), so
/// dimming an already-minimum display/backlight does not extinguish it; sleep (`turning_off`) still fades to `0`.
pub const fn idle_cap(bri: u8, level: u32, turning_off: bool) -> u32 {
    if bri == 0 || level == 0 {
        return 0;
    }
    let cap = bri as u32 * level;
    if !turning_off && cap < 256 { 256 } else { cap }
}

/// Channel brightness (`1..=0x10`) for automatic status popups and the crash alert pixel, following display level.
pub const fn popup_brightness(display_level: u8) -> u8 {
    let b = brightness_for_level(display_level);
    if b < 1 {
        1
    } else if b > 0x10 {
        0x10
    } else {
        b
    }
}

/// Channel brightness (`1..=0x50`) for Caps Lock and limit-blink indicators on the logo LEDs.
pub const fn indicator_brightness(logo_on: bool, logo_bri: u8, keys_on: bool, keys_bri: u8) -> u8 {
    if logo_on && logo_bri > 0 {
        logo_bri
    } else if keys_on && keys_bri > 0 {
        keys_bri
    } else if logo_bri < 1 {
        1
    } else if logo_bri > 0x10 {
        0x10
    } else {
        logo_bri
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdleConfig {
    pub dim_after_s: u16,
    pub off_after_s: u16,
    pub dim_percent: u8,
}

pub const IDLE_DEFAULT: IdleConfig = IdleConfig {
    dim_after_s: DEFAULT_DIM_AFTER_S,
    off_after_s: DEFAULT_OFF_AFTER_S,
    dim_percent: DEFAULT_DIM_PERCENT,
};

pub fn valid_idle_s(s: u16) -> bool {
    s == 0 || (IDLE_MIN_S..=IDLE_MAX_S).contains(&s)
}

pub fn valid_dim_percent(pct: u8) -> bool {
    (DIM_PCT_MIN..=DIM_PCT_MAX).contains(&pct)
}

/// Parse `"off"` (`0`) or an integer in `IDLE_MIN_S..=IDLE_MAX_S`.
pub fn parse_idle_s(v: &str) -> Option<u16> {
    if v == "off" {
        Some(0)
    } else {
        v.parse::<u16>().ok().filter(|s| (IDLE_MIN_S..=IDLE_MAX_S).contains(s))
    }
}

/// Update `dim_after_s`, keeping `off_after_s >= dim_after_s` when both are enabled.
pub fn set_dim_after(cfg: &mut IdleConfig, dim: u16) {
    cfg.dim_after_s = dim;
    if cfg.off_after_s > 0 && dim > cfg.off_after_s {
        cfg.off_after_s = dim;
    }
}

/// Update `off_after_s`, keeping `dim_after_s <= off_after_s` when both are enabled.
pub fn set_off_after(cfg: &mut IdleConfig, off: u16) {
    cfg.off_after_s = off;
    if off > 0 && cfg.dim_after_s > off {
        cfg.dim_after_s = off;
    }
}

pub fn parse_hex_byte(s: &[u8]) -> Option<u8> {
    if s.len() < 2 {
        return None;
    }
    let nib = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    Some((nib(s[0])? << 4) | nib(s[1])?)
}

pub fn parse_rgb_hex(s: &[u8]) -> Option<[u8; 3]> {
    (s.len() == 6).then(|| Some([parse_hex_byte(&s[0..2])?, parse_hex_byte(&s[2..4])?, parse_hex_byte(&s[4..6])?]))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_timeout_bounds_and_parsing() {
        assert_eq!(parse_idle_s("off"), Some(0));
        assert_eq!(parse_idle_s("10"), Some(10));
        assert_eq!(parse_idle_s("3600"), Some(3600));
        assert_eq!(parse_idle_s("9"), None);
        assert_eq!(parse_idle_s("3601"), None);
        assert_eq!(parse_idle_s("0"), None);
        assert_eq!(parse_idle_s("abc"), None);
        assert!(valid_idle_s(0));
        assert!(!valid_idle_s(9));
        assert!(valid_dim_percent(5));
        assert!(valid_dim_percent(90));
        assert!(!valid_dim_percent(4));
        assert!(!valid_dim_percent(91));
    }

    #[test]
    fn dim_and_off_invariants() {
        let mut cfg = IDLE_DEFAULT;
        set_dim_after(&mut cfg, 200);
        assert_eq!((cfg.dim_after_s, cfg.off_after_s), (200, 200));
        set_off_after(&mut cfg, 90);
        assert_eq!((cfg.dim_after_s, cfg.off_after_s), (90, 90));
        set_off_after(&mut cfg, 0);
        assert_eq!((cfg.dim_after_s, cfg.off_after_s), (90, 0));
        set_dim_after(&mut cfg, 300);
        assert_eq!((cfg.dim_after_s, cfg.off_after_s), (300, 0));
    }

    #[test]
    fn rgb_hex_parsing() {
        assert_eq!(parse_rgb_hex(b"ff8000"), Some([0xFF, 0x80, 0x00]));
        assert_eq!(parse_rgb_hex(b"00AaFf"), Some([0x00, 0xAA, 0xFF]));
        assert_eq!(parse_rgb_hex(b"12345"), None);
        assert_eq!(parse_rgb_hex(b"1234567"), None);
        assert_eq!(parse_rgb_hex(b"zzzzzz"), None);
    }

    #[test]
    fn perceptual_brightness_steps_and_roundtrip() {
        assert_eq!(BRIGHTNESS_STEPS[0], 1);
        assert_eq!(BRIGHTNESS_STEPS[BRIGHTNESS_LEVELS as usize - 1], 0x50);
        for w in BRIGHTNESS_STEPS.windows(2) {
            assert!(w[0] < w[1]);
        }
        assert_eq!(brightness_for_level(0), 0);
        assert_eq!(level_for_brightness(0), 0);
        for lvl in 1..=BRIGHTNESS_LEVELS {
            assert_eq!(level_for_brightness(brightness_for_level(lvl)), lvl);
        }
        assert_eq!(brightness_for_level(99), 0x50);
    }

    #[test]
    fn legacy_level_migrations() {
        assert_eq!((0..=5).map(legacy_zone_level).collect::<Vec<_>>(), vec![0, 4, 6, 7, 9, 10]);
        assert_eq!((0..=4).map(legacy_display_level).collect::<Vec<_>>(), vec![0, 6, 8, 9, 10]);
    }

    #[test]
    fn scaling_and_dimmed_indicators() {
        // Hardware floor `bri = 1` must actually light full-intensity channels to `1`, not truncate to `0`.
        assert_eq!(scale_channel(255, 1 * 256), 1);
        assert_eq!(scale_channel(255, 80 * 256), 80);
        assert_eq!(scale_channel(0, 80 * 256), 0);
        // Popups stay visible at level 0/1 (`1`), track levels 2..5, and cap at `0x10` for levels 6..10.
        assert_eq!(popup_brightness(0), 1);
        assert_eq!(popup_brightness(1), 1);
        assert_eq!(popup_brightness(2), 2);
        assert_eq!(popup_brightness(5), 12);
        assert_eq!(popup_brightness(6), 0x10);
        assert_eq!(popup_brightness(10), 0x10);
        // Caps Lock / limit blink follows logo, then keys, then subtle capped fallback when both are off.
        assert_eq!(indicator_brightness(true, 1, true, 42), 1);
        assert_eq!(indicator_brightness(false, 29, true, 2), 2);
        assert_eq!(indicator_brightness(false, 29, false, 42), 0x10);
        assert_eq!(indicator_brightness(false, 4, false, 42), 4);
        assert_eq!(indicator_brightness(false, 0, false, 0), 1);
    }

    #[test]
    fn idle_dimming_never_extinguishes_minimum_brightness() {
        // Level 1 (`bri = 1`) dimmed to 25% (`level = 64`) stays at hardware step 1 (`cap = 256`), not 0.
        let dim_level = 64;
        assert_eq!(idle_cap(1, dim_level, false), 256);
        assert_eq!(scale_channel(255, idle_cap(1, dim_level, false)), 1);
        // Level 2 (`bri = 2`) dimmed to 25% (`2 * 64 = 128`) also clamps to step 1 instead of dark.
        assert_eq!(idle_cap(2, dim_level, false), 256);
        // Higher levels dim proportionally (`80 * 64 = 5120`).
        assert_eq!(idle_cap(80, dim_level, false), 5120);
        // Sleep fade (`turning_off = true`) still fades all the way to 0.
        assert_eq!(idle_cap(1, dim_level, true), 64);
        assert_eq!(scale_channel(255, idle_cap(1, dim_level, true)), 0);
        assert_eq!(idle_cap(80, 0, true), 0);
        assert_eq!(idle_cap(0, 256, false), 0);
    }
}
