//! The battery voltage through the SoC's SAR ADC, the way fw 1.13 measures it (docs/hardware.md, "Battery voltage ADC"):
//! the vendor's init (`0x1301AC96`, first call), its self-calibration, and its reading (input 8, three conversions, the
//! first dropped). Only registers the vendor writes for this are written. Every wait is bounded.
//!
//! Also the two charger pins the vendor's main loop reads (pin 2 high = USB/charger power present, pin 25 low = charge
//! full; both inferences from the vendor's use), set up as the vendor's main init sets them up, and the vendor's
//! mV → % table.

use crate::soc::{self, modify, read, write};
use crate::{clock, rt};

/// SAR ADC registers.
const SAR: usize = 0xB030_0000;
/// The SAR ADC's result FIFO.
const FIFO: usize = 0xA800_0000;
/// Analog control bits the vendor switches together with the SAR ADC (hypothesis: analog enables).
const ANA: usize = 0xB500_0000;

/// Slot descriptors: bit 12 enabled, single-ended, input 8 (the battery) or input 6 (the calibration references),
/// second input `0xF`.
const SLOT_BATTERY: u32 = 0x10F8;
const SLOT_CALIBRATION: u32 = 0x10F6;
/// Slot times (ADC clocks, inference) the vendor uses for the two.
const TIME_BATTERY: u32 = 400;
const TIME_CALIBRATION: u32 = 40;
/// Conversions per calibration run.
const CAL_CONVERSIONS: usize = 10;
/// One conversion run must end within this time (µs). Expected: well below 100 µs per conversion at a 12 MHz ADC
/// clock (inference), so a run of 10 takes about 1 ms at most.
const RUN_TIMEOUT_US: u32 = 2000;
/// A FIFO that delivers this many more samples than asked for is taken as stuck.
const EXTRA_SAMPLES: usize = 16;

/// The reference without trim (mV), as the vendor's `0x2000E104`.
const VREF_NOMINAL_MV: u32 = 1800;
/// GPIO inputs read by the vendor's battery code (`0x1302D4BE`–`0x1302D4CE`).
pub const PIN_POWER: usize = 2;
pub const PIN_FULL: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The run did not end within `RUN_TIMEOUT_US`.
    Timeout,
    /// The FIFO kept delivering samples.
    Stuck,
    /// A run delivered a different number of samples (the number delivered).
    Count(u8),
    /// The calibration's two means are not in order (A must be above B); `+0x0C` is left as it was. The vendor would
    /// write a meaningless correction in this case.
    Order,
}

/// The self-calibration's results (`0x1301AF8A`–`0x1301B162`).
#[derive(Clone, Copy, Debug)]
pub struct Calibration {
    /// Means of the two runs on input 6 (rounded like the vendor).
    pub a: u32,
    pub b: u32,
    /// The codes the vendor expects for them: 24/25 and 1/25 of full scale.
    pub hi: u32,
    pub lo: u32,
    /// Gain (Q11, 2048 = 1.0) and offset as written to SAR `+0x0C`.
    pub gain: u32,
    pub offset: i32,
}

/// The ADC after `init`.
#[derive(Clone, Copy, Debug)]
pub struct Adc {
    /// The reference trim from eFuse bytes `0x1D`/`0x1E` (mV); `None` if the read failed (the vendor then uses 0).
    pub trim: Option<i32>,
    pub vref_mv: u32,
    pub calibration: Result<Calibration, Error>,
    /// Time spent in `init` (clock, analog set-up, eFuse, calibration), µs.
    pub init_us: u32,
}

/// One battery reading.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    pub mv: u32,
    /// The three FIFO words as read (the low 12 bits are the code; the first sample is dropped).
    pub samples: [u16; 3],
    /// Time spent, µs.
    pub us: u32,
}

/// The vendor's main init sets up the charger pins as `gpio_mode(2, 2)` (GPIO input, no pull) and `gpio_mode(25, 3)`
/// (GPIO input with pull-up); `0x1302C940`–`0x1302C95C`. Not done here: pad bit 15 and the wake-up interrupt the
/// vendor adds on pin 2. Neither pin is used for anything else by our firmware.
pub fn charge_pins_init() {
    soc::gpio_mode_input(PIN_POWER, false);
    soc::gpio_mode_input(PIN_FULL, true);
}

