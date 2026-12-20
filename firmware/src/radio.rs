//! The 2.4 GHz radio of the Sagitta in the vendor's SmartRF mode: the radio clock, the RF block set-up with the
//! synthesizer and I/Q calibrations, the SmartRF packet engine, addresses, channel and reception. Reconstructed from the
//! dongle firmware `0x0102` (docs/hardware.md, "SmartRF on the dongle"): the register accesses follow its machine code one
//! by one, including the read-modify-write steps and the strobes, so `tools/compare-radio.py` can compare our sequence
//! with the vendor's in `tools/emu-vendor.py`. The keyboard's fw 1.13 runs the same code with other board values
//! (`Board`): the early step, the receive timeout and the output-power stage.
//!
//! Written: the radio blocks (`0xA020_0000`, `0xA020_8000`, `0xB402_0000`–`0xB406_FFFF`), the radio clock
//! (`0xB060_00C0`, `0xB060_0104`), and with the output power `0xB070_002C` (dongle: set to 1) or `0xB070_0028` bits
//! 27:24, 20 and 16:12 (keyboard), as the vendor does. The AON word `0xB071_00CC` is only read.
//!
//! **Data cache:** the engine's DMA reads and writes SRAM by physical address, past the data cache, which the images
//! the bootloader starts (M3, RMK) probably run with. Like the vendor, which cleans the cache lines of a packet before
//! its transmission (`th.dcache.cpa`), `tx_start` cleans the packet's lines; `rx_start` cleans and invalidates the
//! buffer's lines (so no dirty line is written back over the received bytes later), and `rx_poll` invalidates them
//! again once the reception has finished, before anyone reads the buffer. On the dongle under the ROM loader the cache
//! is off and these are no-ops.

use crate::soc::{self, modify, read, write};

const CLK_RADIO: usize = 0xB060_00C0;
const CLK_RADIO_EN: usize = 0xB060_0104;
const AON_RF_CFG: usize = 0xB071_00CC;
const B402: usize = 0xB402_0000;
const B403: usize = 0xB403_0000;
const B404: usize = 0xB404_0000;
const B406: usize = 0xB406_0000;
const SRF: usize = 0xA020_0000;
const SRF_DMA: usize = 0xA020_8000;
const SYS_RF_EN: usize = 0xB070_002C;
const SYS_PA: usize = 0xB070_0028;

/// The board values that differ between the vendor's two firmwares (traced in `tools/emu-vendor.py`, 2026-11-14).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Board {
    /// The 2.4 GHz dongle (`0x0102`): early step (1, 2), receive timeout `0xFFFF` µs, +8 dBm from the table at
    /// `0x13013550` with `0xB070002C` = 1.
    Dongle,
    /// The keyboard (fw 1.13): early step (8, 8) (`0x30002654`), receive timeout 200 µs (`0x13031ABC`), +9 dBm from
    /// its own table at `0x13046A8C` (`0x1301B1DE`), which also sets `0xB0700028`.
    Keyboard,
}

/// Channels 0–80 (2400–2480 MHz, hypothesis).
pub const CHANNELS: usize = 81;

/// Result of the synthesizer calibration: one 7-bit value per channel, and how the steps went.
pub struct SynthCal {
    pub table: [u8; CHANNELS],
    /// Steps whose done flags never came (201 reads).
    pub timeouts: u32,
    /// Steps repeated because the flags came within fewer than five reads (or never).
    pub repeats: u32,
    /// Channels where we gave up repeating and moved on (the vendor would repeat for ever).
    pub given_up: u32,
}

/// Radio clock on, as the vendor's SmartRF PHY start (`0x130125F4`) does it.
pub fn clock_on() {
    write(CLK_RADIO, 0xFB60_00A3);
    write(CLK_RADIO_EN, 1);
    modify(B403 + 0x08, |v| v | 1);
}

/// BLE radio clock on, as the vendor's BLE baseband start (`0x13044598`) does it.
pub fn ble_clock_on() {
    // Wait for clock controller status bit 2 (as fw 1.13 `0x130445A4`), bounded so it never hangs.
    for _ in 0..100_000 {
        if read(0xB060_0008) & 4 != 0 {
            break;
        }
    }
    write(CLK_RADIO_EN, 1);
    write(CLK_RADIO, 0xF960_00A1);
    modify(B403 + 0x08, |v| v | 1);
    write(B403 + 0x10, 0);
}

/// Radio clock off, as the vendor's PHY stop (`0x130125C0`) leaves it.
pub fn clock_off() {
    write(CLK_RADIO_EN, 0);
    write(CLK_RADIO, 0xFF);
}

/// The vendor's early start-up step (dongle `0x3000665E(1, 2)`, keyboard `0x3000494C(8, 8)`): `0xB4030050` low
/// nibble and bits 13:8, with all radio clock bits forced on for the access and restored afterwards.
pub fn early_setup(board: Board) {
    let (nibble, field) = match board {
        Board::Dongle => (1, 2),
        Board::Keyboard => (8, 8),
    };
    let saved = read(CLK_RADIO);
    modify(CLK_RADIO, |v| v | 0xF000_00FF);
    modify(B403 + 0x50, |v| v & !0xF | nibble);
    modify(B403 + 0x50, |v| v & 0xFFFF_C0FF | field << 8);
    write(CLK_RADIO, saved);
}

/// The mode-0 block of constants in `0xB402xxxx` (`0x30006BAE`–`0x30006D00`).
fn mode0_constants(rate: u32) {
    let aon = read(AON_RF_CFG);
    modify(B402 + 0x368, |v| v | 0x8000_0000);
    modify(B402 + 0x280, |v| v & !1);
    modify(B402 + 0x280, |v| v & !2);
    modify(B402 + 0x280, |v| v & !4);
    modify(B402 + 0x368, |v| v & !0x700 | 0x300);
    write(B402 + 0x20C, 0x1_0000);
    write(B402 + 0x210, 0x1_0000);
    write(B402 + 0x31C, 0x4_0000);
    write(B402 + 0x320, 0x11_0001);
    write(B402 + 0x344, 2);
    write(B402 + 0x220, 0xB17);
    write(B402 + 0x380, 0x0631_0444);
    write(B402 + 0x384, 0x7318_C529);
    write(B402 + 0x388, 14);
    write(B402 + 0x390, 0x380);
    write(B402 + 0x394, 0x820F_FFFD);
    write(B402 + 0x398, 0xD629_0620);
    write(B402 + 0x39C, 26);
    write(B402 + 0x3A4, 0x380);
    write(B402 + 0x36C, 0x0480_2000);
    write(B402 + 0x2C4, 0x007E_05D4);
    write(B402 + 0x0EC, 5);
    if rate == 4 && aon & 1 == 0 {
        write(B402 + 0x244, 0x1C00);
        write(B402 + 0x1C8, 0x1104);
        write(B402 + 0x268, 0x800B_0176);
        write(B402 + 0x3D0, 0x7DF0_0000);
        write(B402 + 0x3D4, 0xC494_5FF7);
        write(B402 + 0x3D8, 24);
        write(B402 + 0x3DC, 1920);
        write(B403 + 0x130, 1);
    } else {
        write(B402 + 0x244, 0x1CAB);
        write(B402 + 0x1C8, 0x100);
        write(B402 + 0x268, 0x000B_0176);
        write(B402 + 0x3D0, 0xBE10_801E);
        write(B402 + 0x3D4, 0xD510_1DEF);
        write(B402 + 0x3D8, 30);
        write(B402 + 0x3DC, 0);
        write(B403 + 0x130, 0);
    }
}

