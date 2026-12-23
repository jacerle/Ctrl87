//! The LED chain: per-key LEDs, the 16 × 12 display and five more lights on one WS2812-style chain on pin 3, streamed
//! by the IODMA block at `0xB0D00000` the way fw 1.13 does it (docs/hardware.md, "LED chain and IODMA"; decoded
//! statically, then run on silicon with M3 0.15 on 2026-11-16).
//!
//! - **Chain** (fw 1.13's tables, confirmed on silicon for Esc, Up, Space and three display corners): 0–4 five lights
//!   under one diffuser next to Esc, 0 at the top to 4 at the bottom, 5–88 the 84 keys row by row, 89–280 the display,
//!   `89 + 16 · row + column` with row 0 at the top.
//! - **Frame:** 24 bytes per LED, G, R, B, most significant bit first, one byte per bit: `0x0F` for 1, `0x03` for 0
//!   (`0x13023D36`). The block shifts each byte out as 8 samples of `delay + 1` IODMA clocks (24 MHz). With delay 2
//!   (125 ns per sample, a 1 high for 500 ns; our reading of the vendor's formula) only some LEDs lit on silicon, at
//!   random; with delay 3 (167 ns per sample: a bit lasts 1.33 µs, high for 667 or 333 ns) all of them did.
//! - **Power:** pin 17 (the LEDs' supply enable, hypothesis) and pin 4 (an enable the vendor sets only while it lights
//!   them) are driven high from the first `show` until `off`, which sends a dark frame and drives both low again, the
//!   state `soc::safe_pins` sets at start-up. Nothing lights the LEDs unless asked (console `led`; M3's backlight and
//!   display pictures).
//! - **Brightness:** every channel is capped at `MAX_LEVEL` (the vendor's effects use up to `0x50`): the whole chain at
//!   full white could draw several amperes.
//! - **Completion:** the block sets `+0x1010` bit 0 when its one buffer block is done (write 1 to clear; the vendor's
//!   interrupt-47 handler `0x13015546`); `show` polls it instead of taking the interrupt.

use core::cell::{RefCell, UnsafeCell};

use critical_section::Mutex;

use crate::clock;
use crate::soc::{self, read, write};

const BASE: usize = 0xB0D0_0000;
/// The chain's data pin and its pin function (IODMA output; `0x1301091C(3, 0x2E)`).
const DATA_PIN: usize = 3;
const DATA_FUNC: u32 = 0x2E;
/// Enables, high while the LEDs are in use (vendor: 17 from its LED init, 4 while it lights them).
const SUPPLY_PIN: usize = 17;
const ENABLE_PIN: usize = 4;

pub const LEDS: usize = 281;
pub const FIRST_KEY: usize = 5;
pub const FIRST_PIXEL: usize = 89;
pub const DISPLAY_COLS: usize = 16;
pub const DISPLAY_ROWS: usize = 12;
/// The lights next to Esc and the keys: the part of the chain before the display (M3's backlight).
pub const BACKLIGHT_LEDS: usize = FIRST_PIXEL;

/// No LED under this matrix position (`KEY_LEDS`).
const NONE: u8 = 0xFF;

/// The LED under each key, by matrix position (row, column; `matrix::ROWS` × `matrix::COLS`), `NONE` where the matrix
/// has no key. The chain runs along the physical rows, left to right (fw 1.13's grid `0x13048720`, docs/hardware.md);
/// read against the keymap (docs/layout.md): Del and End sit in matrix row 1 after Backspace, PgDn in row 2 after `\`,
/// Enter at (3, 13), Space at (5, 5). Confirmed on silicon for all 84 keys (2026-11-17, `backlight paint`).
#[rustfmt::skip]
pub const KEY_LEDS: [[u8; 16]; 7] = [
    [5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20],
    [21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36],
    [38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, NONE, 37],
    [52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, NONE, 64, NONE, NONE],
    [65, NONE, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, NONE, 76, 77, NONE],
    [78, 79, 80, NONE, NONE, 81, NONE, NONE, NONE, 82, 83, 84, 85, 86, 87, 88],
    [NONE; 16],
];

/// The LED under the key at matrix position (`row`, `col`), if there is one.
pub fn key_led(row: usize, col: usize) -> Option<usize> {
    KEY_LEDS.get(row)?.get(col).copied().filter(|&i| i != NONE).map(usize::from)
}

