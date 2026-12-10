//! VialRGB protocol handler (`vial-gui` core commands: `GET_INFO`, `GET_MODE`, `GET_SUPPORTED`,
//! `SET_MODE`, and `LIGHTING_SAVE`).

/// Hardware brightness cap (matches `led::MAX_LEVEL = 0x50`).
pub const MAX_BRIGHTNESS: u8 = 0x50;

/// Snapshot of key backlight state exchanged between `vialrgb` and `app::backlight`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub on: bool,
    pub mode: u8,
    pub speed: u8,
    pub brightness: u8,
    pub rainbow: bool,
    pub hsv: [u8; 2],
}

/// Backend seam implemented by `app::backlight` (and a mock in host unit tests).
pub trait VialRgbBackend {
    fn get_state(&self) -> State;
    fn set_state(&mut self, state: State);
    fn save(&mut self);
}

const CMD_VIA_LIGHTING_SET_VALUE: u8 = 0x07;
const CMD_VIA_LIGHTING_GET_VALUE: u8 = 0x08;
const CMD_VIA_LIGHTING_SAVE: u8 = 0x09;

const VIALRGB_GET_INFO: u8 = 0x40;
const VIALRGB_GET_MODE: u8 = 0x41;
const VIALRGB_GET_SUPPORTED: u8 = 0x42;
const VIALRGB_SET_MODE: u8 = 0x41;
const VIALRGB_PROTOCOL_VERSION: u16 = 1;

/// 1-to-1 mapping from CTRL87 key backlight mode (`0..=21`) to `VialRGB` effect ID.
/// `0` = OFF, `1..=20` = stock effects, `21` = `CUST` (mapped to `3` Alphas Mods, keeping `1` Direct Control free).
const MODE_TO_VIAL: [u16; 22] = [
    0,  // 0  OFF  -> Disable
    14, // 1  WAVE -> Cycle Left Right
    13, // 2  CYCL -> Cycle All
    6,  // 3  BRTH -> Breathing
    2,  // 4  STAT -> Solid Color
    31, // 5  REAC -> Solid Reactive Simple
    39, // 6  RIPL -> Splash
    19, // 7  SPIN -> Cycle Pinwheel
    15, // 8  FALL -> Cycle Up Down
    22, // 9  SHOW -> Rainbow Beacon
    17, // 10 FNTN -> Cycle Out In
    16, // 11 WING -> Rainbow Moving Chevron
    28, // 12 HUES -> Hue Wave
    24, // 13 RAIN -> Raindrops
    41, // 14 TRIG -> Solid Splash
    33, // 15 SWEP -> Solid Reactive Wide
    32, // 16 PULS -> Solid Reactive
    20, // 17 SNAK -> Cycle Spiral
    35, // 18 CROS -> Solid Reactive Cross
    18, // 19 TWIN -> Cycle Out In Dual
    40, // 20 DFLY -> Multisplash
    3,  // 21 CUST -> Alphas Mods
];

/// Non-zero supported `VialRGB` effect IDs in strictly ascending order for `VIALRGB_GET_SUPPORTED`.
const SUPPORTED_SORTED: [u16; 21] = [
    2, 3, 6, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 28, 31, 32, 33, 35, 39, 40, 41,
];

/// Internal speed `0` (fastest) .. `4` (slowest) -> Vial speed `255` .. `0`.
const SPEED_TO_VIAL: [u8; 5] = [255, 192, 128, 64, 0];

fn mode_to_vial(on: bool, mode: u8) -> u16 {
    if !on {
        return 0;
    }
    MODE_TO_VIAL.get(mode as usize).copied().unwrap_or(0)
}

fn vial_to_mode(vial_id: u16) -> Option<u8> {
    MODE_TO_VIAL.iter().position(|&id| id == vial_id).map(|i| i as u8)
}

fn speed_to_vial(speed: u8) -> u8 {
    SPEED_TO_VIAL[speed.min(4) as usize]
}

fn vial_to_speed(vial_speed: u8) -> u8 {
    4 - ((vial_speed as u16 * 4 + 127) / 255) as u8
}