/// Synthesizer set-up before the calibration (`0x30006790`–`0x300067F4`).
fn synth_setup() {
    modify(B403 + 0x54, |v| v & !2);
    write(B404 + 0xB8, 0);
    write(B404 + 0xBC, 0);
    modify(B404 + 0x04, |v| v | 0x4000);
    modify(B404 + 0x04, |v| v | 0x2000);
    modify(B404 + 0x254, |v| v & !0x180);
    modify(B404 + 0x254, |v| v & !0x60 | 0x40);
    modify(B404 + 0x258, |v| v & 0xFFFF_1FFF | 0x4000);
    write(B404 + 0x278, 438);
    write(B404 + 0x18, 136);
    write(B404 + 0x80, 0x7AA);
    write(B404 + 0x94, 0x7AA);
    write(B404 + 0x84, 0x7AA);
}

/// Per-channel synthesizer calibration (`0x30006158`). After it, the vendor clears `0xB4040080`/`94`/`84` again
/// (`0x30006806`), which this does too.
fn synth_calibrate() -> SynthCal {
    const MAX_REPEATS: u32 = 8;
    let mut cal = SynthCal { table: [0; CHANNELS], timeouts: 0, repeats: 0, given_up: 0 };
    modify(B404 + 0x80, |v| v | 1);
    modify(B404 + 0x9C, |v| v & !1);
    write(B404 + 0x28C, 0x1423);
    modify(B404 + 0x10, |v| v | 0x100);
    modify(B404 + 0x10, |v| v & !0xF0 | 0x40);
    modify(B404 + 0x10, |v| v & !0x100);
    let mut ch = 0;
    let mut repeats_here = 0;
    loop {
        write(B404 + 0x98, 0);
        let v = read(B404 + 0x98);
        write(B404 + 0x98, (ch as u32) << 4 | v | 4);
        write(B404 + 0x10, 0);
        modify(B404 + 0x10, |v| v | 0x400);
        modify(B404 + 0x10, |v| v | 0x4000);
        modify(B404 + 0x28C, |v| v & !0x400);
        modify(B404 + 0x28C, |v| v | 0x400);
        modify(B404 + 0x10, |v| v | 0x100);
        modify(B404 + 0x10, |v| v & !0xF0 | 0x20);
        let mut reads = 0u32;
        let repeat = loop {
            if read(B404 + 0xA0) & 0x808 == 0x808 {
                break reads < 5;
            }
            reads += 1;
            if reads == 201 {
                cal.timeouts += 1;
                break true;
            }
        };
        cal.table[ch] = ((read(B404 + 0xA0) >> 4) & 0x7F) as u8;
        modify(B404 + 0x10, |v| v & !0xF0);
        modify(B404 + 0x10, |v| v | 0x40);
        modify(B404 + 0x10, |v| v & !0x100);
        if ch + 1 == CHANNELS {
            break;
        }
        if repeat && repeats_here < MAX_REPEATS {
            cal.repeats += 1;
            repeats_here += 1;
        } else {
            if repeat {
                cal.given_up += 1;
            }
            ch += 1;
            repeats_here = 0;
        }
    }
    write(B404 + 0x10, 0);
    modify(B404 + 0x98, |v| v & !4);
    write(B404 + 0x80, 0);
    write(B404 + 0x94, 0);
    write(B404 + 0x84, 0);
    cal
}

/// Initial values of the three-halfword calibration seeds of settings 0–4 (the vendor's constant at `0x3000B670`).
const SEEDS: [u16; 15] = [2, 0, 0, 2, 0, 0, 2, 0x80, 0, 2, 0x80, 0, 3, 0, 0];

/// Output-power rows of the dongle's table (`0x13013550`): dBm and the code for `0xB403004C` bits 21:12.
const TX_POWER: [(i8, u8); 24] = [
    (-25, 0), (-20, 0), (-16, 0), (-14, 0), (-12, 0), (-10, 0), (-8, 1), (-7, 1), (-6, 1), (-5, 1), (-4, 2), (-3, 2),
    (-2, 2), (-1, 3), (0, 3), (1, 4), (2, 5), (3, 5), (4, 6), (5, 6), (6, 7), (7, 9), (8, 10), (9, 11),
];

/// Output-power rows of the keyboard's table (`0x13046A8C`, 6-byte rows): dBm, the field for `0xB0700028` bits 16:12,
/// and the code for `0xB403004C` bits 21:12.
const KBD_TX_POWER: [(i8, u8, u8); 24] = [
    (-25, 0, 0), (-20, 0, 1), (-16, 0, 8), (-14, 0, 5), (-12, 0, 12), (-10, 0, 6), (-8, 0, 9), (-7, 0, 7), (-6, 0, 13),
    (-5, 0, 10), (-4, 0, 14), (-3, 0, 14), (-2, 0, 11), (-1, 0, 15), (0, 0, 15), (1, 1, 15), (2, 2, 15), (3, 3, 15),
    (4, 5, 15), (5, 7, 15), (6, 9, 15), (7, 11, 15), (8, 15, 15), (9, 19, 15),
];

/// A reception buffer for the engine's DMA (at most 255 bytes are written): whole cache lines, so the cache
/// maintenance around a reception cannot touch anything else.
#[repr(C, align(32))]
pub struct RxBuf([u8; 256]);

impl RxBuf {
    pub const fn new() -> Self {
        RxBuf([0; 256])
    }
}

impl core::ops::Deref for RxBuf {
    type Target = [u8; 256];

    fn deref(&self) -> &[u8; 256] {
        &self.0
    }
}

impl core::ops::DerefMut for RxBuf {
    fn deref_mut(&mut self) -> &mut [u8; 256] {
        &mut self.0
    }
}

