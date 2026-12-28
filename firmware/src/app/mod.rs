//! Application subsystems shared between the keyboard firmware binaries (`ctrl87-m3` and `ctrl87-rmk`), kept out
//! of `ctrl87-probe`: radio link & AFH, idle sleep (`power`), battery ADC/history/store, LED chain commands,
//! backlight effects, dot-matrix display modes, automatic screen pictures, crash alert pixel, and tilt motor control.

pub mod alert;
pub mod backlight;
pub mod battery;
pub mod dotmatrix;
pub mod link;
pub mod power;
pub mod screen;
#[cfg(feature = "feat-spectrum")]
pub mod spectrum_fx;
pub mod tilt;

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::console;
use crate::{crash, kscan, matrix, rt, wdt, xip};

pub use crate::usb::{SUSPENDED, USB_RESET};

/// The watchdog's timeout: at least this long (the loop never stands still for more than about 1 s, `battery`).
pub const WATCHDOG_MS: u32 = 4000;
/// The heartbeat, the watchdog feed and the alert run this often from the polling loop.
pub const BEAT_MS: u64 = 250;

/// The USB host has set a configuration. Updated by the active application.
pub static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);
/// The host's keyboard LED state from the boot keyboard's output report on USB (bit 1 = Caps Lock).
pub static USB_LEDS: AtomicU8 = AtomicU8::new(0);
/// The host's keyboard LED state from BLE HOGP output report (bit 1 = Caps Lock).
pub static BLE_LEDS: AtomicU8 = AtomicU8::new(0);
/// Active BLE host slot (`0..=2` for `BT1..=BT3`).
pub static BLE_SLOT: AtomicU8 = AtomicU8::new(0);
/// True briefly when a BLE slot entered pairing (bond cleared) for display feedback.
pub static BLE_PAIRING: AtomicBool = AtomicBool::new(false);

/// The host's keyboard LED state for the key output in effect: over 2.4 GHz radio, BLE HOGP, or USB.
pub fn host_leds() -> u8 {
    if link::radio_output() {
        link::host_leds().unwrap_or(0)
    } else if link::ble_on_flag() {
        BLE_LEDS.load(Ordering::Relaxed)
    } else {
        USB_LEDS.load(Ordering::Relaxed)
    }
}

/// For the emulator (`tools/emu-vendor.py --poke`, `tools/build-firmware.sh`): writing 1 here switches the key output
/// to the radio from the polling loop (nothing to do if the start-up already did) and replaces the matrix with test
/// reports; writing 3 switches the output back to USB as Fn+5 does.
#[unsafe(no_mangle)]
pub static SRF_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/emu-vendor.py --kscan`, `tools/build-firmware.sh`): 1 turns the key event log on (-> 2),
/// 3 asks for the GPIO scan (-> 4), 5 asks for the `kscan` block again (-> 6).
#[unsafe(no_mangle)]
pub static SCAN_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/build-firmware.sh`): 1 tests raw LEDs, 3 draws `M3`/`0.20`, 5 draws vendor image 17,
/// 7 draws the 3990 mV battery gauge, 9 draws display mode 2, 11 draws display mode 4 custom picture.
#[unsafe(no_mangle)]
pub static LED_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/build-firmware.sh`): 1 traps (`crash::test_trap`), 2 panics (`crash::test_panic`).
#[unsafe(no_mangle)]
pub static CRASH_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/build-firmware.sh`): 1 turns the keys' lighting on in custom mode level 3 with LED 5 orange
/// and saves at once (`backlight::selftest`); sets 2 once saved.
#[unsafe(no_mangle)]
pub static BACKLIGHT_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// For the emulator (`tools/build-firmware.sh`): 1 runs the tilt motor up for 2 ms (`tilt::selftest_start`); sets 2
/// once stopped.
#[unsafe(no_mangle)]
pub static TILT_SELFTEST: AtomicU8 = AtomicU8::new(0);

