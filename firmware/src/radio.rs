//! The 2.4 GHz radio of the Sagitta, first part: the radio clock, the RF block set-up for the vendor's SmartRF mode and the
//! synthesizer calibration over channels 0–80. Reconstructed from the dongle firmware `0x0102` (docs/hardware.md, "SmartRF
//! on the dongle"): the register accesses follow its machine code one by one, including the read-modify-write steps and
//! the strobes, so `tools/emu-vendor.py` can compare our sequence with the vendor's. The I/Q calibration and the SmartRF
//! packet engine come later.
//!
//! Only registers of the radio blocks (`0xB402_0000`–`0xB406_FFFF`) and the radio clock (`0xB060_00C0`, `0xB060_0104`)
//! are written; the AON word `0xB071_00CC` is only read.

use crate::soc::{modify, read, write};

const CLK_RADIO: usize = 0xB060_00C0;
const CLK_RADIO_EN: usize = 0xB060_0104;
const AON_RF_CFG: usize = 0xB071_00CC;
const B402: usize = 0xB402_0000;
const B403: usize = 0xB403_0000;
const B404: usize = 0xB404_0000;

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

/// Radio clock off, as the vendor's PHY stop (`0x130125C0`) leaves it.
pub fn clock_off() {
    write(CLK_RADIO_EN, 0);
    write(CLK_RADIO, 0xFF);
}

/// The vendor's early start-up step (`0x3000665E(1, 2)`): `0xB4030050` low nibble 1, bits 13:8 = 2, with all radio
/// clock bits forced on for the access and restored afterwards.
pub fn early_setup() {
    let saved = read(CLK_RADIO);
    modify(CLK_RADIO, |v| v | 0xF000_00FF);
    modify(B403 + 0x50, |v| v & !0xF | 1);
    modify(B403 + 0x50, |v| v & 0xFFFF_C0FF | 2 << 8);
    write(CLK_RADIO, saved);
}

/// The RF set-up of the vendor's `0x3000674C(mode 0, rate, calibrate 1)` up to and including the synthesizer
/// calibration. `rate` is the SmartRF data rate in Mbit/s (2 or 4). The radio clock must be on.
pub fn init_and_calibrate(rate: u32) -> SynthCal {
    write(B403 + 0x130, 0);
    mode0_constants(rate);
    synth_setup();
    synth_calibrate()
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