/// The radio and its calibration results. One instance; `start` must run before the other methods.
pub struct Radio {
    pub synth: SynthCal,
    /// I/Q correction values, eight word pairs per setting 0–4 (the vendor's table at `0x20011420`).
    pub iq: [u16; 80],
    seeds: [u16; 15],
    /// The radio clock register after the set-up, restored when reception starts.
    saved_clock: u32,
    /// Reads of `0xB40400CC` that never showed the I/Q measurement done (we give up after a bound; the vendor waits).
    pub iq_timeouts: u32,
    pub rate: u32,
    /// Gate the PHY clock between transfers (`set_gate`), as fw 1.13 does: its PHY configuration (`0x2000D550` =
    /// `0x618`) has bit 9 set, so the SmartRF driver gates after each finished transfer and after the idle command
    /// (`0x3000A960`, `0x3000A87C` → `0x13031818(0)` → `0x3000B8B4(0)`: `0xB0600104` = 0, `0xB06000C0` = saved &
    /// `0x521FFFFF`) and ungates before each transmission, reception and channel change (`0x3000B8B4(1)`: 1 and the
    /// saved value). The SmartRF engine (`0xA0200000`) and its timer are not behind this clock.
    pub gate: bool,
    /// The PHY clock is gated now.
    gated: core::cell::Cell<bool>,
    /// True while SmartRF has been started and not yet stopped (`stop()`).
    running: core::cell::Cell<bool>,
    /// Also release `synth_hold` (`B404 + 0x80/0x94/0x84 = 0`) when gating the PHY clock between transfers.
    pub synth_gate: bool,
    /// True while `synth_hold` (`0x7AA`) is currently asserted.
    synth_on: core::cell::Cell<bool>,
    /// Keep `synth_hold` asserted across back-to-back retries within a SmartRF burst/event.
    synth_keep_burst: core::cell::Cell<bool>,
    /// Keep `synth_hold` asserted while actively typing (released once idle).
    synth_keep_typing: core::cell::Cell<bool>,
    /// Settling delay (µs) after re-asserting `synth_hold(true)` before TX/RX starts.
    pub synth_settle_us: u16,
}

/// The bits of the radio clock register that stay on while the PHY clock is gated (fw 1.13 `0x3000B8B4`).
const CLK_RADIO_GATED: u32 = 0x521F_FFFF;

/// What the engine reports for a finished reception (the inputs of the vendor's callback `0x3000A9A4`; field meanings
/// from both link layers, docs/hardware.md "SmartRF link layer").
pub struct RxInfo {
    /// `0xA0200010`: bit 5 done; on the dongle (2026-11-14) a packet gave bits 0, 4, 5, 6, 8, 13 plus bit 2 (CRC good)
    /// or bit 1 (CRC bad), and a receive timeout (65.5 ms) bits 5, 8 and 18.
    pub status: u32,
    /// `0xA020005C`: the received 24-bit CRC (a bit error showed up in it on the dongle).
    pub crc: u32,
    /// `0xA0200190`: bits 2:1 the received PID, bit 0 the flag the sender put in `0xA020018C` bit 0.
    pub pid_crc: u32,
    /// `0xA0200114`: bits 23:16 the payload length, bits 3:1 the pipe that matched.
    pub len_pipe: u32,
    /// `0xA02000A4`: the engine's timer at the reception.
    pub time: u32,
}

impl RxInfo {
    pub fn len(&self) -> usize {
        (self.len_pipe >> 16 & 0xFF) as usize
    }

    pub fn pipe(&self) -> u32 {
        self.len_pipe >> 1 & 7
    }

    pub fn pid(&self) -> u32 {
        self.pid_crc >> 1 & 3
    }

    /// Status bits 2, 4 and 6, which both vendor link layers require.
    pub fn valid(&self) -> bool {
        self.status & 0x54 == 0x54
    }
}

/// The engine's timer (`0xA0200090`), in µs (docs/hardware.md, "SmartRF link layer").
pub fn timer() -> u32 {
    read(SRF + 0x90)
}

/// `0xA0200094`, a time the engine latches. Both vendor link layers read it only after their own transmit start
/// (keyboard `0x3000A6BC`, dongle `0x3000A726`) and schedule the next connection event at it plus the interval; by the
/// on-air timing (docs/hardware.md, "SmartRF link layer") it holds the start of the last transmission (inference).
pub fn timer_latch() -> u32 {
    read(SRF + 0x94)
}

/// Start the engine's timer as the vendor's link-layer init does (`0x13031988` with `0x13032824(2)`), with the compare
/// value off.
pub fn timer_start() {
    modify(SRF + 0x8C, |v| v & !3 | 2);
    modify(SRF + 0x8C, |v| v | 4);
    write(SRF + 0xA8, 0xFFFF_FFFF);
}

/// SmartRF's channel selection (`srf_afh.c`, BLE's algorithm #1): the hop state of a connection.
pub struct Hop {
    /// The unmapped channel index (0–36) of the next connection event.
    pub index: u8,
    pub increment: u8,
    /// Bit n set: channel index n is used (40 bits).
    pub map: [u8; 5],
}

impl Hop {
    fn used(&self, i: u8) -> bool {
        i < 40 && self.map[i as usize / 8] >> (i % 8) & 1 != 0
    }

    /// The channel index of the next event: the index itself if the map uses it, else the (index mod used)-th used
    /// index (`0x3000993A`).
    pub fn mapped(&self) -> u8 {
        if self.used(self.index) {
            return self.index;
        }
        let count = (0..40).filter(|&i| self.used(i)).count() as u8;
        if count == 0 {
            return self.index;
        }
        let n = self.index % count;
        (0..40).filter(|&i| self.used(i)).nth(n as usize).unwrap_or(0)
    }

    /// Move to the next event (`0x300099DC` with 0): index ← (index + increment) mod 37.
    pub fn advance(&mut self) {
        self.index = ((self.index as u16 + self.increment as u16) % 37) as u8;
    }
}

/// The RF channel (`0xA0200134`) of a channel index at `rate` Mbit/s (`0x3000A644`).
pub fn rf_channel(index: u8, rate: u32) -> u8 {
    match rate {
        4 => ((index >> 1) + 1) * 4,
        1 | 2 => index * 2 + 2,
        _ => 2,
    }
}

impl Radio {
    pub const fn new() -> Self {
        Radio {
            synth: SynthCal { table: [0; CHANNELS], timeouts: 0, repeats: 0, given_up: 0 },
            iq: [0; 80],
            seeds: SEEDS,
            saved_clock: 0,
            iq_timeouts: 0,
            rate: 0,
            gate: false,
            gated: core::cell::Cell::new(false),
            running: core::cell::Cell::new(false),
            synth_gate: false,
            synth_on: core::cell::Cell::new(false),
            synth_keep_burst: core::cell::Cell::new(false),
            synth_keep_typing: core::cell::Cell::new(false),
            synth_settle_us: 450,
        }
    }

    pub const fn with_gate(mut self, gate: bool) -> Self {
        self.gate = gate;
        self
    }