/// The levels of pin 2 and pin 25 (true = high). Meaningful after `charge_pins_init`.
pub fn charge_pins() -> (bool, bool) {
    let inputs = soc::gpio_inputs();
    (inputs >> PIN_POWER & 1 != 0, inputs >> PIN_FULL & 1 != 0)
}

/// The vendor's first-call set-up of `0x1301AC96`, in its order, then the reference trim and the self-calibration.
/// The interrupt the vendor registers (52) is left alone: it polls, and so do we.
pub fn init() -> Adc {
    let start = rt::mtime();
    clock::sar_clock_on();
    for bit in [0x01, 0x04, 0x10, 0x40] {
        modify(ANA + 0x38, |v| v | bit);
    }
    modify(ANA + 0x40, |v| v & !(1 << 28) | 1 << 28);
    modify(ANA + 0x40, |v| v & !(7 << 24) | 1 << 24);
    modify(ANA + 0x40, |v| v & !0xF0);
    modify(ANA + 0x40, |v| v | 1);
    modify(ANA + 0x44, |v| v & !(1 << 30));
    modify(ANA + 0x44, |v| v & !(1 << 28) | 1 << 28);
    modify(ANA + 0x44, |v| v & !(7 << 24) | 2 << 24);
    modify(ANA + 0x44, |v| v & !0xF0 | 0x30);
    modify(ANA + 0x44, |v| v | 1);
    modify(ANA + 0x3C, |v| v & !(1 << 24) | 1 << 24);
    modify(ANA + 0x3C, |v| v & !(1 << 30) | 1 << 30);
    write(FIFO + 0x0C, 0x20);
    modify(SAR + 0x08, |v| v & !0x10);
    modify(FIFO + 0x04, |v| v & !0x1_0000);
    write(FIFO + 0x204, 0);
    modify(SAR + 0x08, |v| v & !0x1000 | 0x1_0001);
    modify(ANA + 0x44, |v| v & 0xFF00_FFFF | 0x1_0000);

    let trim = read_trim();
    let vref_mv = (VREF_NOMINAL_MV as i32 + trim.unwrap_or(0)) as u32;
    let calibration = calibrate(vref_mv);
    Adc { trim, vref_mv, calibration, init_us: us_since(start) }
}

/// µs since an `mtime`. Times and timeouts here use `mtime`, not `mcycle`: in the emulator `mcycle` follows the host's
/// clock, while `mtime` advances with the instructions.
fn us_since(start: u64) -> u32 {
    ((rt::mtime() - start) * 1_000_000 / rt::mtime_hz() as u64) as u32
}

/// The reference trim: 6-bit sign-magnitude, magnitude = (byte `0x1D` & 7) << 2 | byte `0x1E` >> 6, sign = byte
/// `0x1D` bit 3.
fn read_trim() -> Option<i32> {
    let mut b = [0u8; 2];
    soc::efuse_read(0x1D, &mut b).ok()?;
    let magnitude = ((b[0] & 7) << 2 | b[1] >> 6) as i32;
    Some(if b[0] & 8 != 0 { -magnitude } else { magnitude })
}

/// The four switch registers of the calibration (`+0x240`, `+0x23C`, `+0x244`, `+0x238`, in the vendor's order).
fn calibration_switches(a: u32, b: u32) {
    write(SAR + 0x240, a);
    write(SAR + 0x23C, a);
    write(SAR + 0x244, b);
    write(SAR + 0x238, b);
}

/// Mean of a run's codes, rounded like the vendor ((sum + 5) / 10 for 10 samples).
fn mean(codes: &[u16]) -> u32 {
    let sum: u32 = codes.iter().map(|&c| (c & 0xFFF) as u32).sum();
    (sum + codes.len() as u32 / 2) / codes.len() as u32
}

/// Integer division rounded half away from zero (the vendor rounds its double this way before `__fixdfsi`).
fn div_round(num: i64, den: i64) -> i64 {
    let q = (2 * num.abs() + den) / (2 * den);
    if num < 0 { -q } else { q }
}