/// Approximate `(H, S)` in `vial-gui`'s 0..=255 HSV space for the 8 stock `Fn+Enter` colours
/// (`effects::COLOURS`: red, orange, yellow, green, cyan, blue, purple, white).
const PRESET_HSV: [[u8; 2]; 8] = [
    [0, 255],   // red
    [21, 255],  // orange (~30 deg)
    [43, 255],  // yellow (~60 deg)
    [85, 255],  // green (120 deg)
    [128, 255], // cyan (180 deg)
    [170, 255], // blue (240 deg)
    [213, 255], // purple (300 deg)
    [0, 0],     // white
];

/// Return `(H, S)` for stock preset colour index `0..=7`.
pub fn preset_hsv(colour_idx: u8) -> [u8; 2] {
    PRESET_HSV[(colour_idx as usize) % PRESET_HSV.len()]
}

/// Convert `vial-gui` `(H, S)` (each `0..=255`) at full value (`V = 255`) to `[R, G, B]`.
/// Uses pure integer 6-sector math (`h * 6` in `0..=1530`, `255` per sector) so `h = 0, 85, 170`
/// hit exact red, green, and blue.
pub fn hsv_to_rgb(h: u8, s: u8) -> [u8; 3] {
    if s == 0 {
        return [255, 255, 255];
    }
    let h6 = (h as u32) * 6;
    let sector = h6 / 255; // 0..=6
    let rem = h6 % 255;    // 0..=254
    let s = s as u32;
    let p = 255 - s;
    let q = 255 - (s * rem + 127) / 255;
    let t = 255 - (s * (255 - rem) + 127) / 255;
    let (r, g, b) = match sector {
        0 | 6 => (255, t, p),
        1 => (q, 255, p),
        2 => (p, 255, t),
        3 => (p, q, 255),
        4 => (t, p, 255),
        _ => (255, p, q),
    };
    [r as u8, g as u8, b as u8]
}