    pub const fn with_synth_gate(mut self, synth_gate: bool) -> Self {
        self.synth_gate = synth_gate;
        self
    }

    /// Switch `synth_hold` gating between transfers on or off. Turning it off while SmartRF is running restores
    /// `synth_hold(true)` immediately so the synthesizer is already locked before the next transfer.
    pub fn set_synth_gate(&mut self, on: bool) {
        self.synth_gate = on;
        if !on && self.running.get() && !self.synth_on.get() {
            let was_gated = self.gated.get();
            self.clock_ungate_inner(true);
            if was_gated {
                self.clock_gate_inner(false);
            }
        }
    }

    /// Set the synthesizer settling delay (µs) after re-asserting `synth_hold(true)`.
    pub fn set_synth_settle(&mut self, us: u16) {
        self.synth_settle_us = us;
    }

    /// The vendor's SmartRF PHY start and PHY init (`0x130125F4`, `0x130121DA`) at `rate` Mbit/s (2 or 4) on
    /// `channel` (0–80), with the defaults of its configuration block: packet format 4, CRC initial value `0x555555`,
    /// the board's receive timeout and output power. `rx` sets the direction bits (`0xB4060004` bit 10, `0xA020000C`
    /// bit 8) as the paired dongle has them (its start at 4 Mbit/s); its first start at 2 Mbit/s and both of the
    /// keyboard's starts have them clear. Ends idle (no reception).
    pub fn start(&mut self, rate: u32, channel: u8, rx: bool, board: Board) {
        self.rate = rate;
        clock_on();
        self.running.set(true);
        self.gated.set(false);
        self.rf_init(rate);
        self.saved_clock = read(CLK_RADIO);
        write(SRF_DMA + 0x14, 0);
        write(SRF_DMA + 0x0C, 0);
        modify(B406 + 0x04, |v| v & !0x400 | (rx as u32) << 10);
        if rx {
            modify(SRF + 0x0C, |v| v | 0x100);
        } else {
            modify(SRF + 0x0C, |v| v & !0x100);
        }
        write(SRF + 0xB8, 0);
        write(SRF + 0x134, 0x9F00);
        write(B403 + 0x10, 1);
        write(SRF + 0x64, 23);
        write(SRF + 0x8C, 0);
        write(SRF + 0x68, 0x1303_1301);
        write(SRF + 0x12C, 255);
        write(SRF + 0x20, 24);
        write(SRF + 0x18C, 0x3_0000);
        let rate_bits = match rate {
            2 => 0x0100_0000,
            4 => 0x0200_0000,
            _ => 0,
        };
        modify(SRF + 0x20, |v| v & 0xFCFF_FFFF | rate_bits);
        modify(SRF + 0x6C, |v| v & 0xFFFF_F000 | 9);
        modify(SRF + 0x60, |v| v & !0x7F);
        write(SRF + 0x78, 0x1_0001);
        modify(SRF + 0x1C, |v| v & !1);
        modify(SRF + 0x0C, |v| v | 0x20);
        // PHY init: the configuration block.
        write(SRF + 0x58, 0x55_5555);
        modify(SRF + 0x54, |v| v & !6 | 4);
        let timeout: u32 = if board == Board::Keyboard { 200 } else { 0xFFFF };
        modify(SRF + 0x74, |v| v & 0xFF00_00FF | timeout << 8);
        match board {
            Board::Dongle => self.set_tx_power(8),
            Board::Keyboard => self.set_tx_power_keyboard(9),
        }
        self.set_channel(channel);
        self.synth_hold(true);
        write(SRF + 0x68, 5 << 8 | read(SRF + 0x68) & 0x00FF_00FF | 5 << 24);
        modify(SRF + 0x20, |v| v & !0xC | 8);
        // Idle (`0x3000A8D8`, `0x13011FDA`).
        write(SRF + 0x08, 0xC);
        modify(SRF + 0x1C, |v| v & !0x3E | 2);
        modify(SRF + 0x14, |v| v | 0x7F_FFFF);
        write(SRF_DMA + 0x04, 0);
        // Keep `start()`'s write sequence identical to fw 1.13 (`compare-radio.py`); transfers release `synth_hold`
        // once `clock_gate()` runs after the first TX/RX.
        self.clock_gate_inner(false);
    }

    /// Switch the PHY clock gating between transfers on or off (`gate`); off ungates at once.
    pub fn set_gate(&mut self, on: bool) {
        self.gate = on;
        if !on && self.gated.get() {
            self.clock_ungate();
        }
    }

    /// Keep `synth_hold` asserted across retries within an active SmartRF event/burst; when cleared while already
    /// gated idle (and no typing hold is active), releases `synth_hold` immediately.
    pub fn set_synth_burst(&self, keep: bool) {
        self.synth_keep_burst.set(keep);
        self.update_synth_keep();
    }

    /// Keep `synth_hold` asserted while actively typing; when cleared while already gated idle (and no burst hold is
    /// active), releases `synth_hold` immediately.
    pub fn set_synth_typing(&self, keep: bool) {
        self.synth_keep_typing.set(keep);
        self.update_synth_keep();
    }

    fn update_synth_keep(&self) {
        if !self.synth_keep_burst.get()
            && !self.synth_keep_typing.get()
            && self.running.get()
            && self.gate
            && self.gated.get()
            && self.synth_gate
            && self.synth_on.get()
        {
            self.clock_ungate_inner(false);
            self.clock_gate_inner(true);
        }
    }

    /// The PHY clock gated, if `gate` is on (fw 1.13 `0x3000B8B4(0)`), optionally releasing `synth_hold`.
    fn clock_gate(&self) {
        self.clock_gate_inner(self.synth_gate && !self.synth_keep_burst.get() && !self.synth_keep_typing.get());
    }

    fn clock_gate_inner(&self, release_synth: bool) {
        if self.gate {
            if release_synth {
                self.synth_hold(false);
            }
            write(CLK_RADIO_EN, 0);
            write(CLK_RADIO, self.saved_clock & CLK_RADIO_GATED);
            self.gated.set(true);
        }
    }

    /// The PHY clock on with its value after the set-up (fw 1.13 `0x3000B8B4(1)`), optionally re-asserting
    /// `synth_hold(true)` and waiting `synth_settle_us` if the synthesizer was released.
    fn clock_ungate_inner(&self, enable_synth: bool) {
        if self.gated.get() {
            write(CLK_RADIO_EN, 1);
            write(CLK_RADIO, self.saved_clock);
            self.gated.set(false);
        }
        if enable_synth && !self.synth_on.get() {
            self.synth_hold(true);
            if self.synth_settle_us != 0 {
                crate::rt::delay_us(self.synth_settle_us as u32);
            }
        }
    }

    fn clock_ungate(&self) {
        self.clock_ungate_inner(self.synth_gate);
    }

