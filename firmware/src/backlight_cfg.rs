//! Pure validation and parsing helpers for CTRL87 lighting idle timeouts and custom per-key RGB hex commands.
//! Kept dependency-free so `tools/build-firmware.sh` runs its unit tests on the host in milliseconds.

pub const DEFAULT_DIM_AFTER_S: u16 = 60;
pub const DEFAULT_OFF_AFTER_S: u16 = 120;
pub const DEFAULT_DIM_PERCENT: u8 = 25;
pub const IDLE_MIN_S: u16 = 10;
pub const IDLE_MAX_S: u16 = 3600;
pub const DIM_PCT_MIN: u8 = 5;
pub const DIM_PCT_MAX: u8 = 90;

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
}
