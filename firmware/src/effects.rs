//! fw 1.13's backlight effects, our own implementation of what docs/lighting-fw113.md describes: the 20 key modes and
//! the 4 modes of the five lights next to Esc (the vendor's "logo"), stepped once per millisecond as fw 1.13 does.
//!
//! The effects need fw 1.13's tables (hue wheel, breathing curve, the key grid and the paths the modes draw along).
//! None of them is in our image: `load_tables` reads them from fw 1.13 in bank B, after the same `ABIN` header check
//! as `display::vendor_image`, and checks that every LED number in them is a key LED. Without them every effect stays
//! dark.
//!
//! The colours are at full brightness: the caller scales them to the zone's level. fw 1.13 scales by its brightness
//! inside each effect, and its intensity effects (the reactive and ripple modes) reach only `0x50`/256 of the colour;
//! here an intensity of `0x50` is the full colour, so all modes peak at the same brightness.
//!
//! Names of fw 1.13's state, for reading this against the analysis: `ms` = `0x2001AD11`, `e1`/`e2` = the effect
//! tick counters `AD01`/`AD13`, `random` = `AD29`, `phase` = `AD26`, `hue_base` = `AD28`, `stage` = `AD2D`, `count`
//! = `AD2E`, `level`/`hue` = the per-LED intensity and hue `0x2001B081`/`B19A`, `masks` = the four wavefront masks
//! `0x2001B2B3`, `B2C4`, `B2D5`, `B2E6`.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::display::{VENDOR_BANK, VENDOR_HEADER};
use crate::{flash, led};

/// The key LEDs 5–88.
pub const KEYS: usize = led::BACKLIGHT_LEDS - led::FIRST_KEY;
/// The lights next to Esc, LEDs 0–4.
pub const LOGO_LEDS: usize = led::FIRST_KEY;
/// Key modes 1 to `MODES` (0 = dark), logo modes 1 to `LOGO_MODES`.
pub const MODES: u8 = 20;
pub const LOGO_MODES: u8 = 4;
/// Speed values 0 (fastest) to `SPEEDS` − 1.
pub const SPEEDS: u8 = 5;
/// fw 1.13's colours for Fn+Enter (`0x13048FBC`): red, orange, yellow, green, cyan, blue, purple, white.
pub const COLOURS: [[u8; 3]; 8] = [
    [0xFF, 0x00, 0x00],
    [0xFF, 0x80, 0x00],
    [0xFF, 0xFF, 0x00],
    [0x00, 0xFF, 0x00],
    [0x00, 0xFF, 0xFF],
    [0x00, 0x00, 0xFF],
    [0x80, 0x00, 0xFF],
    [0x64, 0x64, 0x64],
];

/// What a zone shows: the mode, the speed value, the hue wheel or one colour.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub mode: u8,
    pub speed: u8,
    pub rainbow: bool,
    pub colour: [u8; 3],
}

const COLS: usize = 17;
const ROWS: usize = 6;
const CELLS: usize = COLS * ROWS;
const RING_SLOTS: usize = 12;
const RINGS: usize = 9;
const SPOKES: usize = 17;
const FOUNTAIN_SLOTS: usize = 28;
const FOUNTAIN_LEVELS: usize = 5;
/// No LED in this table slot.
const NONE: u8 = 0xFF;
/// Intensity of a held ("pinned") key: the full colour, does not fade.
const PINNED: u8 = 0x50;
/// Intensity just after a key or a wave lit it: fades from here.
const LIT: u8 = 0x4F;
/// Mode 17's mark for the LEDs of the two snakes.
const SNAKE: u8 = 0xFF;
/// The key LEDs in the corners (Esc, LCtrl, PgUp, Right): mode 9's ripple ends when all four are dark.
const CORNERS: [u8; 4] = [5, 78, 20, 88];
/// Mode 9's ripple starts at J; its rings stop at I.
const RIPPLE_START: u8 = 59;
const CENTRE: u8 = 46;

/// fw 1.13's image is linked at this address; bank B holds it from its header on.
const VENDOR_BASE: u32 = 0x1300_2000;

struct Tables {
    /// `0x13048420`: 256 hues, fully saturated.
    wheel: [[u8; 3]; 256],
    /// `0x13048964`: a triangle 0 → 255 → 0 over 128 steps.
    breath: [u8; 128],
    /// `0x13048720`: the LED of each grid cell, column by column (`col · ROWS + row`).
    grid: [u8; CELLS],
    /// `0x13048884`: the keys along a serpentine from the top right; `0x130489E4` the same lines from the bottom.
    snake: [u8; CELLS],
    snake_up: [u8; CELLS],
    /// `0x13048CB8`: a permutation of the serpentine's slots.
    order: [u8; CELLS],
    /// `0x13048B80`: rings around U-I-J-K, the innermost first.
    rings: [[u8; RING_SLOTS]; RINGS],
    /// `0x13048BEC`: spokes from I to the edges.
    spokes: [[u8; RING_SLOTS]; SPOKES],
    /// `0x13048D20`: rings around R and around ], the innermost first.
    fountains: [[u8; FOUNTAIN_SLOTS]; FOUNTAIN_LEVELS],
}