    /// `0x3000674C(0, rate, 1)`: the whole RF set-up of mode 0 with both calibrations.
    fn rf_init(&mut self, rate: u32) {
        write(B403 + 0x130, 0);
        self.seeds = SEEDS;
        mode0_constants(rate);
        synth_setup();
        self.synth = synth_calibrate();
        self.iq_calibrate();
        let setting = if rate == 4 { 4 } else { 2 };
        self.load_iq(setting);
        self.apply_seed(setting);
        let aon = read(AON_RF_CFG);
        write(B403 + 0x12C, 0x4210_2211 | if aon & 1 == 0 { 3 << 16 } else { 0 });
        write(B404 + 0x260, 0x283);
        write(B404 + 0x264, 0x4F00);
        modify(B403 + 0x4C, |v| v & !4);
        write(B406 + 0x04, 32);
        write(B406 + 0x08, 0x0300_0708);
        write(B406 + 0x0C, 0);
        write(B406 + 0x10, 0x0C0F_080E);
        write(B406 + 0x14, 0x040D_000C);
        write(B406 + 0x18, 0x0109_0208);
        write(B406 + 0x1C, 0x0304_0340);
        write(B406 + 0x20, 0x0380_03C0);
        write(B406 + 0x24, 0x2800_303F);
        write(B406 + 0x30, 10);
        write(B406 + 0x38, 0x710A);
        write(B406 + 0x4C, 0x001A_013F);
        write(B406 + 0x50, 0x0018_1801);
    }

    /// The I/Q calibration (`0x30006812`–`0x30006A88`): a measurement for settings 0–2, then, unless AON bit 0 is set, a
    /// search per gain step for settings 3 and 4.
    fn iq_calibrate(&mut self) {
        const WAIT_LIMIT: u32 = 100_000;
        let saved = read(B403 + 0x10);
        modify(B403 + 0x10, |v| v & !3);
        for off in [0xDC, 0xFC, 0xE0, 0x100, 0xE4, 0x104, 0xE8, 0x108, 0xEC, 0x10C, 0xF0, 0x110, 0xF4, 0x114, 0xF8, 0x118] {
            write(B404 + off, 0);
        }
        self.select_synth(1, 42);
        for setting in 0..3usize {
            modify(B403 + 0x12C, |v| v & !0xF | setting as u32);
            let s = &self.seeds[setting * 3..setting * 3 + 3];
            write(B404 + 0xC0, s[2] as u32);
            write(B404 + 0xC4, (s[0] as u32) << 8 | s[1] as u32 | 0x8000);
            modify(B403 + 0x54, |v| v | 0x80);
            modify(B404 + 0x260, |v| v & !2);
            modify(B404 + 0x260, |v| v | 1);
            modify(B404 + 0x260, |v| v & 0xFFFF_EFFF);
            modify(B404 + 0x258, |v| v & !0x60);
            modify(B404 + 0x258, |v| v | 0x40);
            modify(B404 + 0x25C, |v| v | 2);
            modify(B404 + 0x10, |v| v | 0x100);
            modify(B404 + 0x10, |v| v & !0xF0);
            modify(B404 + 0x10, |v| v | 0x70);
            modify(B404, |v| v | 4);
            modify(B404, |v| v & !4);
            let mut n = 0;
            while read(B404 + 0xCC) & 8 == 0 {
                n += 1;
                if n == WAIT_LIMIT {
                    self.iq_timeouts += 1;
                    break;
                }
            }
            for k in 0..8 {
                let lo = read(B404 + 0x3C0 + 8 * k);
                let hi = read(B404 + 0x3C4 + 8 * k);
                self.iq[setting * 16 + 2 * k] = (hi & !0xFF | (lo >> 8) & 0xFF) as u16;
                self.iq[setting * 16 + 2 * k + 1] = ((hi << 8) & 0xFF_FF00 | lo & 0xFF) as u16;
            }
            modify(B404 + 0x260, |v| v | 2);
            modify(B404 + 0x10, |v| v & !0xF0);
            modify(B404 + 0x10, |v| v | 0x40);
            modify(B404 + 0x10, |v| v & !0x100);
            modify(B403 + 0x54, |v| v & !0x80);
        }
        if read(AON_RF_CFG) & 1 == 0 {
            for setting in [3usize, 4] {
                modify(B403 + 0x12C, |v| v & !0xF | setting as u32);
                let s = &self.seeds[setting * 3..setting * 3 + 3];
                let (s0, s1, s2) = (s[0], s[1], s[2]);
                write(B404 + 0xC0, s2 as u32);
                write(B404 + 0xC4, (s0 as u32) << 8 | s1 as u32 | 0x8000);
                modify(B403 + 0x54, |v| v | 0x80);
                for step in 0..16u8 {
                    self.iq_search(setting, step);
                }
                modify(B403 + 0x54, |v| v & !0x80);
            }
        }
        modify(B403 + 0x10, |v| v & !3 | saved & 3);
        self.select_synth(0, 0);
    }

    /// One gain step of the search (`0x30006A14`–`0x30006A5C`, `0x30006D06`–`0x30006DE2`): the I and Q values start at
    /// `0x80` and move by one until the comparator bits in `0xB4040264` change, or the value reaches 0 or 255.
    fn iq_search(&mut self, setting: usize, step: u8) {
        // [step, compare 0, compare 1, I done, Q done, I value, Q value], as the vendor's stack structure.
        let mut st = [step, 0, 0, 0, 0, 0x80, 0x80];
        iq_step(&mut st);
        let (first0, first1) = (st[1], st[2]);
        let entry = setting * 16 + 2 * (step as usize >> 1);
        let shift = (step & 1) * 8;
        while st[3] == 0 || st[4] == 0 {
            if st[5].wrapping_sub(1) <= 253 {
                let d = if st[3] != 0 { 0 } else if st[2] == 1 { 1 } else { 255 };
                st[5] = st[5].wrapping_add(d);
            } else {
                st[3] = 1;
            }
            if st[6].wrapping_sub(1) <= 253 {
                let d = if st[4] != 0 { 0 } else if st[1] == 1 { 255 } else { 1 };
                st[6] = st[6].wrapping_add(d);
            } else {
                st[4] = 1;
            }
            iq_step(&mut st);
            if st[2] != first1 {
                st[3] = 1;
                self.iq[entry] = self.iq[entry] & !(0xFF << shift) | (st[5] as u16) << shift;
            }
            if st[1] != first0 {
                st[4] = 1;
                self.iq[entry + 1] = self.iq[entry + 1] & !(0xFF << shift) | (st[6] as u16) << shift;
            }
        }
    }

