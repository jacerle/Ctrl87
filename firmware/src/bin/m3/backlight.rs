//! The backlight (0.25): the five lights next to Esc and the 84 key LEDs (LEDs 0–88 of the chain, `ctrl87_fw::led`),
//! each in a colour of its own, at one of `LEVELS` brightness steps or off. Off by default.
//!
//! - **Brightness:** Fn+Up and Fn+Down (the vendor's `v0E`/`v0F`, `keymap::VENDOR_BACKLIGHT_*`) step through off and
//!   levels 1–5; a colour channel `c` (0–255) lights at `c · cap / 255`, where `cap` is the level's brightest value in
//!   `CAPS` (level 5 = `led::MAX_LEVEL`, as bright as the vendor's effects go).
//! - **Colours:** on the console, `backlight I[-J]|all|group|keys R G B` (LED indices as `led`), or `backlight paint R
//!   G B`: every key pressed afterwards takes the colour and is not sent to the host, until Esc (not painted) or
//!   `PAINT_MS` without a key. Keys by `led::key_led`.
//! - **Stored:** the level and the colours go to the settings sector (`flash::settings_sector`, bank A `0x6F000`)
//!   `SAVE_AFTER_MS` after the last change, on a pass with the radio clear for `SAVE_GUARD_US`, and are read back at
//!   start-up. The sector is an append log of `SLOTS` records of `SLOT` bytes (magic, version, level, colours, CRC-32);
//!   the last valid one counts, and the sector is erased when it is full. A power loss during that erase loses the
//!   settings (the backlight starts off and white); during a program, only the change being written.
//! - **The chain:** the backlight shares it with the display's pictures (`screen.rs`) and the crash alert's pixel
//!   (`alert.rs`). Each draws only its own LEDs; whoever finishes last turns the chain off (`release`), so the
//!   backlight stays lit under a picture and the chain stays powered while any of them shows something.

use core::cell::RefCell;
use core::fmt::Write;

use critical_section::Mutex;
use ctrl87_fw::console::{self, Line};
use ctrl87_fw::led::{self, BACKLIGHT_LEDS as N};
use ctrl87_fw::matrix::Event;
use ctrl87_fw::{flash, outln, rt};

use crate::{alert, battery, screen};

pub const LEVELS: u8 = 5;
/// The brightest channel value at levels 1 to `LEVELS`.
const CAPS: [u8; LEVELS as usize] = [0x08, 0x10, 0x20, 0x38, led::MAX_LEVEL];
const WHITE: [u8; 3] = [0xFF; 3];

/// A change is saved this long after the last one, so a run of Fn+Up presses or painted keys costs one write.
const SAVE_AFTER_MS: u64 = 5000;
/// A save waits for a pass on which the radio's next deadline is at least this far away (µs). A program takes a few
/// ms; an erase (one save in `SLOTS`) may take longer and then costs a connection event, which the link retries.
const SAVE_GUARD_US: i32 = 20_000;
/// After a failed save, the next try.
const RETRY_MS: u64 = 60_000;
/// Painting ends after this long without a key.
const PAINT_MS: u64 = 60_000;

const MAGIC: [u8; 4] = *b"C87L";
const FORMAT: u8 = 1;
/// Magic, format, level, two zero bytes; the colours, R G B per LED; the CRC-32 (zlib's) of everything before it.
const HEADER: usize = 8;
const RECORD: usize = HEADER + 3 * N + 4;
const SLOT: u32 = 0x200;
const SLOTS: u32 = flash::SECTOR / SLOT;
const _: () = assert!(RECORD as u32 <= SLOT);