/// The self-calibration: two runs of 10 conversions on input 6, against the expected 24/25 and 1/25 of full scale;
/// gain and offset to SAR `+0x0C`. The switches go back to 0 afterwards, also on an error (the vendor leaves them as
/// they are when a run fails).
fn calibrate(vref_mv: u32) -> Result<Calibration, Error> {
    let mut codes = [0u16; CAL_CONVERSIONS];
    calibration_switches(1, 0);
    let a = run(SLOT_CALIBRATION, TIME_CALIBRATION, &mut codes).map(|_| mean(&codes));
    calibration_switches(0, 1);
    let b = a.and_then(|_| run(SLOT_CALIBRATION, TIME_CALIBRATION, &mut codes)).map(|_| mean(&codes));
    calibration_switches(0, 0);
    let (a, b) = (a?, b?);
    // 40950 = 4095 · 10, as the vendor computes it (with the same integer truncations).
    let hi = ((vref_mv * 24 / 25) * 40950 / vref_mv + 5) / 10;
    let lo = ((vref_mv / 25) * 40950 / vref_mv + 5) / 10;
    if a <= b {
        return Err(Error::Order);
    }
    let gain = ((hi - lo) * 0x800 / (a - b)) & 0xFFF;
    if gain == 0 {
        return Err(Error::Order);
    }
    // offset = lo / (gain / 2048) − B.
    let offset = div_round(lo as i64 * 2048 - b as i64 * gain as i64, gain as i64) as i32;
    write(SAR + 0x0C, 0x1000_0000 | gain << 16 | offset as u32 & 0x1FFF);
    Ok(Calibration { a, b, hi, lo, gain, offset })
}

/// One conversion run in mode 0 with one slot (`0x13010AE2`): `out.len()` conversions of `slot`. Returns an error
/// unless exactly that many samples arrive.
fn run(slot: u32, time: u32, out: &mut [u16]) -> Result<(), Error> {
    write(SAR + 0xB4, out.len() as u32);
    write(SAR + 0x70, 0);
    modify(FIFO + 0x04, |v| v & !3);
    for i in 0..8 {
        let (s, t) = if i == 0 { (slot, time.max(4) | 4 << 16) } else { (0, 0x0004_0004) };
        write(SAR + 0x30 + 4 * i, s);
        write(SAR + 0x50 + 4 * i, t);
    }
    write(SAR + 0x14, 0x15);
    write(SAR + 0xB8, 1);
    let mut n = 0;
    let empty = || read(FIFO + 0x14) & 0x100 != 0;
    let start = rt::mtime();
    let ended = loop {
        if !empty() {
            let v = read(FIFO + 0x18) as u16;
            if let Some(o) = out.get_mut(n) {
                *o = v;
            }
            n += 1;
            if n > out.len() + EXTRA_SAMPLES {
                break true;
            }
        } else if read(SAR + 0x14) & 1 != 0 && empty() {
            break true;
        }
        if us_since(start) > RUN_TIMEOUT_US {
            break false;
        }
    };
    write(SAR + 0x14, 5);
    if !ended {
        Err(Error::Timeout)
    } else if n > out.len() + EXTRA_SAMPLES {
        Err(Error::Stuck)
    } else if n != out.len() {
        Err(Error::Count(n as u8))
    } else {
        Ok(())
    }
}

impl Adc {
    /// One battery reading as `0x1301AC96` takes it after the init: `+0x26C` = `+0x270` = 1, three conversions of
    /// input 8, mV = (second + third code) · Vref >> 11.
    pub fn read(&self) -> Result<Reading, Error> {
        let start = rt::mtime();
        write(SAR + 0x26C, 1);
        write(SAR + 0x270, 1);
        let mut samples = [0u16; 3];
        run(SLOT_BATTERY, TIME_BATTERY, &mut samples)?;
        let mv = ((samples[1] & 0xFFF) as u32 + (samples[2] & 0xFFF) as u32) * self.vref_mv >> 11;
        Ok(Reading { mv, samples, us: us_since(start) })
    }
}

/// The vendor's percentage table (`0x13024584`, applied there to a trimmed mean of 10 or 15 readings): per band the
/// lowest mV, the percentage there, and the slope (numerator, denominator) of the rise within the band (0 = flat).
/// The bands are contiguous; below the last one the result is 0.
const BANDS: [(u32, u32, u32, u32); 29] = [
    (3934, 100, 0, 1),
    (3909, 99, 0, 1),
    (3887, 98, 0, 1),
    (3865, 97, 0, 1),
    (3845, 94, 100, 666),
    (3826, 89, 100, 380),
    (3805, 75, 100, 150),
    (3785, 66, 100, 222),
    (3766, 62, 100, 475),
    (3745, 58, 100, 525),
    (3726, 55, 100, 633),
    (3706, 52, 100, 666),
    (3685, 49, 1, 7),
    (3665, 45, 1, 5),
    (3645, 36, 100, 222),
    (3625, 30, 100, 333),
    (3605, 26, 1, 5),
    (3585, 23, 100, 666),
    (3565, 19, 1, 5),
    (3546, 17, 100, 950),
    (3526, 15, 1, 10),
    (3505, 13, 100, 1050),
    (3485, 10, 100, 666),
    (3465, 8, 1, 10),
    (3446, 6, 100, 950),
    (3341, 4, 100, 5250),
    (3275, 3, 0, 1),
    (3195, 2, 0, 1),
    (3115, 1, 0, 1),
];