    /// `0x300065E6`: the I/Q values of one setting into `0xB40400DC`–`0xB4040118`.
    fn load_iq(&mut self, setting: usize) {
        if read(AON_RF_CFG) & 1 != 0 && setting > 2 {
            self.iq[setting * 16..setting * 16 + 16].fill(0);
        }
        for k in 0..8 {
            write(B404 + 0xDC + 4 * k, self.iq[setting * 16 + 2 * k] as u32);
            write(B404 + 0xFC + 4 * k, self.iq[setting * 16 + 2 * k + 1] as u32);
        }
    }

    /// `0x30006570`: one setting's seed into `0xB40400C0`/`C4`.
    fn apply_seed(&mut self, setting: usize) {
        if read(AON_RF_CFG) & 1 != 0 && setting != 2 {
            self.seeds[setting * 3..setting * 3 + 3].fill(0);
        }
        modify(B403 + 0x54, |v| v & !0x20);
        let s = &self.seeds[setting * 3..setting * 3 + 3];
        write(B404 + 0xC0, s[2] as u32);
        write(B404 + 0xC4, (s[0] as u32) << 8 | s[1] as u32 | 0x8000);
    }

    /// `0x3000641A`: load channel `ch`'s synthesizer value, then `0xB403004C` bit 0 = `enable`, bit 3 clear, bits 11:4 =
    /// `ch`.
    fn select_synth(&self, enable: u32, ch: u32) {
        load_synth(self.synth.table[ch as usize]);
        modify(B403 + 0x4C, |v| v & !1 | enable & 1);
        modify(B403 + 0x4C, |v| v & !8);
        modify(B403 + 0x4C, |v| v & 0xFFFF_F00F | ch << 4);
    }

    /// `0x1300EC98` and `0x300066D8`: the first row of the vendor's power table at or above `dbm`.
    fn set_tx_power(&self, dbm: i8) {
        let dbm = dbm.clamp(-25, 9);
        let code = TX_POWER.iter().find(|r| r.0 >= dbm).map_or(11, |r| r.1) as u32;
        write(SYS_RF_EN, 1);
        let saved = read(CLK_RADIO);
        modify(CLK_RADIO, |v| v | 0xF000_00FF);
        modify(B403 + 0x4C, |v| v | 2);
        modify(B403 + 0x4C, |v| v & 0xFFC0_0FFF | code << 12);
        write(CLK_RADIO, saved);
    }

    /// The keyboard's output power (`0x1301B1DE` with its table at `0x13046A8C`): the first row at or above `dbm`.
    /// Unlike the dongle's, it does not write `0xB070002C`; it first sets `0xB0700028` bits 16:12 to the row's field,
    /// bits 27:24 to 4 and bit 20 in one read-modify-write (traced: `0x04113000` at +9 dBm from 0), then sets the code
    /// as the dongle's does.
    fn set_tx_power_keyboard(&self, dbm: i8) {
        let dbm = dbm.clamp(-25, 9);
        let (_, field, code) = KBD_TX_POWER.iter().copied().find(|r| r.0 >= dbm).unwrap_or(KBD_TX_POWER[23]);
        modify(SYS_PA, |v| (v & 0xFFFE_0FFF | (field as u32) << 12) & 0xF0FF_FFFF | 0x0410_0000);
        let saved = read(CLK_RADIO);
        modify(CLK_RADIO, |v| v | 0xF000_00FF);
        modify(B403 + 0x4C, |v| v | 2);
        modify(B403 + 0x4C, |v| v & 0xFFC0_0FFF | (code as u32) << 12);
        write(CLK_RADIO, saved);
    }

    /// `0x3000B50A`: the channel (0–80) and its synthesizer value.
    pub fn set_channel(&self, ch: u8) {
        if ch as usize >= CHANNELS {
            return;
        }
        modify(SRF + 0x134, |v| v & !0xFF | ch as u32);
        let gated = self.gated.get();
        if gated {
            self.clock_ungate_inner(false);
        }
        load_synth(self.synth.table[ch as usize]);
        if gated {
            self.clock_gate_inner(false);
        }
    }

    /// `0x30006726`: the three synthesizer registers held (`0x7AA`) or released (0).
    fn synth_hold(&self, on: bool) {
        let v = if on { 0x7AA } else { 0 };
        write(B404 + 0x80, v);
        write(B404 + 0x94, v);
        write(B404 + 0x84, v);
        self.synth_on.set(on);
    }

    /// The base address and pipe prefixes for reception, as the paired dongle sets them (`0x13012190`, `0x13012770`,
    /// `0x1301216A`, `0x1301219A`): pipes not listed are disabled.
    pub fn set_address(&self, base: u32, pipes: &[(u8, u8)]) {
        write(SRF + 0x24, base);
        modify(SRF + 0x8C, |v| v & !3 | 2);
        modify(SRF + 0x8C, |v| v | 4);
        write(SRF + 0xA8, 0xFFFF_FFFF);
        let mut mask = 0;
        for &(pipe, prefix) in pipes {
            if pipe < 8 {
                write(SRF + 0x28 + 4 * pipe as usize, prefix as u32);
                mask |= 1 << pipe;
            }
        }
        write(SRF + 0x4C, mask);
    }

    /// The device's address set-up (keyboard `0x130319C2`, `0x130319F6`, `0x13031A0E`): the base address, pipe 0's
    /// prefix, and pipe 0 alone enabled for reception. Unlike `set_address` it leaves the engine's timer alone, on which
    /// the device schedules its connection events.
    pub fn set_device_address(&self, base: u32, prefix: u8) {
        write(SRF + 0x24, base);
        write(SRF + 0x28, prefix as u32);
        write(SRF + 0x4C, 1);
    }

    /// How long a reception waits for a packet before it ends with status bit 18 (`0xA0200074` bits 23:8, in µs; the
    /// dongle uses `0xFFFF`, the keyboard 200; on the dongle `0xFFFF` ended empty receptions after 65.5 ms).
    pub fn set_rx_timeout(&self, us: u16) {
        modify(SRF + 0x74, |v| v & 0xFF00_00FF | (us as u32) << 8);
    }

    /// Transmit `data` (1–255 bytes in SRAM) on pipe `pipe` with PID `pid` and the flag `0xA020018C` bit 0, as the
    /// vendor's host does (`0x3000A7A0`, then `0x3000A7CE` with the DMA set before the engine starts). The address is the
    /// base plus the pipe's prefix (`set_address`). Finish with `done_poll`.
    /// Returns the engine timer (`timer()`) captured right before triggering TX (after any `synth_settle_us` wait).
    pub fn tx_start(&self, data: &[u8], pipe: u8, pid: u8, flag: bool) -> u32 {
        write(SRF + 0x48, 1 << (pipe & 7));
        modify(SRF + 0x20, |v| v & 0xFF00_FFFF | (data.len() as u32 & 0xFF) << 16);
        modify(SRF + 0x18C, |v| v & 0xFFFF_8000 | flag as u32 | (pid as u32 & 3) << 1);
        self.clock_ungate_inner(true);
        soc::dcache_clean(data.as_ptr() as usize, data.len());
        write(SRF_DMA + 0x18, data.as_ptr() as u32 & 0x0FFF_FFFF);
        write(SRF_DMA + 0x1C, data.len() as u32 & 0xFF);
        write(SRF_DMA + 0x08, 0);
        write(SRF_DMA + 0x04, 1);
        write(SRF + 0x04, 0);
        let tx_at = timer();
        write(SRF + 0x08, 2);
        tx_at
    }