struct TableCell(UnsafeCell<Tables>);

// SAFETY: written only by `load_tables` while `LOADED` is false, read only after `LOADED` was set (Release/Acquire).
unsafe impl Sync for TableCell {}

// Zeroed (in .bss); `LOADED` keeps them unused until they are read.
static TABLES: TableCell = TableCell(UnsafeCell::new(Tables {
    wheel: [[0; 3]; 256],
    breath: [0; 128],
    grid: [0; CELLS],
    snake: [0; CELLS],
    snake_up: [0; CELLS],
    order: [0; CELLS],
    rings: [[0; RING_SLOTS]; RINGS],
    spokes: [[0; RING_SLOTS]; SPOKES],
    fountains: [[0; FOUNTAIN_SLOTS]; FOUNTAIN_LEVELS],
}));
static LOADED: AtomicBool = AtomicBool::new(false);

fn tables() -> Option<&'static Tables> {
    // SAFETY: see `TableCell`.
    LOADED.load(Ordering::Acquire).then(|| unsafe { &*TABLES.0.get() })
}

#[derive(Clone, Copy)]
pub enum Error {
    /// Bank B does not hold fw 1.13 (its header differs), so its tables are not where we expect them.
    NoVendorFirmware,
    Flash(flash::Error),
    /// A table holds something other than key LEDs (or the grid or serpentine misses a key).
    BadTable(&'static str),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NoVendorFirmware => write!(f, "bank B does not hold fw 1.13"),
            Error::Flash(e) => write!(f, "flash: {e}"),
            Error::BadTable(name) => write!(f, "unexpected {name} table"),
        }
    }
}

fn read(addr: u32, buf: &mut [u8]) -> Result<(), Error> {
    flash::read_raw(VENDOR_BANK + (addr - VENDOR_BASE), buf).map_err(Error::Flash)
}

fn is_key(led: u8) -> bool {
    (led::FIRST_KEY..led::BACKLIGHT_LEDS).contains(&(led as usize))
}

/// Every entry a key LED or `NONE`.
fn keys_or_none(t: &[u8], name: &'static str) -> Result<(), Error> {
    if t.iter().all(|&l| l == NONE || is_key(l)) { Ok(()) } else { Err(Error::BadTable(name)) }
}

/// Every key LED exactly once, the rest `NONE`.
fn all_keys_once(t: &[u8], name: &'static str) -> Result<(), Error> {
    keys_or_none(t, name)?;
    let mut seen = [false; KEYS];
    for &l in t.iter().filter(|&&l| l != NONE) {
        let s = &mut seen[l as usize - led::FIRST_KEY];
        if *s {
            return Err(Error::BadTable(name));
        }
        *s = true;
    }
    if seen.iter().all(|&s| s) { Ok(()) } else { Err(Error::BadTable(name)) }
}

/// Read fw 1.13's effect tables from bank B (once; later calls only report). Until this succeeds the effects are dark.
pub fn load_tables() -> Result<(), Error> {
    if tables_loaded() {
        return Ok(());
    }
    let mut header = [0u8; 16];
    flash::read_raw(VENDOR_BANK, &mut header).map_err(Error::Flash)?;
    if header != VENDOR_HEADER {
        return Err(Error::NoVendorFirmware);
    }
    // SAFETY: `LOADED` is false, so nothing reads the tables (see `TableCell`); start-up calls this once.
    let t = unsafe { &mut *TABLES.0.get() };
    read(0x1304_8420, t.wheel.as_flattened_mut())?;
    read(0x1304_8964, &mut t.breath)?;
    read(0x1304_8720, &mut t.grid)?;
    read(0x1304_8884, &mut t.snake)?;
    read(0x1304_89E4, &mut t.snake_up)?;
    read(0x1304_8CB8, &mut t.order)?;
    read(0x1304_8B80, t.rings.as_flattened_mut())?;
    read(0x1304_8BEC, t.spokes.as_flattened_mut())?;
    read(0x1304_8D20, t.fountains.as_flattened_mut())?;
    all_keys_once(&t.grid, "grid")?;
    all_keys_once(&t.snake, "serpentine")?;
    all_keys_once(&t.snake_up, "serpentine")?;
    keys_or_none(t.rings.as_flattened(), "ring")?;
    keys_or_none(t.spokes.as_flattened(), "spoke")?;
    keys_or_none(t.fountains.as_flattened(), "fountain")?;
    if t.order.iter().any(|&s| s as usize >= CELLS) {
        return Err(Error::BadTable("order"));
    }
    LOADED.store(true, Ordering::Release);
    Ok(())
}