const BYTES_PER_LED: usize = 24;
const WORDS: usize = LEDS * BYTES_PER_LED / 4;
const BIT_ONE: u8 = 0x0F;
const BIT_ZERO: u8 = 0x03;
/// The highest channel value `set` accepts.
pub const MAX_LEVEL: u8 = 0x50;
/// The per-sample delay at 24 MHz: 4 clocks (register value 3), the shortest that lit every LED on silicon.
pub const DEFAULT_DELAY: u32 = 3;
/// `IODMA_DELAY_MAX`.
pub const MAX_DELAY: u32 = 0xF_FFFF;
/// A frame takes 281 × 32 µs ≈ 9 ms at the default delay; give up waiting for the done bit after this.
const DONE_TIMEOUT_US: u32 = 50_000;
/// The line stays low this long between two frames, so that every LED latches the first and takes the second from its
/// start (the 1 ms of the first-use pause, which worked on silicon). Without it, painting keys quickly (frames back to
/// back) left a stray blue pixel on the display (2026-11-17, M3 0.25): a frame that follows too soon is shifted on as
/// the continuation of the one before by the LEDs that have not latched yet (inference).
const LATCH_US: u32 = 1000;

#[repr(align(32))]
struct Frame(UnsafeCell<[u8; LEDS * BYTES_PER_LED]>);

// SAFETY: written only by the functions below, inside a critical section after `wait_idle` ensures no IODMA transfer
// is in flight.
unsafe impl Sync for Frame {}

/// The frame the block streams (symbol for `tools/build-firmware.sh`'s emulator check).
#[unsafe(no_mangle)]
static LED_FRAME: Frame = Frame(UnsafeCell::new([0; LEDS * BYTES_PER_LED]));

#[derive(Clone, Copy)]
pub struct Status {
    /// The block is set up and the enables are high.
    pub on: bool,
    pub delay: u32,
    /// Frames started, and starts that found the previous frame not done after `DONE_TIMEOUT_US`.
    pub frames: u32,
    pub timeouts: u32,
}

struct State {
    status: Status,
    /// The frame holds a valid encoding (all dark at first).
    filled: bool,
    /// A transfer was started and its done bit not yet seen.
    running: bool,
    /// `mtime` at which the current/last transfer was started.
    started_at: u64,
    /// `mtime` at which the last transfer was seen done (`LATCH_US` runs from there).
    done_at: u64,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    status: Status { on: false, delay: DEFAULT_DELAY, frames: 0, timeouts: 0 },
    filled: false,
    running: false,
    started_at: 0,
    done_at: 0,
}));

#[derive(Clone, Copy, Debug)]
pub enum Error {
    /// The LED index range is outside 0–280 or empty.
    Range,
    /// A channel above `MAX_LEVEL`.
    Level,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Range => write!(f, "LED index outside 0-{}", LEDS - 1),
            Error::Level => write!(f, "level above {MAX_LEVEL:#x}"),
        }
    }
}

fn frame() -> *mut u8 {
    LED_FRAME.0.get().cast()
}

/// Write one LED's 24 bytes. The caller holds the critical section.
fn encode(index: usize, [r, g, b]: [u8; 3]) {
    for (part, value) in [g, r, b].into_iter().enumerate() {
        for bit in 0..8 {
            let byte = if value & 0x80 >> bit != 0 { BIT_ONE } else { BIT_ZERO };
            // SAFETY: index < LEDS, so the offset is inside the frame.
            unsafe { frame().add(index * BYTES_PER_LED + part * 8 + bit).write_volatile(byte) };
        }
    }
}

/// Set LEDs `first..=last` to `rgb` in the frame (shown by the next `show`). The rest of the frame is dark until set.
pub fn set(first: usize, last: usize, rgb: [u8; 3]) -> Result<(), Error> {
    if first > last || last >= LEDS {
        return Err(Error::Range);
    }
    if rgb.iter().any(|&c| c > MAX_LEVEL) {
        return Err(Error::Level);
    }
    wait_idle();
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        fill_dark(&mut s);
        for i in first..=last {
            encode(i, rgb);
        }
    });
    Ok(())
}