/// The vendor's percentage for a battery voltage (mV).
pub fn percent(mv: u32) -> u32 {
    BANDS.iter().find(|b| mv >= b.0).map_or(0, |&(lo, base, num, den)| base + (mv - lo) * num / den)
}

/// A typical Li-ion open-circuit curve (mV, %), from 4.20 V = 100 % down to 3.30 V = 0 %, linear between the points.
/// For the display: the vendor's table (`percent`) says 100 % for anything above 3934 mV, and every reading of the
/// battery runs so far was above 4066 mV. `level` stretches it to `FULL_MV`.
const CURVE: [(u32, u32); 21] = [
    (4200, 100),
    (4150, 95),
    (4110, 90),
    (4080, 85),
    (4020, 80),
    (3980, 75),
    (3950, 70),
    (3910, 65),
    (3870, 60),
    (3850, 55),
    (3840, 50),
    (3820, 45),
    (3800, 40),
    (3790, 35),
    (3770, 30),
    (3750, 25),
    (3730, 20),
    (3710, 15),
    (3690, 10),
    (3610, 5),
    (3300, 0),
];

/// What this keyboard reads for a full cell (mV): 4118–4129 just off the charger after four full charges (2026-11-15
/// to 2026-11-17), so 4115 reads 100 %. Whether the charger stops below 4.20 V or the ADC reads low is not known (the
/// scale is not checked against a voltmeter); 0 % stays at 3.30 V, which no run has come near.
const FULL_MV: u32 = 4115;
/// Settled voltage (mV) treated as 100 % after a full charge: in Runs A–C (2026-11-15 to 2026-11-16) the cell reads
/// 4120–4129 mV just off the charger, drops rapidly to 4095 mV by 4 h, and enters its steady-state slope around
/// 4085–4090 mV by 5–6 h. Keeping `FULL_MV` for the voltage stretch and rescaling the percentage so `SETTLED_MV` is
/// 100 % hides the initial post-charge settling drop while leaving the 20 % and 10 % low-battery thresholds within
/// 2–3 mV of before.
const SETTLED_MV: u32 = 4090;

/// `CURVE` stretched linearly so `FULL_MV` is 4.20 V, in tenths of a percent (0–1000).
fn level_tenths(mv: u32) -> u32 {
    let (empty, top) = (CURVE[CURVE.len() - 1].0, CURVE[0].0);
    let mv = empty + mv.saturating_sub(empty) * (top - empty) / (FULL_MV - empty);
    if mv >= top {
        return 1000;
    }
    CURVE.windows(2).find(|w| mv >= w[1].0).map_or(0, |w| {
        let ((hi_mv, hi), (lo_mv, lo)) = (w[0], w[1]);
        lo * 10 + (mv - lo_mv) * (hi - lo) * 10 / (hi_mv - lo_mv)
    })
}

/// The charge (%) for a cell voltage (mV): `CURVE` stretched to `FULL_MV` (the user's choice, 2026-11-17) and
/// rescaled so `SETTLED_MV` reads 100 % (2026-11-26, so post-charge settling stays at 100 %).
pub fn level(mv: u32) -> u32 {
    if mv >= SETTLED_MV {
        return 100;
    }
    (level_tenths(mv) * 100 / level_tenths(SETTLED_MV)).min(100)
}

/// Power down the SAR ADC analog rails and clock before `AON +0x00 = 2` deep sleep (fw 1.13 `0x13028E48`).
pub fn power_down() {
    modify(ANA + 0x38, |v| v & !0x55);
    modify(ANA + 0x40, |v| v & 0xE8FF_FF0F | 0x0100_0001);
    modify(ANA + 0x44, |v| v & 0xA8FF_FF0F | 0x0200_0031);
    modify(ANA + 0x3C, |v| v & 0xBEFF_FFFF);
    soc::clock_off(soc::CLK_SAR);
}