pub fn tables_loaded() -> bool {
    LOADED.load(Ordering::Acquire)
}

/// fw 1.13's hue wheel at `i`, or dark before the tables are read (the display's modes use it too).
pub fn wheel(i: u8) -> [u8; 3] {
    tables().map_or([0; 3], |t| t.wheel[i as usize])
}

/// fw 1.13's breathing curve at `i` (0–127), or 0 before the tables are read.
pub fn breath(i: u8) -> u8 {
    tables().map_or(0, |t| t.breath[i as usize & 0x7F])
}

/// Index into the key arrays of a (checked) key LED.
fn k(led: u8) -> usize {
    led as usize - led::FIRST_KEY
}

/// `rgb` at intensity `v` (`PINNED` = full).
fn dim(rgb: [u8; 3], v: u8) -> [u8; 3] {
    let v = v.min(PINNED) as u32;
    rgb.map(|c| (c as u32 * v / PINNED as u32) as u8)
}

/// `rgb` at a breathing-curve value (255 = full).
fn wave(rgb: [u8; 3], b: u8) -> [u8; 3] {
    rgb.map(|c| (c as u32 * b as u32 / 255) as u8)
}

/// The next index along a wave: + `step` wrapping at 127 to 0 for the breathing curve, + `rainbow_step` around the
/// wheel.
fn next(i: u8, rainbow: bool, step: u8, rainbow_step: u8) -> u8 {
    if rainbow {
        i.wrapping_add(rainbow_step)
    } else {
        let n = i.wrapping_add(step);
        if n > 126 { 0 } else { n }
    }
}

/// The phase of a moving wave one step back: 0 wraps to 127 (breathing curve) or 255 (wheel).
fn back(p: u8, rainbow: bool) -> u8 {
    match (p, rainbow) {
        (0, false) => 127,
        _ => p.wrapping_sub(1),
    }
}

/// A wave's colour at index `i`: the hue, or the colour at that point of the breathing curve.
fn wave_colour(t: &Tables, look: &Look, i: u8) -> [u8; 3] {
    if look.rainbow { t.wheel[i as usize] } else { wave(look.colour, t.breath[i as usize & 0x7F]) }
}

/// Wavefront masks: one byte per grid column, bit r = row r (bits 6 and 7 lie below the grid).
type Mask = [u8; COLS];

/// Move every cell of `m` one column to the left (`left`) or right, keep the cells it had, also moved one row up
/// (`up`) or down: one step of a diamond quadrant growing outward (`0x1301D3AE`).
fn spread(m: &mut Mask, left: bool, up: bool) {
    let old = *m;
    for (i, c) in m.iter_mut().enumerate() {
        let (from, edge) = if left { (old.get(i + 1), i == 0) } else { (i.checked_sub(1).map(|j| &old[j]), i == COLS - 1) };
        let kept = if edge {
            0
        } else if up {
            old[i] >> 1
        } else {
            old[i] << 1
        };
        *c = kept | from.copied().unwrap_or(0);
    }
}

/// Move every cell one column to the left or right (modes 15 and 18).
fn shift(m: &mut Mask, left: bool) {
    if left {
        m.copy_within(1.., 0);
        m[COLS - 1] = 0;
    } else {
        m.copy_within(..COLS - 1, 1);
        m[0] = 0;
    }
}

/// The grid cell of a key LED.
fn cell(t: &Tables, led: u8) -> Option<(usize, usize)> {
    t.grid.iter().position(|&l| l == led).map(|i| (i / ROWS, i % ROWS))
}

/// The key LEDs' effect state.
pub struct Keys {
    frame: [[u8; 3]; KEYS],
    level: [u8; KEYS],
    hue: [u8; KEYS],
    masks: [Mask; 4],
    ms: u8,
    e1: u8,
    e2: u8,
    random: u8,
    phase: u8,
    hue_base: u8,
    stage: u8,
    count: u8,
}

impl Default for Keys {
    fn default() -> Self {
        Self::new()
    }
}

impl Keys {
    pub const fn new() -> Self {
        Self {
            frame: [[0; 3]; KEYS],
            level: [0; KEYS],
            hue: [0; KEYS],
            masks: [[0; COLS]; 4],
            ms: 0,
            e1: 0,
            e2: 0,
            random: 0,
            phase: 0,
            hue_base: 0,
            stage: 0,
            count: 0,
        }
    }

    /// The colours of LEDs 5–88 at full brightness.
    pub fn colours(&self) -> &[[u8; 3]; KEYS] {
        &self.frame
    }