/// Draw a picture on the display in the frame: pixel (row r, column c) is `rgb` where bit c of `rows[r]` is set, else
/// dark (`display::Image`; shown by the next `show`). The rest of the chain keeps its colours.
pub fn set_display(rows: &[u16; DISPLAY_ROWS], rgb: [u8; 3]) -> Result<(), Error> {
    if rgb.iter().any(|&c| c > MAX_LEVEL) {
        return Err(Error::Level);
    }
    wait_idle();
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        fill_dark(&mut s);
        for (r, bits) in rows.iter().enumerate() {
            for c in 0..DISPLAY_COLS {
                encode(FIRST_PIXEL + r * DISPLAY_COLS + c, if bits >> c & 1 != 0 { rgb } else { [0; 3] });
            }
        }
    });
    Ok(())
}

/// Draw a full-colour picture on the display in the frame: pixel i (row by row from the top left) is `pixels[i]`, each
/// channel capped at `MAX_LEVEL`; `skip` leaves one pixel as it is (the crash alert's). The rest of the chain keeps its
/// colours. Shown by the next `show`.
pub fn set_display_rgb(pixels: &[[u8; 3]; DISPLAY_ROWS * DISPLAY_COLS], skip: Option<usize>) {
    wait_idle();
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        fill_dark(&mut s);
        for (i, p) in pixels.iter().enumerate() {
            if skip != Some(i) {
                encode(FIRST_PIXEL + i, p.map(|c| c.min(MAX_LEVEL)));
            }
        }
    });
}

fn fill_dark(s: &mut State) {
    if !s.filled {
        for i in 0..LEDS {
            encode(i, [0; 3]);
        }
        s.filled = true;
    }
}

pub fn set_delay(delay: u32) {
    critical_section::with(|cs| STATE.borrow_ref_mut(cs).status.delay = delay.min(MAX_DELAY));
}

pub fn status() -> Status {
    critical_section::with(|cs| STATE.borrow_ref(cs).status)
}

/// `0x13026B30`: every register of the block and its channel to its idle value.
fn reset_block() {
    for off in [0x04, 0x08, 0x0C] {
        write(BASE + off, 0);
    }
    write(BASE + 0x10, 1);
    write(BASE + 0x14, 0);
    write(BASE + 0x18, 0);
    for off in [0x1004, 0x1008, 0x100C] {
        write(BASE + off, 0);
    }
    write(BASE + 0x1010, 0x3F);
    for off in (0x1018..=0x103C).step_by(4) {
        write(BASE + off, 0);
    }
}

fn latch_ticks() -> u64 {
    LATCH_US as u64 * crate::rt::ticks_per_us()
}

fn done_timeout_ticks() -> u64 {
    DONE_TIMEOUT_US as u64 * crate::rt::ticks_per_us()
}

/// Estimated frame transmission time in µs at the 24 MHz IODMA clock (24 bytes × 8 bits = 192 samples/LED).
fn frame_us(delay: u32) -> u64 {
    (LEDS as u64 * 8 * (delay as u64 + 1)).min(DONE_TIMEOUT_US as u64)
}

/// Wait until no IODMA transfer is in flight (without holding the critical section while waiting), so `LED_FRAME`
/// is never modified under DMA.
fn wait_idle() {
    loop {
        let running = critical_section::with(|cs| {
            let mut s = STATE.borrow_ref_mut(cs);
            if !s.running {
                return false;
            }
            let now = crate::rt::mtime();
            if read(BASE + 0x1010) & 1 != 0 {
                write(BASE + 0x1010, 1);
                s.running = false;
                s.done_at = now;
                return false;
            }
            if now.wrapping_sub(s.started_at) >= done_timeout_ticks() {
                write(BASE + 0x1010, 1);
                s.running = false;
                s.done_at = now;
                s.status.timeouts = s.status.timeouts.wrapping_add(1);
                return false;
            }
            true
        });
        if !running {
            return;
        }
    }
}

/// `mtime` at which the chain will be ready for the next frame (`0` if ready now: no transfer in flight and the latch
/// pause has elapsed, or the chain is off).
pub fn ready_at() -> u64 {
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        if !s.status.on {
            return 0;
        }
        let now = crate::rt::mtime();
        if s.running {
            if read(BASE + 0x1010) & 1 != 0 {
                write(BASE + 0x1010, 1);
                s.running = false;
                s.done_at = now;
            } else if now.wrapping_sub(s.started_at) >= done_timeout_ticks() {
                write(BASE + 0x1010, 1);
                s.running = false;
                s.done_at = now;
                s.status.timeouts = s.status.timeouts.wrapping_add(1);
            } else {
                let tpu = crate::rt::ticks_per_us();
                let est = s.started_at + (frame_us(s.status.delay) + LATCH_US as u64) * tpu;
                return est.max(now + 500 * tpu);
            }
        }
        let latch_end = s.done_at + latch_ticks();
        if now < latch_end { latch_end } else { 0 }
    })
}