/// Help lines shared by `ctrl87-m3` and `ctrl87-rmk`.
pub const HELP: &[u8] = b"\
  radio [on|off]   key output: on = 2.4 GHz through the vendor dongle (pairing record of the vendor firmware; USB HID\r\n\
                   reports stay empty), off = USB; as Fn+4 / Fn+5, until the next reset (start-up: radio if\r\n\
                   paired); without an argument: output, state and counters\r\n\
  radio log        the last 64 connection events (time, channel, tries, anchor, PID, first try's result)\r\n\
  radio timer      the radio's timer and mtime against the USB frames over 1 s (ppm)\r\n\
  radio delay [US] the connection events' delay after anchor + interval (default 850 us, 0 to 20000; not stored)\r\n\
  radio tune [on|off] tune to the next event's channel ahead of the event (default on; not stored)\r\n\
  radio lead [off|US] an event's packet once more, US before its first try (default 0, 0 to 200; not stored)\r\n\
  radio gate [on|off] the radio's PHY clock off between transfers, as fw 1.13 (default on; not stored)\r\n\
  radio map [vendor|wide|CH...]  channel map (vendor 16/44/68, wide 8..76, or RF chs; disables AFH)\r\n\
  radio afh [on|off|probe]  automatic Adaptive Frequency Hopping (default on; probe now)\r\n\
  power [auto|off] idle sleep in wfi between the polling loop's passes: auto (default) = when the radio is the key\r\n\
                   output and no USB host is active, off = never (not stored); without an argument: counters\r\n\
  power test N     sleep for N seconds even with USB active (the console gets slower), then back to the mode\r\n\
  power cost       cycles of the loop's per-pass pieces (mtime read, critical section, battery poll, power decision)\r\n\
  power slow off|xtal|pll|volt|idle  sleeps of 2 ms or more without a USB host on the 24 MHz crystal: xtal = CPU\r\n\
                   only, pll = also the PLL off, volt = also core voltage level 6, idle = volt after 30 s without a\r\n\
                   key event, pll before (default idle; not stored)\r\n\
  battery          one battery reading now (mV, codes, vendor %), ADC calibration, charger pins 2/25, history state\r\n\
  battery history [clear] the battery history: one entry a minute since start-up (mean of 4 readings, power mode,\r\n\
                   time in wfi, USB state, key output, pins), the last 1024 kept (17 h); clear empties it\r\n\
  led I[-J]|all|group|keys|display R G B   LEDs I..J (0-4 next to Esc, 5-88 keys, 89-280 display) to a colour\r\n\
                   (each 0 to 0x50) and send the chain; led pixel ROW COL R G B (display 12 x 16); led off: dark,\r\n\
                   enables low; led delay N: IODMA clocks per sample - 1 (default 3); led: state. Off until asked,\r\n\
                   RAM only\r\n\
  led text R G B LINE [LINE] up to 2 lines of 4 characters on the display (A-Z, 0-9, . - : % / + ! ? = _ < >)\r\n\
  led image N R G B Key Label N (0 to 95) from the Bank B Asset Partition\r\n\
  backlight [on|off]  the key lighting (default off; as Fn+Backspace); without an argument the state of both zones,\r\n\
                   idle, Caps Lock and the saves\r\n\
  backlight level N|mode N|custom|speed N|colour N|rainbow   level 0-10 (Fn+Up/Down), mode 0 (dark) to 20 or\r\n\
                   custom (Fn+\\), speed 0 (fastest) to 4 (Fn+Right/Left), colour 0-7 or rainbow (Fn+Enter)\r\n\
  backlight logo on|off|level N|mode N|speed N|colour N|rainbow   the five lights next to Esc (modes 0-4, 5 = Esc's\r\n\
                   colour; Fn+RShift, Fn+;, Fn+=/-, Fn+]/[, Fn+')\r\n\
  backlight I[-J]|all R G B   the custom mode's colour of key LEDs I..J (5-88), each 0 to 255 at full brightness\r\n\
  backlight paint R G B   the custom mode on; every key pressed takes this colour (not typed) until Esc or 60 s\r\n\
                   without a key; paint off ends it. Settings are saved in flash 5 s after the last change\r\n\
  tilt [up|down [MS]]  the tilt motor: a run for MS ms or to the estimated end, never past its limit (the time to\r\n\
                   the end from the position estimate, plus 1 s); tilt stop; without an argument: state, estimate,\r\n\
                   limits, last run and PWM registers. The tilt buttons run it while held, within the same limit\r\n\
  tilt travel UP_MS DOWN_MS  full travel times for the estimate (RAM only); tilt forget: position unknown\r\n\
  ble [probe|adv [NAME]|off]  RivieraWaves BLE baseband: probe (read-only versions & slot clock), adv (ADV_IND beacon),\r\n\
                   off (stop BLE)\r\n";

/// Compact help lines for `ctrl87-rmk` (diagnostic bring-up commands live in `ctrl87-m3`).
pub const HELP_RMK: &[u8] = b"\
commands: info, keymap [reset], radio [on|off|pair|synth|reset],\r\n\
  ble [on|off|slot 1-3|pair [1-3]], power [auto|off|test S|slow|deep off|S],\r\n\
  display [on|off|slot|level|speed|colour|labels], logo [on|off|mode|level|speed|colour],\r\n\
  backlight [on|off|level|idle|custom], battery, crash [clear], reboot, loader\r\n";