    /// Start `look`'s effect from the beginning, from dark (`0x1301E124` and the modes' set-up).
    #[inline(never)]
    pub fn reset(&mut self, look: &Look) {
        *self = Self::new();
        let Some(t) = tables() else { return };
        match look.mode {
            11 => self.masks.iter_mut().for_each(|m| m[6] = 1),
            12 => {
                for &led in t.snake.iter().filter(|&&l| l != NONE) {
                    self.hue_base = self.hue_base.wrapping_add(36);
                    self.hue[k(led)] = self.hue_base;
                }
                for &led in t.snake.iter().filter(|&&l| l != NONE) {
                    self.frame[k(led)] = t.wheel[self.hue[k(led)] as usize];
                }
            }
            17 => {
                for &led in t.snake.iter().filter(|&&l| l != NONE) {
                    self.hue_base = self.hue_base.wrapping_add(24);
                    self.hue[k(led)] = self.hue_base;
                }
                self.phase = 7;
            }
            20 => {
                for &led in t.grid.iter().filter(|&&l| l != NONE) {
                    self.hue[k(led)] = self.hue_base;
                    self.hue_base = self.hue_base.wrapping_add(12);
                    self.level[k(led)] = 1;
                }
            }
            _ => {}
        }
    }

    /// A key with LED `led` went down or up (`0x3000800A`): the reactive modes start their effect there.
    #[inline(never)]
    pub fn key(&mut self, led: usize, down: bool, look: &Look) {
        let Some(t) = tables() else { return };
        let Ok(led) = u8::try_from(led) else { return };
        if !is_key(led) {
            return;
        }
        match look.mode {
            5 => {
                self.level[k(led)] = if down { PINNED } else { LIT };
                self.hue[k(led)] = self.random;
                self.random = self.random.wrapping_add(7);
            }
            6 | 18 | 20 if down => self.seed(t, led),
            14 => {
                if down {
                    self.level = [0; KEYS];
                    self.masks = [[0; COLS]; 4];
                    self.frame = [[0; 3]; KEYS];
                    self.count = 1;
                } else {
                    self.count = 0;
                }
                // Also on release: the wave that leaves the key then fades.
                self.seed(t, led);
            }
            15 if down => {
                if let Some((c, r)) = cell(t, led) {
                    self.masks[0][c] |= 1 << r;
                    self.masks[1][c] |= 1 << r;
                }
            }
            16 if down => {
                self.stage = 0;
                self.phase = 0;
                self.frame = [[0; 3]; KEYS];
                self.masks = [[0; COLS]; 4];
                if let Some((c, r)) = cell(t, led) {
                    // The key's cell, then the rings of cells at grid distance 1 and 2.
                    for col in 0..COLS {
                        for row in 0..ROWS {
                            let d = col.abs_diff(c) + row.abs_diff(r);
                            if d <= 2 {
                                self.masks[d][col] |= 1 << row;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Start a diamond at `led`'s cell in all four masks (`0x13023CC6`).
    fn seed(&mut self, t: &Tables, led: u8) {
        if let Some((c, r)) = cell(t, led) {
            self.masks.iter_mut().for_each(|m| m[c] |= 1 << r);
        }
    }

    /// Grow the diamond by one step (`0x1301D3AE`).
    fn grow(&mut self) {
        let [up_left, up_right, down_left, down_right] = &mut self.masks;
        spread(up_left, true, true);
        spread(down_left, true, false);
        spread(up_right, false, true);
        spread(down_right, false, false);
    }

    fn every(&mut self, n: u8) -> bool {
        let due = self.e1 >= n;
        if due {
            self.e1 = 0;
        }
        due
    }

    fn colour_of(&self, t: &Tables, look: &Look, i: usize) -> [u8; 3] {
        if look.rainbow { t.wheel[self.hue[i] as usize] } else { look.colour }
    }

    /// Every `n` effect ticks: fade every lit key that is not pinned, and draw all keys at their intensity
    /// (`0x1301D004`).
    fn fade(&mut self, t: &Tables, look: &Look, n: u8) {
        if self.e2 < n {
            return;
        }
        self.e2 = 0;
        for i in 0..KEYS {
            let v = self.level[i];
            if v != 0 && v < PINNED {
                self.level[i] = v - match v {
                    0x33.. => 4,
                    0x1A.. => 3,
                    0x0B.. => 2,
                    _ => 1,
                };
            }
            self.frame[i] = dim(self.colour_of(t, look, i), self.level[i]);
        }
    }

    /// Light the cells under the masks (`0x1301D152`): mode 6 at a hue that turns every 5 columns, mode 14 pinned at
    /// a hue that turns every 8 columns while the key is held (else lit, keeping the hue), the others lit at a new hue
    /// per key.
    fn mark(&mut self, t: &Tables, look: &Look) {
        for col in 0..COLS {
            let bits = self.masks.iter().fold(0, |a, m| a | m[col]);
            for row in 0..ROWS {
                let led = t.grid[col * ROWS + row];
                if led == NONE || bits >> row & 1 == 0 {
                    continue;
                }
                let i = k(led);
                match look.mode {
                    14 if self.count == 0 => self.level[i] = LIT,
                    14 | 6 => {
                        self.level[i] = if look.mode == 14 { PINNED } else { LIT };
                        if look.rainbow {
                            self.hue[i] = self.hue_base;
                        }
                    }
                    _ => {
                        self.level[i] = LIT;
                        if look.rainbow {
                            self.hue[i] = self.random;
                            self.random = self.random.wrapping_add(7);
                        }
                    }
                }
            }
            let (every, turn) = match look.mode {
                6 => (5, 4),
                14 if self.count != 0 => (8, 6),
                _ => continue,
            };
            self.stage += 1;
            if self.stage >= every {
                self.stage = 0;
                self.hue_base = self.hue_base.wrapping_add(turn);
            }
        }
    }

    /// One millisecond of `look`'s effect (one pass of fw 1.13's LED block and its renderer `0x1301E250`).
    #[inline(never)]
    pub fn tick_ms(&mut self, look: &Look) {
        let Some(t) = tables() else { return };
        self.ms += 1;
        if self.ms >= look.speed.min(SPEEDS - 1) + 2 {
            self.ms = 0;
            self.e1 = self.e1.wrapping_add(1);
            self.e2 = self.e2.wrapping_add(1);
        }
        self.random = self.random.wrapping_add(1);
        match look.mode {
            1 => {
                if self.every(2) {
                    self.phase = back(self.phase, look.rainbow);
                    let mut i = self.phase;
                    for col in t.grid.chunks_exact(ROWS) {
                        self.draw(col, wave_colour(t, look, i));
                        i = next(i, look.rainbow, 3, 6);
                    }
                }
            }
            2 => {
                if self.every(8) {
                    self.phase = self.phase.wrapping_sub(1);
                    self.draw(&t.grid, t.wheel[self.phase as usize]);
                }
            }
            3 => {
                if self.every(8) {
                    if self.phase < 126 {
                        self.phase += 1;
                    } else {
                        self.phase = 0;
                        if look.rainbow {
                            self.hue_base = if self.hue_base == 240 { 0 } else { self.hue_base + 15 };
                        }
                    }
                    let c = if look.rainbow { t.wheel[self.hue_base as usize] } else { look.colour };
                    self.draw(&t.grid, wave(c, t.breath[self.phase as usize & 0x7F]));
                }
            }
            4 => {
                if self.every(16) {
                    let c = if look.rainbow { t.wheel[self.hue_base as usize] } else { look.colour };
                    self.draw(&t.rings[self.phase as usize % RINGS], c);
                    if look.rainbow {
                        self.hue_base = self.hue_base.wrapping_add(28);
                    }
                    self.phase += 1;
                    if self.phase as usize >= RINGS {
                        self.phase = 0;
                        self.hue_base = 0;
                    }
                }
            }
            5 => self.fade(t, look, 6),
            6 => {
                self.fade(t, look, 6);
                if self.every(8) {
                    self.mark(t, look);
                    self.grow();
                }
            }
            7 => self.waves(t, look, &t.spokes, 8, 15),
            8 => {
                if self.every(2) {
                    self.phase = back(self.phase, look.rainbow);
                    let mut i = self.phase;
                    for row in 0..ROWS {
                        let c = wave_colour(t, look, i);
                        for col in 0..COLS {
                            self.draw(&[t.grid[col * ROWS + row]], c);
                        }
                        i = next(i, look.rainbow, 7, 12);
                    }
                }
            }
            9 => self.show(t, look),
            10 => self.waves(t, look, &t.rings, 7, 14),
            11 => {
                self.fade(t, look, 2);
                if self.every(16) {
                    self.mark(t, look);
                    self.grow();
                    // Column 6: when the lower wings leave the grid, start all four from below; when the upper ones
                    // reach the top, start the lower ones from the top again.
                    let [m0, m1, m2, m3] = &mut self.masks;
                    if m2[6] == 0x40 && m3[6] == 0x40 {
                        m0[6] = 0x40;
                        m1[6] = 0x40;
                    } else if m0[6] == 1 && m1[6] == 1 {
                        m2[6] = 1;
                        m3[6] = 1;
                    }
                }
            }
            12 => {
                if self.every(2) {
                    for &s in &t.order {
                        let led = t.snake[s as usize];
                        if led != NONE {
                            let i = k(led);
                            self.frame[i] = t.wheel[self.hue[i] as usize];
                            self.hue[i] = self.hue[i].wrapping_add(1);
                        }
                    }
                }
            }
            13 => {
                self.fade(t, look, 6);
                if self.every(8) {
                    let mut h = self.random;
                    let mut lit = false;
                    let first = self.phase as usize % CELLS;
                    let second = if first + 1 >= CELLS { 0 } else { first + 1 };
                    for s in [first, second] {
                        let led = t.snake[t.order[s] as usize];
                        if led != NONE {
                            self.hue[k(led)] = h;
                            self.level[k(led)] = LIT;
                            h = h.wrapping_add(7);
                            lit = true;
                        }
                    }
                    self.phase = if second + 1 >= CELLS { 0 } else { second as u8 + 1 };
                    if lit {
                        self.random = h;
                    }
                }
            }
            14 => {
                if self.e2 >= 4 {
                    self.e2 = 0;
                    for i in 0..KEYS {
                        let v = self.level[i];
                        if v != 0 && v < PINNED {
                            self.level[i] = v - match v {
                                0x33.. => 4,
                                0x1A.. => 5,
                                0x0B.. => 6,
                                _ => 1,
                            };
                        }
                        self.frame[i] = dim(self.colour_of(t, look, i), self.level[i]);
                    }
                }
                if self.every(6) {
                    self.mark(t, look);
                    self.grow();
                }
            }
            15 | 18 => {
                self.fade(t, look, 4);
                if self.every(6) {
                    self.mark(t, look);
                    let [m0, m1, m2, m3] = &mut self.masks;
                    shift(m0, true);
                    shift(m1, false);
                    if look.mode == 18 {
                        m2.iter_mut().for_each(|b| *b <<= 1);
                        m3.iter_mut().for_each(|b| *b >>= 1);
                    }
                }
            }
            16 => self.pulse(t, look),
            17 => self.snakes(t, look),
            19 => {
                if self.every(2) {
                    self.phase = if !look.rainbow && self.phase > 126 { 0 } else { self.phase.wrapping_add(1) };
                    let mut i = self.phase;
                    for level in &t.fountains {
                        self.draw(level, wave_colour(t, look, i));
                        i = next(i, look.rainbow, 6, 26);
                    }
                }
            }
            20 => {
                if self.e2 >= 6 {
                    self.e2 = 0;
                    for i in 0..KEYS {
                        let v = self.level[i];
                        self.level[i] = match v {
                            0 | PINNED.. => v,
                            LIT => PINNED,
                            0x33.. => v + 5,
                            0x1A.. => v + 6,
                            0x0B.. => v + 7,
                            3.. => v + 8,
                            _ => v + 9,
                        };
                        self.frame[i] = dim(self.colour_of(t, look, i), self.level[i]);
                    }
                }
                if self.every(8) {
                    // The ring goes dark with a new hue and fades in again.
                    for col in 0..COLS {
                        let bits = self.masks.iter().fold(0, |a, m| a | m[col]);
                        for row in 0..ROWS {
                            let led = t.grid[col * ROWS + row];
                            if led != NONE && bits >> row & 1 != 0 {
                                self.level[k(led)] = 1;
                                if look.rainbow {
                                    self.hue[k(led)] = self.hue_base;
                                }
                            }
                        }
                        self.stage += 1;
                        if self.stage > 4 {
                            self.stage = 0;
                            self.hue_base = self.hue_base.wrapping_add(4);
                        }
                    }
                    self.grow();
                }
            }
            _ => {}
        }
    }

    /// Set the LEDs in `leds` (table slots, `NONE` skipped) to `rgb`.
    fn draw(&mut self, leds: &[u8], rgb: [u8; 3]) {
        for &led in leds.iter().filter(|&&l| l != NONE) {
            self.frame[k(led)] = rgb;
        }
    }

    /// Modes 7 and 10: a wave along each group of `groups` (spokes or rings), each group `step` (breathing curve) or
    /// `rainbow_step` (wheel) further on.
    fn waves<const N: usize>(&mut self, t: &Tables, look: &Look, groups: &[[u8; RING_SLOTS]; N], step: u8, rainbow_step: u8) {
        if !self.every(2) {
            return;
        }
        self.phase = back(self.phase, look.rainbow);
        let mut i = self.phase;
        for g in groups {
            self.draw(g, wave_colour(t, look, i));
            i = next(i, look.rainbow, step, rainbow_step);
        }
    }

    /// Mode 9, a show in five stages (`stage`): 0) a snake runs along the serpentine, each run one row shorter, and
    /// the rows it no longer reaches stay lit; 1) it runs back, releasing them; 2) rings light from the edge in to I;
    /// 3) the middle breathes three times; 4) a ripple from J; then again.
    fn show(&mut self, t: &Tables, look: &Look) {
        match self.stage {
            0 => {
                self.fade(t, look, 6);
                if !self.every(6) || self.count >= 6 {
                    return;
                }
                let q = self.count as usize;
                let led = t.snake[self.phase as usize % CELLS];
                if led != NONE {
                    self.level[k(led)] = LIT;
                    if look.rainbow {
                        self.hue[k(led)] = self.random;
                        self.random = self.random.wrapping_add(16);
                    }
                }
                if self.phase as usize + 17 * q <= 100 {
                    self.phase += 1;
                    return;
                }
                let q = q + 1;
                self.phase = 0;
                self.count = q as u8;
                for &led in t.snake[CELLS - COLS * q..].iter().filter(|&&l| l != NONE) {
                    self.level[k(led)] = PINNED;
                }
                if q == ROWS {
                    self.count = 0;
                    self.phase = CELLS as u8;
                    self.stage = 1;
                }
            }
            1 => {
                self.fade(t, look, 4);
                if !self.every(10) {
                    return;
                }
                if self.phase != 0 {
                    let led = t.snake[self.phase as usize - 1];
                    if led != NONE {
                        self.level[k(led)] = LIT;
                    }
                    self.phase -= 1;
                } else if t.snake[..COLS].iter().all(|&l| l == NONE || self.level[k(l)] == 0) {
                    self.phase = RINGS as u8;
                    self.count = 0;
                    self.stage = 2;
                }
            }
            2 => {
                self.fade(t, look, 4);
                if !self.every(18) {
                    return;
                }
                if self.phase != 0 {
                    for &led in t.rings[self.phase as usize - 1].iter().filter(|&&l| l != NONE) {
                        self.level[k(led)] = LIT;
                    }
                    self.phase -= 1;
                } else if self.level[k(CENTRE)] == 0 {
                    self.count = 0;
                    self.hue_base = self.random;
                    self.stage = 3;
                }
            }
            3 => {
                if !self.every(8) {
                    return;
                }
                if self.phase < 126 {
                    self.phase += 1;
                } else {
                    self.phase = 0;
                    self.count += 1;
                    if look.rainbow {
                        self.hue_base = if self.hue_base == 0xDC { 0 } else { self.hue_base.wrapping_add(35) };
                    }
                }
                let c = if look.rainbow { t.wheel[self.hue_base as usize] } else { look.colour };
                let c = wave(c, t.breath[self.phase as usize & 0x7F]);
                for (n, ring) in t.rings.iter().enumerate() {
                    self.draw(ring, if n < 2 { c } else { [0; 3] });
                }
                if self.count > 2 {
                    self.count = 0;
                    self.phase = 0;
                    self.hue_base = 0;
                    self.seed(t, RIPPLE_START);
                    self.level = [0; KEYS];
                    self.hue = [0; KEYS];
                    self.stage = 4;
                }
            }
            _ => {
                self.fade(t, look, 6);
                if !self.every(12) {
                    return;
                }
                self.mark(t, look);
                self.grow();
                self.phase = self.phase.saturating_add(1);
                if self.phase > 16 && CORNERS.iter().all(|&l| self.level[k(l)] == 0) {
                    self.count = 0;
                    self.phase = 0;
                    self.hue_base = 0;
                    self.stage = 0;
                    self.hue = [0; KEYS];
                    self.masks = [[0; COLS]; 4];
                }
            }
        }
    }

    /// Mode 16: after a key press, every 26 effect ticks the next of the three masks (the key, distance 1, distance
    /// 2) lights, then they go dark again from the outside in (`stage` 1).
    fn pulse(&mut self, t: &Tables, look: &Look) {
        if !self.every(26) {
            return;
        }
        let order = if self.stage == 0 { [0, 1, 2] } else { [2, 1, 0] };
        let Some(&m) = order.get(self.phase as usize) else {
            self.phase = 0;
            return;
        };
        let mask = self.masks[m];
        let c = if look.rainbow { t.wheel[self.hue_base as usize] } else { look.colour };
        for col in 0..COLS {
            for row in 0..ROWS {
                let led = t.grid[col * ROWS + row];
                if led != NONE && mask[col] >> row & 1 != 0 {
                    self.frame[k(led)] = if self.stage == 0 { c } else { [0; 3] };
                }
            }
        }
        self.hue_base = self.hue_base.wrapping_add(self.random).wrapping_add(24);
        self.phase += 1;
        if self.phase < 3 {
            return;
        }
        self.phase = 0;
        if self.stage == 0 {
            self.stage = 1;
        } else {
            self.stage = 0;
            self.masks = [[0; COLS]; 4];
            self.frame = [[0; 3]; KEYS];
        }
    }

    /// Mode 17: two 8-key snakes, one along the serpentine from the top right, one from the bottom left; each key
    /// they cover turns its hue one step.
    fn snakes(&mut self, t: &Tables, look: &Look) {
        if !self.every(8) {
            return;
        }
        self.level = [0; KEYS];
        let p = self.phase as usize % CELLS;
        let (wrapped, head) = if p < 7 { (CELLS + p - 7..CELLS, 0..p + 1) } else { (0..0, p - 7..p + 1) };
        for s in wrapped.chain(head) {
            for led in [t.snake[s], t.snake_up[s]] {
                if led != NONE {
                    self.level[k(led)] = SNAKE;
                    self.hue[k(led)] = self.hue[k(led)].wrapping_add(1);
                }
            }
        }
        for i in 0..KEYS {
            self.frame[i] = if self.level[i] == SNAKE { self.colour_of(t, look, i) } else { [0; 3] };
            self.level[i] = 0;
        }
        self.phase = if p + 1 >= CELLS { 0 } else { p as u8 + 1 };
    }
}

/// The five lights next to Esc (`0x13023DFE`), stepped every `max(speed, 1)` ms. Unlike fw 1.13, which jumps from one
/// step to the next (every 15 logo ticks in modes 2 and 3: 60 ms at the slowest speed), the colours move towards the
/// next step on every millisecond in between (0.28).
pub struct Logo {
    frame: [[u8; 3]; LOGO_LEDS],
    ms: u8,
    ticks: u8,
    phase: u8,
    hue: u8,
}

impl Default for Logo {
    fn default() -> Self {
        Self::new()
    }
}

impl Logo {
    pub const fn new() -> Self {
        Self { frame: [[0; 3]; LOGO_LEDS], ms: 0, ticks: 0, phase: 0, hue: 0 }
    }

    /// The colours of LEDs 0–4 at full brightness.
    pub fn colours(&self) -> &[[u8; 3]; LOGO_LEDS] {
        &self.frame
    }

    pub fn reset(&mut self, _look: &Look) {
        *self = Self::new();
    }

    fn every(&mut self, n: u8) -> bool {
        let due = self.ticks >= n;
        if due {
            self.ticks = 0;
        }
        due
    }

    /// Advance breathing (mode 3) by one step: the phase, and with the wheel a new hue after each breath.
    fn breath_step(phase: u8, hue: u8, rainbow: bool) -> (u8, u8) {
        match phase {
            0..126 => (phase + 1, hue),
            _ if rainbow => (0, hue.wrapping_add(15)),
            _ => (0, hue),
        }
    }

    #[inline(never)]
    pub fn tick_ms(&mut self, look: &Look) {
        let Some(t) = tables() else { return };
        self.ms += 1;
        if self.ms >= look.speed {
            self.ms = 0;
            self.ticks = self.ticks.wrapping_add(1);
        }
        let every = match look.mode {
            1 => 5,
            2 | 3 => 15,
            _ => 30,
        };
        if self.every(every) {
            match look.mode {
                1 => self.phase = back(self.phase, look.rainbow),
                2 => self.phase = self.phase.wrapping_sub(1),
                3 => (self.phase, self.hue) = Self::breath_step(self.phase, self.hue, look.rainbow),
                _ => {}
            }
        }
        // How far towards the next step, in 256ths.
        let f = self.ticks as u32 * 256 / every as u32;
        match look.mode {
            // A wave across the five lights.
            1 => {
                let (mut i, mut j) = (self.phase, back(self.phase, look.rainbow));
                for c in &mut self.frame {
                    *c = blend(wave_colour(t, look, i), wave_colour(t, look, j), f);
                    i = next(i, look.rainbow, 4, 8);
                    j = next(j, look.rainbow, 4, 8);
                }
            }
            // All five through the hues.
            2 => {
                let c = blend(t.wheel[self.phase as usize], t.wheel[self.phase.wrapping_sub(1) as usize], f);
                self.frame = [c; LOGO_LEDS];
            }
            // Breathing; with the wheel a new hue per breath.
            3 => {
                let at = |(phase, hue): (u8, u8)| {
                    let c = if look.rainbow { t.wheel[hue as usize] } else { look.colour };
                    wave(c, t.breath[phase as usize & 0x7F])
                };
                let next = Self::breath_step(self.phase, self.hue, look.rainbow);
                self.frame = [blend(at((self.phase, self.hue)), at(next), f); LOGO_LEDS];
            }
            // Static: the colour, or hues 0, 15, … 60.
            4 => {
                for (n, c) in self.frame.iter_mut().enumerate() {
                    *c = if look.rainbow { t.wheel[15 * n] } else { look.colour };
                }
            }
            _ => self.frame = [[0; 3]; LOGO_LEDS],
        }
    }
}

/// `a` moved `f`/256 of the way to `b`.
fn blend(a: [u8; 3], b: [u8; 3], f: u32) -> [u8; 3] {
    let f = f.min(256);
    core::array::from_fn(|i| ((a[i] as u32 * (256 - f) + b[i] as u32 * f + 128) >> 8) as u8)
}