/// Without waiting: no frame is in flight and the line has been low for `LATCH_US` (or the chain is off), so the frame
/// may be changed and `show` starts the next one at once. For animations, which must not block the polling loop for
/// the 9 ms of a frame.
pub fn ready() -> bool {
    ready_at() == 0
}

/// Send the frame: on first use the clock, the block reset, the data pin and both enables (as `0x13028C02`), then the
/// vendor's start sequence (`0x13029A98`, mode 0, one block). Waits for the previous frame first (at most
/// `DONE_TIMEOUT_US`, counted in `timeouts`), so the frame is never changed under the block, and then `LATCH_US`. The
/// first frame after the enables go high is misread (2026-11-16: a red pixel `0x20 0 0` showed green; the same frame
/// sent again seconds later showed red, but not when sent again right after the first). So on first use the chain gets
/// 10 ms to power up, the frame goes out, and after `LATCH_US` it goes out again.
pub fn show() {
    let first_on = critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        fill_dark(&mut s);
        if s.status.on {
            return None;
        }
        clock::iodma_clock_on();
        reset_block();
        soc::pinmux(DATA_PIN, DATA_FUNC);
        for pin in [SUPPLY_PIN, ENABLE_PIN] {
            soc::gpio_set_level(pin, true);
            soc::gpio_make_output(pin);
            soc::pinmux(pin, 3);
        }
        s.status.on = true;
        Some(s.status.delay)
    });
    if let Some(delay) = first_on {
        crate::rt::delay_us(10_000);
        critical_section::with(|cs| {
            let mut s = STATE.borrow_ref_mut(cs);
            start(delay);
            s.running = true;
            s.started_at = crate::rt::mtime();
            s.status.frames = s.status.frames.wrapping_add(1);
        });
    }
    wait_idle();
    let (done_at, latch) = critical_section::with(|cs| (STATE.borrow_ref(cs).done_at, latch_ticks()));
    while crate::rt::mtime().wrapping_sub(done_at) < latch {}
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        start(s.status.delay);
        s.running = true;
        s.started_at = crate::rt::mtime();
        s.status.frames = s.status.frames.wrapping_add(1);
    });
}

/// `0x13029A98` with fw 1.13's descriptor: 4 << 1 | mode 0, the word count, the delay, one block (address as an SRAM
/// offset, as `kscan` takes its buffers), block count − 1, `0x7FFF`, then the enables.
fn start(delay: u32) {
    let addr = frame() as usize;
    soc::dcache_clean(addr, LEDS * BYTES_PER_LED);
    write(BASE + 0x1004, 0);
    write(BASE + 0x04, 0);
    write(BASE + 0x1010, 0x3F);
    write(BASE + 0x08, 4 << 1);
    write(BASE + 0x14, WORDS as u32);
    write(BASE + 0x18, delay);
    write(BASE + 0x1018, addr as u32 & 0x0FFF_FFFF);
    write(BASE + 0x101C, WORDS as u32);
    write(BASE + 0x1038, 0);
    write(BASE + 0x103C, 0x7FFF);
    write(BASE + 0x1008, 0);
    write(BASE + 0x0C, 1);
    write(BASE + 0x100C, 0x3F);
    write(BASE + 0x1004, 1);
    write(BASE + 0x04, 1);
}

/// Send a dark frame, wait for it, then both enables low and the clock off (the state after start-up).
pub fn off() {
    if !status().on {
        return;
    }
    wait_idle();
    critical_section::with(|_| {
        for i in 0..LEDS {
            encode(i, [0; 3]);
        }
    });
    show();
    wait_idle();
    critical_section::with(|cs| {
        let mut s = STATE.borrow_ref_mut(cs);
        write(BASE + 0x1004, 0);
        write(BASE + 0x04, 0);
        for pin in [ENABLE_PIN, SUPPLY_PIN] {
            soc::gpio_set_level(pin, false);
        }
        soc::clock_off(soc::CLK_IODMA);
        s.status.on = false;
    });
}