/// Handle shared application console commands (`radio`, `power`, `battery`, `led`, `backlight`, `display`, `tilt`, `ble`).
pub async fn handle_command(cmd: &str, args: &str) -> bool {
    match cmd {
        "radio" => link::radio_command(args).await,
        "ble" => xip::cold(link::ble_command(args)).await,
        "power" => xip::cold(power::command(args)).await,
        "battery" => xip::cold(battery::command(args)).await,
        "led" => xip::cold(led_command(args)).await,
        "backlight" => xip::cold(backlight::command(args)).await,
        "display" => xip::cold(dotmatrix::command(args)).await,
        "tilt" => xip::cold(tilt::command(args)).await,
        _ => return false,
    }
    true
}

/// Compact console command dispatcher for `ctrl87-rmk`.
#[cfg(feature = "rmk")]
pub async fn handle_command_rmk(cmd: &str, args: &str) -> bool {
    match cmd {
        "radio" => link::radio_command_rmk(args).await,
        "ble" => xip::cold(link::ble_command_rmk(args)).await,
        "power" => xip::cold(power::command_rmk(args)).await,
        "display" => xip::cold(dotmatrix::command(args)).await,
        "logo" => xip::cold(backlight::logo_command_rmk(args)).await,
        "backlight" => xip::cold(backlight::command_rmk(args)).await,
        "battery" => xip::cold(battery::command_rmk()).await,
        _ => return false,
    }
    true
}