struct State {
    level: u8,
    colours: [[u8; 3]; N],
    /// The frame holds the current level and colours.
    drawn: bool,
    /// The backlight's LEDs are lit in the frame.
    shown: bool,
    /// `mtime` from which unsaved changes may be saved.
    save_due: Option<u64>,
    /// The settings sector's next free slot (`SLOTS`: full, erase first); `None` without a settings sector.
    next_slot: Option<u32>,
    /// The colour keys take and the `mtime` at which painting ends.
    paint: Option<([u8; 3], u64)>,
    saves: u32,
    erases: u32,
    last_save_us: u32,
    save_error: Option<flash::Error>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    level: 0,
    colours: [WHITE; N],
    drawn: true,
    shown: false,
    save_due: None,
    next_slot: None,
    paint: None,
    saves: 0,
    erases: 0,
    last_save_us: 0,
    save_error: None,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

fn ticks(ms: u64) -> u64 {
    ms * rt::mtime_hz() as u64 / 1000
}

/// A change to the level or the colours: draw it on the next pass, save it `SAVE_AFTER_MS` later.
fn changed(s: &mut State) {
    s.drawn = false;
    s.save_due = Some(rt::mtime() + ticks(SAVE_AFTER_MS));
}

fn scale(rgb: [u8; 3], cap: u8) -> [u8; 3] {
    rgb.map(|c| ((c as u32 * cap as u32 + 127) / 255) as u8)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn encode(level: u8, colours: &[[u8; 3]; N]) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[..4].copy_from_slice(&MAGIC);
    r[4] = FORMAT;
    r[5] = level;
    for (i, c) in colours.iter().enumerate() {
        r[HEADER + 3 * i..HEADER + 3 * i + 3].copy_from_slice(c);
    }
    let crc = crc32(&r[..RECORD - 4]);
    r[RECORD - 4..].copy_from_slice(&crc.to_le_bytes());
    r
}

fn decode(r: &[u8; RECORD]) -> Option<(u8, [[u8; 3]; N])> {
    let crc = u32::from_le_bytes(r[RECORD - 4..].try_into().ok()?);
    if r[..4] != MAGIC || r[4] != FORMAT || r[5] > LEVELS || crc32(&r[..RECORD - 4]) != crc {
        return None;
    }
    let mut colours = [[0u8; 3]; N];
    for (i, c) in colours.iter_mut().enumerate() {
        c.copy_from_slice(&r[HEADER + 3 * i..HEADER + 3 * i + 3]);
    }
    Some((r[5], colours))
}

/// At start-up: the last valid record of the settings sector, and where the next one goes. Logs what it found.
pub fn load() {
    let mut l = Line::new();
    let Some(sector) = flash::settings_sector() else {
        console::log(b"backlight: no settings sector (unknown boot bank): off, white, changes not saved\r\n");
        return;
    };
    let mut buf = [0u8; RECORD];
    let mut used = 0;
    let mut found = None;
    for slot in 0..SLOTS {
        if flash::read_raw(sector + slot * SLOT, &mut buf).is_err() || buf[..4] == [0xFF; 4] {
            break;
        }
        used = slot + 1;
        if let Some(r) = decode(&buf) {
            found = Some((slot, r));
        }
    }
    with_state(|s| {
        s.next_slot = Some(used);
        if let Some((_, (level, colours))) = found {
            s.level = level;
            s.colours = colours;
            s.drawn = level == 0;
        }
    });
    let _ = match found {
        Some((slot, (level, _))) => write!(
            l,
            "backlight: level {level} of {LEVELS} from record {} of {SLOTS} in the settings sector {sector:#x}",
            slot + 1
        ),
        None if used == 0 => write!(l, "backlight: settings sector {sector:#x} empty: off, white"),
        None => write!(l, "backlight: no valid record in {used} used slot(s) of {sector:#x}: off, white"),
    };
    console::log_line(&l);
}

/// The backlight's LEDs are lit in the frame.
pub fn shown() -> bool {
    with_state(|s| s.shown)
}

/// A picture or the alert pixel was taken away (its LEDs already dark in the frame): send the frame if anything is
/// still lit, else turn the chain off.
pub fn release() {
    if shown() || screen::active() || alert::shown() { led::show() } else { led::off() }
}

/// Fn+Up (`up`) or Fn+Down went down.
pub fn step(up: bool) {
    let level = with_state(|s| {
        let level = if up { (s.level + 1).min(LEVELS) } else { s.level.saturating_sub(1) };
        if level != s.level {
            s.level = level;
            changed(s);
        }
        level
    });
    let mut l = Line::new();
    let _ = write!(l, "backlight: level {level} of {LEVELS} ({})", if up { "Fn+Up" } else { "Fn+Down" });
    console::log_line(&l);
}

/// While painting, a key press takes the paint colour and is not passed on (true); Esc ends painting. Releases always
/// pass (a release of a key whose press was taken changes nothing in `Keyboard`).
pub fn paint_key(e: &Event) -> bool {
    enum Paint {
        Off,
        Ended,
        Painted(usize),
        NoLed,
    }
    if !e.down {
        return false;
    }
    let (row, col) = (e.row as usize, e.col as usize);
    let paint = with_state(|s| {
        let Some((rgb, _)) = s.paint else { return Paint::Off };
        if (row, col) == (0, 0) {
            s.paint = None;
            return Paint::Ended;
        }
        s.paint = Some((rgb, rt::mtime() + ticks(PAINT_MS)));
        let Some(i) = led::key_led(row, col) else { return Paint::NoLed };
        s.colours[i] = rgb;
        changed(s);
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

/// From the polling loop, on every pass: end painting after `PAINT_MS`, draw a change, save when due.
pub fn poll() {
    let now = rt::mtime();
    if with_state(|s| s.paint.take_if(|(_, until)| now >= *until).is_some()) {
        console::log(b"backlight: painting ended (no key for 60 s)\r\n");
    }
    if let Some((level, colours)) = with_state(|s| (!s.drawn).then_some((s.level, s.colours))) {
        draw(level, &colours);
    }
    let due = with_state(|s| s.save_due.is_some_and(|t| now >= t));
    if due && battery::radio_clear_for(SAVE_GUARD_US) {
        save();
    }
}

fn draw(level: u8, colours: &[[u8; 3]; N]) {
    let was_shown = shown();
    if level > 0 {
        let cap = CAPS[level as usize - 1];
        for (i, &c) in colours.iter().enumerate() {
            let _ = led::set(i, i, scale(c, cap));
        }
        led::show();
    } else if was_shown {
        let _ = led::set(0, N - 1, [0; 3]);
    }
    with_state(|s| {
        s.drawn = true;
        s.shown = level > 0;
    });
    if level == 0 && was_shown {
        release();
    }
}

/// Write the current level and colours as the next record (erasing the sector first when it is full).
fn save() {
    let Some((record, slot)) = with_state(|s| {
        s.save_due = None;
        s.next_slot.map(|slot| (encode(s.level, &s.colours), slot))
    }) else {
        return;
    };
    let Some(sector) = flash::settings_sector() else { return };
    let start = rt::mtime();
    let erase = slot >= SLOTS;
    let slot = if erase { 0 } else { slot };
    let result = if erase { flash::erase_sector(sector) } else { Ok(()) }
        .and_then(|()| flash::program(sector + slot * SLOT, &record));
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

/// For the emulator (`BACKLIGHT_SELFTEST`): level 3, LED 5 (Esc) orange, saved at once by the next `poll`. True once
/// that save is done (the emulator stops at the answer).
pub fn selftest() -> bool {
    with_state(|s| {
        if s.save_due.is_none() {
            if s.saves > 0 {
                return true;
            }
            s.level = 3;
            s.colours[5] = [0xFF, 0x80, 0x00];
            changed(s);
            s.save_due = Some(rt::mtime());
        }
        false
    })
}

const USAGE: &str = "usage: backlight [level N | I[-J]|all|group|keys R G B | paint R G B | paint off]";

fn number(s: &str) -> Option<u32> {
    match s.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

fn colour(w: &[&str]) -> Option<[u8; 3]> {
    match w {
        &[r, g, b] => {
            let c = [number(r)?, number(g)?, number(b)?];
            c.iter().all(|&v| v <= 255).then(|| c.map(|v| v as u8))
        }
        _ => None,
    }
}

/// `backlight`: set the level, colours or painting; then the state.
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
    match &words[..n] {
        [] => {}
        ["level", v] => match number(v) {
            Some(v) if v <= LEVELS as u32 => with_state(|s| {
                if s.level != v as u8 {
                    s.level = v as u8;
                    changed(s);
                }
            }),
            _ => return outln!("backlight level: 0 (off) to {LEVELS}"),
        },
        ["paint", "off"] => with_state(|s| s.paint = None),
        ["paint", rgb @ ..] => match colour(rgb) {
            _ if with_state(|s| s.level) == 0 => {
                return outln!("backlight is off: turn it on first (Fn+Up or backlight level N)");
            }
            Some(rgb) => with_state(|s| s.paint = Some((rgb, rt::mtime() + ticks(PAINT_MS)))),
            None => return outln!("{USAGE}"),
        },
        [spec, rgb @ ..] => {
            let range = match *spec {
                "all" => Some((0, N - 1)),
                "group" => Some((0, led::FIRST_KEY - 1)),
                "keys" => Some((led::FIRST_KEY, N - 1)),
                _ => {
                    let (a, b) = spec.split_once('-').unwrap_or((spec, spec));
                    number(a).zip(number(b)).map(|(a, b)| (a as usize, b as usize))
                }
            };
            match (range, colour(rgb)) {
                (Some((a, b)), Some(rgb)) if a <= b && b < N => with_state(|s| {
                    s.colours[a..=b].fill(rgb);
                    changed(s);
                }),
                (Some(_), Some(_)) => return outln!("backlight: LEDs 0-{} (0-4 next to Esc, 5-88 keys)", N - 1),
                _ => return outln!("{USAGE}"),
            }
        }
    }
    let (level, save_due, next_slot, paint, saves, erases, last_us, error) = with_state(|s| {
        (s.level, s.save_due, s.next_slot, s.paint, s.saves, s.erases, s.last_save_us, s.save_error)
    });
    outln!("backlight: level {level} of {LEVELS} (0 = off; Fn+Up / Fn+Down), LEDs 0-{} lit: {}", N - 1, shown());
    let mut l = Line::new();
    let now = rt::mtime();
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
    if let Some((rgb, until)) = paint {
        outln!(
            "painting {} {} {}: keys take this colour until Esc ({} s left without a key)",
            rgb[0],
            rgb[1],
            rgb[2],
            until.saturating_sub(now) / rt::mtime_hz() as u64
        );
    }
}