/// Process a 32-byte VIA lighting HID packet (`0x07`, `0x08`, `0x09`) in place.
/// Returns `true` if the packet was handled as a VialRGB / lighting command.
pub fn handle_packet(data: &mut [u8; 32], backend: &mut impl VialRgbBackend) -> bool {
    match (data[0], data[1]) {
        (CMD_VIA_LIGHTING_GET_VALUE, VIALRGB_GET_INFO) => {
            let ver = VIALRGB_PROTOCOL_VERSION.to_le_bytes();
            data[2] = ver[0];
            data[3] = ver[1];
            data[4] = MAX_BRIGHTNESS;
            true
        }
        (CMD_VIA_LIGHTING_GET_VALUE, VIALRGB_GET_MODE) => {
            let s = backend.get_state();
            let mode = mode_to_vial(s.on, s.mode).to_le_bytes();
            data[2] = mode[0];
            data[3] = mode[1];
            data[4] = speed_to_vial(s.speed);
            data[5] = s.hsv[0];
            data[6] = s.hsv[1];
            data[7] = s.brightness.min(MAX_BRIGHTNESS);
            true
        }
        (CMD_VIA_LIGHTING_GET_VALUE, VIALRGB_GET_SUPPORTED) => {
            let max_effect = u16::from_le_bytes([data[2], data[3]]);
            let mut out = 2usize;
            for &id in &SUPPORTED_SORTED {
                if id > max_effect && out + 2 <= data.len() {
                    let b = id.to_le_bytes();
                    data[out] = b[0];
                    data[out + 1] = b[1];
                    out += 2;
                }
            }
            while out + 2 <= data.len() {
                data[out] = 0xFF;
                data[out + 1] = 0xFF;
                out += 2;
            }
            true
        }
        (CMD_VIA_LIGHTING_SET_VALUE, VIALRGB_SET_MODE) => {
            let vial_mode = u16::from_le_bytes([data[2], data[3]]);
            let Some(ctrl_mode) = vial_to_mode(vial_mode) else {
                return true;
            };
            let mut s = backend.get_state();
            if ctrl_mode == 0 {
                s.on = false;
            } else {
                s.on = true;
                s.mode = ctrl_mode;
            }
            s.speed = vial_to_speed(data[4]);
            let new_hsv = [data[5], data[6]];
            if new_hsv != s.hsv {
                s.hsv = new_hsv;
                s.rainbow = false;
            }
            s.brightness = data[7].min(MAX_BRIGHTNESS);
            backend.set_state(s);
            true
        }
        (CMD_VIA_LIGHTING_SAVE, _) => {
            backend.save();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        state: State,
        saves: usize,
    }

    impl FakeBackend {
        fn new(state: State) -> Self {
            Self { state, saves: 0 }
        }
    }

    impl VialRgbBackend for FakeBackend {
        fn get_state(&self) -> State {
            self.state
        }
        fn set_state(&mut self, state: State) {
            self.state = state;
        }
        fn save(&mut self) {
            self.saves += 1;
        }
    }

    fn default_state() -> State {
        State {
            on: true,
            mode: 1,
            speed: 2,
            brightness: 0x38,
            rainbow: true,
            hsv: [0, 255],
        }
    }

    #[test]
    fn get_info_reports_v1_and_max_brightness_80() {
        let mut backend = FakeBackend::new(default_state());
        let mut pkt = [0u8; 32];
        pkt[0] = 0x08; // CMD_VIA_LIGHTING_GET_VALUE
        pkt[1] = 0x40; // VIALRGB_GET_INFO

        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(&pkt[0..5], &[0x08, 0x40, 0x01, 0x00, 0x50]);
    }

    #[test]
    fn get_supported_paginates_all_21_nonzero_effects_and_terminates_with_ffff() {
        let mut backend = FakeBackend::new(default_state());
        let mut collected = Vec::new();
        let mut max_effect: u16 = 0;

        while max_effect < 0xFFFF {
            let mut pkt = [0u8; 32];
            pkt[0] = 0x08;
            pkt[1] = 0x42; // VIALRGB_GET_SUPPORTED
            let me = max_effect.to_le_bytes();
            pkt[2] = me[0];
            pkt[3] = me[1];

            assert!(handle_packet(&mut pkt, &mut backend));
            for chunk in pkt[2..32].chunks_exact(2) {
                let id = u16::from_le_bytes([chunk[0], chunk[1]]);
                if id != 0xFFFF {
                    collected.push(id);
                }
                max_effect = max_effect.max(id);
            }
        }

        assert_eq!(
            collected,
            vec![
                2, 3, 6, 13, 14, 15, 16, 17, 18, 19, 20, 22, 24, 28, 31, 32, 33, 35, 39, 40, 41
            ]
        );
        let mut from_map: Vec<u16> = MODE_TO_VIAL.iter().copied().filter(|&id| id != 0).collect();
        from_map.sort_unstable();
        from_map.dedup();
        assert_eq!(collected, from_map);
    }

    #[test]
    fn get_mode_returns_mapped_effect_speed_and_hsv_and_reports_zero_when_off() {
        let mut backend = FakeBackend::new(State {
            on: true,
            mode: 3, // BRTH -> VialRGB 6
            speed: 0, // fastest -> 255
            brightness: 64,
            rainbow: false,
            hsv: [170, 200],
        });
        let mut pkt = [0u8; 32];
        pkt[0] = 0x08;
        pkt[1] = 0x41; // VIALRGB_GET_MODE
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(&pkt[0..8], &[0x08, 0x41, 6, 0, 255, 170, 200, 64]);

        // When keys are off, report Disable (0) regardless of stored mode.
        backend.state.on = false;
        let mut pkt = [0u8; 32];
        pkt[0] = 0x08;
        pkt[1] = 0x41;
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(&pkt[2..4], &[0, 0]);
    }

    #[test]
    fn set_mode_updates_mode_speed_brightness_and_preserves_rainbow_until_color_changes() {
        let mut backend = FakeBackend::new(State {
            on: false,
            mode: 1,
            speed: 2,
            brightness: 40,
            rainbow: true,
            hsv: [10, 255],
        });

        // 1. Change mode to Solid Color (2 -> CTRL87 4), speed 64 (-> 3), brightness 99 (clamped to 80), same HS.
        let mut pkt = [0u8; 32];
        pkt[0..8].copy_from_slice(&[0x07, 0x41, 2, 0, 64, 10, 255, 99]);
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(
            backend.state,
            State {
                on: true,
                mode: 4,
                speed: 3,
                brightness: 80,
                rainbow: true, // unchanged HS preserves rainbow
                hsv: [10, 255],
            }
        );

        // 2. Pick a new colour (HS = [120, 180]) -> clears rainbow.
        let mut pkt = [0u8; 32];
        pkt[0..8].copy_from_slice(&[0x07, 0x41, 2, 0, 192, 120, 180, 50]);
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(
            backend.state,
            State {
                on: true,
                mode: 4,
                speed: 1,
                brightness: 50,
                rainbow: false,
                hsv: [120, 180],
            }
        );

        // 3. Disable (mode 0) turns on = false.
        let mut pkt = [0u8; 32];
        pkt[0..8].copy_from_slice(&[0x07, 0x41, 0, 0, 192, 120, 180, 50]);
        assert!(handle_packet(&mut pkt, &mut backend));
        assert!(!backend.state.on);

        // 4. Unknown VialRGB mode (e.g. 1 = Direct Control) leaves state untouched.
        let before = backend.state;
        let mut pkt = [0u8; 32];
        pkt[0..8].copy_from_slice(&[0x07, 0x41, 1, 0, 255, 0, 0, 80]);
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(backend.state, before);
    }

    #[test]
    fn all_22_modes_round_trip_through_set_and_get_mode() {
        let mut backend = FakeBackend::new(default_state());
        for ctrl_mode in 0u8..=21 {
            backend.state.on = ctrl_mode != 0;
            backend.state.mode = ctrl_mode;

            let mut get = [0u8; 32];
            get[0] = 0x08;
            get[1] = 0x41;
            assert!(handle_packet(&mut get, &mut backend));

            let mut set = [0u8; 32];
            set[0] = 0x07;
            set[1] = 0x41;
            set[2..8].copy_from_slice(&get[2..8]);
            assert!(handle_packet(&mut set, &mut backend));

            if ctrl_mode == 0 {
                assert!(!backend.state.on);
            } else {
                assert!(backend.state.on);
                assert_eq!(backend.state.mode, ctrl_mode);
            }
        }
    }

    #[test]
    fn lighting_save_invokes_backend_save_and_unknown_command_returns_false() {
        let mut backend = FakeBackend::new(default_state());
        let mut pkt = [0u8; 32];
        pkt[0] = 0x09; // CMD_VIA_LIGHTING_SAVE
        assert!(handle_packet(&mut pkt, &mut backend));
        assert_eq!(backend.saves, 1);

        let mut unknown = [0xAAu8; 32];
        unknown[0] = 0x08;
        unknown[1] = 0x80; // QMK_RGBLIGHT_BRIGHTNESS (not VialRGB)
        let snapshot = unknown;
        assert!(!handle_packet(&mut unknown, &mut backend));
        assert_eq!(unknown, snapshot);
        assert_eq!(backend.saves, 1);
    }

    #[test]
    fn hsv_to_rgb_matches_standard_primaries_and_white() {
        assert_eq!(hsv_to_rgb(0, 255), [255, 0, 0]);       // red (0 deg)
        assert_eq!(hsv_to_rgb(85, 255), [0, 255, 0]);      // green (120 deg)
        assert_eq!(hsv_to_rgb(170, 255), [0, 0, 255]);     // blue (240 deg)
        assert_eq!(hsv_to_rgb(0, 0), [255, 255, 255]);     // white (s = 0)
        assert_eq!(hsv_to_rgb(128, 0), [255, 255, 255]);   // white regardless of hue
        // Pastel red (h=0, s=128) -> r=255, g=b≈127
        let [r, g, b] = hsv_to_rgb(0, 128);
        assert_eq!(r, 255);
        assert_eq!(g, b);
        assert!((126..=128).contains(&g), "expected ~127, got {g}");
        // Preset white (index 7) has saturation 0.
        assert_eq!(preset_hsv(7)[1], 0);
    }
}