/// Process emulator `SCAN_SELFTEST` pokes before checking scan timing.
pub fn step_scan_selftest() {
    match SCAN_SELFTEST.load(Ordering::Relaxed) {
        1 => {
            console::LOG_KEYS.store(true, Ordering::Relaxed);
            SCAN_SELFTEST.store(2, Ordering::Relaxed);
        }
        3 => {
            matrix::request_mode(None, None);
            SCAN_SELFTEST.store(4, Ordering::Relaxed);
        }
        5 => {
            matrix::request_mode(Some(kscan::Pads::Vendor), None);
            SCAN_SELFTEST.store(6, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// Process emulator `LED_SELFTEST` pokes.
pub fn step_led_selftest() {
    match LED_SELFTEST.load(Ordering::Relaxed) {
        1 => {
            use crate::led;
            let _ = led::set(5, 5, [0x10, 0x20, 0x30]);
            let _ = led::set(280, 280, [1, 2, 3]);
            led::show();
            LED_SELFTEST.store(2, Ordering::Relaxed);
        }
        v @ (3 | 5) => {
            use crate::{display, led};
            let (image, rgb) = if v == 3 {
                (display::text(&["M3", "0.20"]), [0x10, 0, 0])
            } else {
                (display::key_label(17), [0, 0x10, 0])
            };
            if let Ok(image) = image {
                let _ = led::set_display(&image, rgb);
                led::show();
            }
            LED_SELFTEST.store(v + 1, Ordering::Relaxed);
        }
        7 => {
            use crate::led;
            let sample = battery::Sample { power: false, full: false, cell_mv: Some(3990) };
            let (image, rgb) = screen::gauge_picture(&sample, true);
            let _ = led::set_display(&image, rgb);
            led::show();
            LED_SELFTEST.store(8, Ordering::Relaxed);
        }
        v @ (9 | 11 | 13 | 15) => {
            // Display Slots (dotmatrix.rs): 9 = slot 2 (dino), 11 = slot 4 (custom), 13 = slot 1 (mono), 15 = slot 3 (reactive).
            dotmatrix::selftest(match v {
                9 => 2,
                11 => 4,
                13 => 1,
                _ => 3,
            });
            LED_SELFTEST.store(v + 1, Ordering::Relaxed);
        }
        _ => {}
    }
}

/// One pass of the idle task: battery, screen, lighting, display modes, tilt, periodic heartbeat/watchdog/alert, and
/// `power::idle` up to the earliest wake deadline.
pub fn poll_idle(next_scan: u64, extra_wake: u64, next_beat: &mut u64, tilt_test: &mut bool) {
    battery::poll();
    screen::poll();
    if BACKLIGHT_SELFTEST.load(Ordering::Relaxed) == 1 && backlight::selftest() {
        BACKLIGHT_SELFTEST.store(2, Ordering::Relaxed);
    }
    backlight::poll();
    dotmatrix::poll();
    tilt::poll();
    if TILT_SELFTEST.load(Ordering::Relaxed) == 1 {
        if !*tilt_test {
            tilt::selftest_start();
            *tilt_test = true;
        } else if !tilt::running() {
            TILT_SELFTEST.store(2, Ordering::Relaxed);
        }
    }
    let now = rt::mtime();
    if now >= *next_beat {
        *next_beat = now + BEAT_MS * rt::mtime_hz() as u64 / 1000;
        crash::heartbeat();
        wdt::feed();
        alert::poll();
        match CRASH_SELFTEST.load(Ordering::Relaxed) {
            1 => crash::test_trap(),
            2 => crash::test_panic(),
            _ => {}
        }
    }
    let wake = backlight::wake_at()
        .min(dotmatrix::wake_at())
        .min(screen::wake_at())
        .min(tilt::wake_at())
        .min(extra_wake);
    power::idle(next_scan.min(wake));
}

/// A number in decimal or with `0x` in hex.
fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

const LED_USAGE: &str = "usage: led [INDEX[-INDEX]|all|group|keys|display R G B | pixel ROW COL R G B | text R G B LINE \
                         [LINE] | image N R G B | off | delay N]";

/// What a `led` command draws: LEDs `first..=last` in one colour, or a picture on the display.
enum Draw {
    Range(usize, usize),
    Picture(crate::display::Image),
}

/// `led`: the LED chain (`crate::led`) and the display's pictures (`crate::display`). Off until asked; `led off`
/// darkens it and drops its enables again.
pub async fn led_command(args: &str) {
    use crate::{display, led};
    let mut words = [""; 6];
    let mut n = 0;
    for word in args.split_ascii_whitespace() {
        if n == words.len() {
            return outln!("{LED_USAGE}");
        }
        words[n] = word;
        n += 1;
    }
    let w = &words[..n];
    let draw = match w {
        [] => None,
        ["off"] => {
            led::off();
            None
        }
        ["delay", d] => match number(d) {
            Some(d) if d <= led::MAX_DELAY => {
                led::set_delay(d);
                None
            }
            _ => return outln!("led delay: 0 to {:#x} (IODMA clocks per sample minus 1)", led::MAX_DELAY),
        },
        ["all", ..] => Some((Draw::Range(0, led::LEDS - 1), 1)),
        ["group", ..] => Some((Draw::Range(0, led::FIRST_KEY - 1), 1)),
        ["keys", ..] => Some((Draw::Range(led::FIRST_KEY, led::FIRST_PIXEL - 1), 1)),
        ["display", ..] => Some((Draw::Range(led::FIRST_PIXEL, led::LEDS - 1), 1)),
        ["pixel", r, c, ..] => match (number(r), number(c)) {
            (Some(r), Some(c)) if (r as usize) < led::DISPLAY_ROWS && (c as usize) < led::DISPLAY_COLS => {
                let i = led::FIRST_PIXEL + r as usize * led::DISPLAY_COLS + c as usize;
                Some((Draw::Range(i, i), 3))
            }
            _ => return outln!("led pixel: row 0-11, column 0-15"),
        },
        ["text", _, _, _, lines @ ..] if !lines.is_empty() => match display::text(lines) {
            Ok(image) => Some((Draw::Picture(image), 1)),
            Err(e) => return outln!("led text: {e}"),
        },
        ["image", i, _, _, _] => match number(i).map(|i| display::key_label(i as usize)) {
            Some(Ok(image)) => Some((Draw::Picture(image), 2)),
            Some(Err(e)) => return outln!("led image: {e}"),
            None => return outln!("{LED_USAGE}"),
        },
        &[spec, ..] => {
            let (a, b) = spec.split_once('-').unwrap_or((spec, spec));
            match (number(a), number(b)) {
                (Some(a), Some(b)) => Some((Draw::Range(a as usize, b as usize), 1)),
                _ => return outln!("{LED_USAGE}"),
            }
        }
    };
    if let Some((draw, at)) = draw {
        let rgb = match w.get(at..at + 3) {
            Some(&[r, g, b]) => match (number(r), number(g), number(b)) {
                (Some(r), Some(g), Some(b)) if r <= 255 && g <= 255 && b <= 255 => [r as u8, g as u8, b as u8],
                _ => return outln!("{LED_USAGE}"),
            },
            _ => return outln!("{LED_USAGE}"),
        };
        let set = match draw {
            Draw::Range(_, _) if w.len() != at + 3 => return outln!("{LED_USAGE}"),
            Draw::Range(first, last) => led::set(first, last, rgb),
            Draw::Picture(image) => led::set_display(&image, rgb),
        };
        if let Err(e) = set {
            return outln!("led: {e}");
        }
        led::show();
    }
    let s = led::status();
    outln!(
        "led: {}; delay {} (+1 clocks of 24 MHz per sample); frames {}, done bit not seen {}",
        if s.on { "on (pins 4 and 17 high)" } else { "off" },
        s.delay,
        s.frames,
        s.timeouts
    );
}