    /// The status of a finished transmission or reception (bit 5), acknowledged, with the DMA stopped, keeping the
    /// PHY clock and `synth_hold` on for an immediately-following RX (`exchange_pipe`).
    pub fn done_poll_keep(&self) -> Option<u32> {
        let status = read(SRF + 0x10);
        if status & 0x20 == 0 {
            return None;
        }
        modify(SRF + 0x14, |v| v | status);
        write(SRF_DMA + 0x04, 0);
        Some(status)
    }

    /// The status of a finished transmission or reception (bit 5), acknowledged, with the DMA stopped and the PHY
    /// clock gated; `None` while the engine is busy.
    pub fn done_poll(&self) -> Option<u32> {
        let status = self.done_poll_keep()?;
        self.clock_gate();
        Some(status)
    }

    /// Start one reception into `buf` (at most 255 bytes), as `0x3000A88A`: the radio clock back to its value after the
    /// set-up, then the engine and its DMA. The buffer's cache lines are cleaned and invalidated first.
    pub fn rx_start(&self, buf: &mut RxBuf) {
        soc::dcache_clean_invalidate(buf.0.as_ptr() as usize, buf.0.len());
        self.clock_ungate_inner(true);
        write(SRF + 0x04, 1);
        write(SRF + 0x08, 1);
        write(SRF_DMA + 0x18, buf.0.as_mut_ptr() as u32 & 0x0FFF_FFFF);
        write(SRF_DMA + 0x1C, 0xFF);
        write(SRF_DMA + 0x08, 1);
        write(SRF_DMA + 0x04, 1);
    }

    /// The finished reception into `buf` (the buffer `rx_start` got), if the engine reports one (status bit 5);
    /// acknowledges it and stops the DMA like the vendor's interrupt handler and callback, then invalidates the
    /// buffer's cache lines so the received bytes are read from memory.
    pub fn rx_poll(&self, buf: &mut RxBuf) -> Option<RxInfo> {
        let status = read(SRF + 0x10);
        if status & 0x20 == 0 {
            return None;
        }
        modify(SRF + 0x14, |v| v | status);
        let info = RxInfo {
            status,
            crc: read(SRF + 0x5C),
            pid_crc: read(SRF + 0x190),
            len_pipe: read(SRF + 0x114),
            time: read(SRF + 0xA4),
        };
        write(SRF_DMA + 0x04, 0);
        self.clock_gate();
        // SAFETY: the lines of an `RxBuf` hold nothing but the buffer, and the CPU has not written it since `rx_start`.
        unsafe { soc::dcache_invalidate(buf.0.as_ptr() as usize, buf.0.len()) };
        Some(info)
    }

    /// End a transmission or reception that did not finish: the engine's idle command (`0xA0200008` = `0xC`, as
    /// `0x3000A8D8`) and the DMA off.
    pub fn abort(&self) {
        write(SRF + 0x08, 0xC);
        write(SRF_DMA + 0x04, 0);
        self.clock_gate();
    }

    /// Stop the engine and the DMA, release `synth_hold`, and switch the radio clock off.
    pub fn stop(&self) {
        if !self.running.replace(false) {
            return;
        }
        if self.gated.get() {
            self.clock_ungate_inner(false);
        }
        self.synth_keep_burst.set(false);
        self.synth_keep_typing.set(false);
        self.synth_hold(false);
        modify(SRF + 0x0C, |v| v & 0xFF80_0000);
        write(SRF_DMA + 0x04, 0);
        clock_off();
        self.gated.set(false);
    }

    /// Initialize the RF front-end and calibrations for the RivieraWaves BLE baseband (`0x13044F86` + `0x30004AA4`,
    /// docs/hardware.md "RivieraWaves BLE bring-up"). Caller must have already enabled the BLE clock (`ble_clock_on`)
    /// and written the Exchange Memory base (`0xB40002B4`) and frequency table (`EM + 0x100`).
    pub fn ble_rf_init(&mut self, board: Board) {
        const BLE: usize = 0xB400_0000;
        // BLE modem constants (`0x13044F86`, traced in emu-vendor.py).
        modify(B402 + 0x368, |v| v & !0x700 | 0x8000_0300);
        write(B402 + 0x244, 0x1D55);
        write(B402 + 0x20C, 0x0001_0000);
        write(B402 + 0x210, 0x0001_0000);
        write(B402 + 0x31C, 0x0004_0000);
        write(B402 + 0x320, 0x0010_0001);
        write(B402 + 0x344, 2);
        write(B402 + 0x220, 0x0B17);
        write(B402 + 0x380, 0x0631_0444);
        write(B402 + 0x384, 0x7318_C529);
        write(B402 + 0x388, 0x0E);
        write(B402 + 0x390, 0x0380);
        write(B402 + 0x394, 0xC20F_FBDB);
        write(B402 + 0x398, 0xD626_2728);
        write(B402 + 0x39C, 0x1C);
        write(B402 + 0x3A4, 0x0380);
        write(B402 + 0x36C, 0x0480_2000);
        write(B402 + 0x3A8, 0x0842_1083);
        write(B402 + 0x3AC, 0x5294_A521);
        write(B402 + 0x3B0, 0x0A);
        write(B402 + 0x3B8, 0x0380);
        write(B402 + 0x3BC, 0x0621_0421);
        write(B402 + 0x3C0, 0x839C_C629);
        write(B402 + 0x3C4, 0x10);
        write(B402 + 0x3CC, 0x0380);
        write(B402 + 0x2C4, 0x0078_05DC);
        write(B402 + 0x2C0, 0x0C07);
        write(B402 + 0x29C, 0x0308_1F1F);
        write(B402 + 0x0EC, 5);
        write(B402 + 0x268, 0x000B_0176);

        // RivieraWaves radio timing & interface registers (`0x13044F86`).
        write(BLE + 0x338, 0x0F0F_0000);
        write(BLE + 0x870, 0);
        write(BLE + 0x874, 0x10);
        write(BLE + 0x87C, 0xE400_E400);
        write(BLE + 0x878, 0x00C0_0040);
        write(BLE + 0x880, 0x0028_0328);
        write(BLE + 0x884, 0x0040_0740);
        write(BLE + 0x888, 0x0040_073C);
        write(BLE + 0x88C, 0x0000_0740);
        write(BLE + 0x890, 0x0605_0503);
        write(BLE + 0x894, 0x0300_0304);
        write(BLE + 0x898, 0x3100_0606);
        write(BLE + 0x89C, 0x0E00_0006);
        write(BLE + 0x070, 0x004A_0000);
        write(BLE + 0x074, 0x8420_2010);
        write(BLE + 0x2D8, 0);

        // Shared RF calibration (`0x30004AA4` in BLE mode).
        write(B403 + 0x130, 0);
        self.seeds = SEEDS;
        synth_setup();
        self.synth = synth_calibrate();
        self.iq_calibrate();

        // Load hardware synth calibration LUT into B403 + 0x5C..0x6C (`0x3000475C`) for automatic BLE hopping.
        modify(B404 + 0x10, |v| v | 0x100);
        modify(B404 + 0x10, |v| v & !0xF0 | 0x40);
        modify(B404 + 0x10, |v| v & !0x100);
        modify(B404 + 0x80, |v| v & !1);
        modify(B404 + 0x9C, |v| v | 1);
        modify(B403 + 0x54, |v| v & !0xC | 8);
        write(B403 + 0x5C, (read(B404 + 0x290) & 0xFF80) | 0xB423_0000);
        for i in 0..4usize {
            let base = 2 + i * 20;
            let w = (self.synth.table[base] as u32)
                | (self.synth.table[base + 5] as u32) << 8
                | (self.synth.table[base + 10] as u32) << 16
                | (self.synth.table[base + 15] as u32) << 24;
            write(B403 + 0x60 + i * 4, w);
        }

        // Load I/Q table for setting 1 (`FUN_ram_300048d4(1)`) and BLE seed registers (`0xB4030104`–`0xB4030110`).
        self.load_iq(1);
        write(B403 + 0x104, self.seeds[2] as u32 | 0x00C0_0000);
        write(
            B403 + 0x108,
            (((self.seeds[0] as u32) << 8 | self.seeds[1] as u32 | 0x8000) & 0xFFFF) | 0x00C4_0000,
        );
        write(B403 + 0x10C, self.seeds[5] as u32 | 0x00C0_0000);
        write(
            B403 + 0x110,
            (((self.seeds[3] as u32) << 8 | self.seeds[4] as u32 | 0x8000) & 0xFFFF) | 0x00C4_0000,
        );
        modify(B403 + 0x54, |v| v & !0xC00 | 0x20);

        write(BLE + 0x2E4, 0);
        write(BLE + 0x2F0, 0x0084_07AA);
        write(BLE + 0x300, 0x0084_0000);
        write(BLE + 0x310, 0x0084_07AA);
        write(BLE + 0x320, 0x0084_0000);

        let aon = read(AON_RF_CFG);
        write(B403 + 0x12C, 0x4210_2211 | if aon & 1 == 0 { 3 << 16 } else { 0 });
        write(B404 + 0x260, 0x283);
        modify(B404 + 0x264, |v| v & !0x7F00 | 0x4F00);
        modify(B403 + 0x4C, |v| v & !4);

        write(B406 + 0x04, 0x20);
        write(B406 + 0x08, 0x0300_0708);
        write(B406 + 0x0C, 0);
        write(B406 + 0x10, 0x0C0F_080E);
        write(B406 + 0x14, 0x040D_000C);
        write(B406 + 0x18, 0x0109_0208);
        write(B406 + 0x1C, 0x0304_0340);
        write(B406 + 0x20, 0x0380_03C0);
        write(B406 + 0x24, 0x1000_303F);
        write(B406 + 0x30, 10);
        write(B406 + 0x38, 0x7110);
        write(B406 + 0x4C, 0x001A_013F);
        write(B406 + 0x50, 0x001A_1A01);

        match board {
            Board::Dongle => self.set_tx_power(8),
            Board::Keyboard => self.set_tx_power_keyboard(9),
        }
        self.saved_clock = read(CLK_RADIO);
        self.gated.set(false);
    }
}

/// `0x300062BA` with `0x30006282`: a channel's synthesizer value into `0xB4040290` bits 6:0.
fn load_synth(value: u8) {
    modify(B404 + 0x10, |v| v | 0x100);
    modify(B404 + 0x10, |v| v & !0xF0);
    modify(B404 + 0x10, |v| v | 0x40);
    modify(B404 + 0x10, |v| v & !0x100);
    modify(B404 + 0x80, |v| v & !1);
    modify(B404 + 0x9C, |v| v | 1);
    write(B404 + 0x28C, 0xB423);
    modify(B404 + 0x290, |v| v & !0x7F);
    modify(B404 + 0x290, |v| v | value as u32 & 0x7F);
}

/// `0x300062EC`: set one gain step's I and Q values and read the two comparator bits into `st[1]`, `st[2]`.
fn iq_step(st: &mut [u8; 7]) {
    let step = st[0] as u32;
    modify(B404 + 0x258, |v| v & !0x600);
    modify(B404 + 0x258, |v| v & 0xFFFF_E7FF);
    modify(B404 + 0x258, |v| v | (step << 7) & 0x600);
    modify(B404 + 0x258, |v| v | (step << 11) & 0x1800);
    let reg_i = B404 + 4 * (55 + (step as usize >> 1));
    let reg_q = B404 + 4 * (63 + (step as usize >> 1));
    let shift = (step & 1) * 8;
    modify(reg_i, |v| v & !(0xFF << shift));
    modify(reg_q, |v| v & !(0xFF << shift));
    modify(reg_i, |v| v | (st[5] as u32) << shift);
    modify(reg_q, |v| v | (st[6] as u32) << shift);
    modify(B404 + 0x260, |v| v | 2);
    modify(B404 + 0x260, |v| v | 1);
    modify(B404 + 0x260, |v| v & 0xFFFF_EFFF);
    modify(B404 + 0x258, |v| v & !0x60);
    modify(B404 + 0x258, |v| v | 0x40);
    modify(B404 + 0x25C, |v| v | 2);
    modify(B404 + 0x10, |v| v | 0x100);
    modify(B404 + 0x10, |v| v & !0xF0);
    modify(B404 + 0x10, |v| v | 0x70);
    modify(B404 + 0xC8, |v| v | 1);
    // SAFETY: three no-ops, as the vendor waits before reading the comparators.
    unsafe { core::arch::asm!("nop", "nop", "nop") };
    st[1] = (read(B404 + 0x264) & 1) as u8;
    st[2] = (read(B404 + 0x264) >> 1 & 1) as u8;
    modify(B404 + 0xC8, |v| v & !1);
    modify(B404 + 0x10, |v| v & !0xF0);
    modify(B404 + 0x10, |v| v | 0x40);
    modify(B404 + 0x10, |v| v & !0x100);
}
