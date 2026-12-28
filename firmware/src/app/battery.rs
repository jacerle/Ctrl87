//! Battery voltage (`battery`): readings through the SoC's SAR ADC the way fw 1.13 takes them (`ctrl87_fw::battery`),
//! and a history in RAM, so that the drain can be followed with the cable out (no console then) and read back after the
//! replug. RAM survives as long as the battery keeps the SoC running; a reset clears the history.
//!
//! - The ADC is set up at the first reading (the vendor's init and self-calibration, about a millisecond) and stays on,
//!   as in the vendor firmware while it is awake.
//! - The history: an entry every `PERIOD_S` (the first at the first pass of the polling loop), the mean of `READINGS`
//!   readings, with the time since start-up, the power mode, the share of time in `wfi` since the entry before, the USB
//!   state, the key output and the two charger pins. The last `ENTRIES` entries are kept (about 17 hours).
//! - Readings never run while the radio is busy or due within `RADIO_GUARD_US` (`srf::Device::next_deadline`); a due
//!   entry waits for the next pass that is clear of the radio.
//! - The last cell reading without USB power is kept in the battery sector (`flash::battery_sector`, bank A
//!   `0x6E000`), so that a start with USB power has a cell voltage to estimate the charge from (`State::note`; fw 1.13
//!   keeps its percentage in flash for the same reason). An append log of `STORE_SLOTS` records with a CRC-32; the
//!   last valid one counts; the sector is erased when full. Written when USB power comes (the reading before it) and
//!   on battery when the cell has moved `STORE_DELTA_MV` since the stored value, at most every `STORE_PERIOD_S`.

use core::cell::RefCell;
use core::fmt::Write;
use core::sync::atomic::Ordering;

use critical_section::Mutex;
use crate::battery::{self, Adc, Error, Reading};
use crate::console::{self, Line};
#[cfg(feature = "feat-radio")]
use crate::radio;
use crate::{flash, rt};
use embassy_futures::yield_now;

use super::backlight::crc32;
#[cfg(feature = "feat-radio")]
use super::link::{RADIO_ON, with_link};
use super::link::RADIO_OUTPUT;
use super::{SUSPENDED, USB_RESET, power};

/// Seconds between history entries.
const PERIOD_S: u64 = 60;
/// Readings averaged per entry (each three conversions).
const READINGS: u32 = 4;
/// History depth: 1024 entries of 12 bytes (~17 hours) on M3; 16 entries on RMK (enough for the 10-minute rest window,
/// freeing ~12 KiB of SRAM for the BLE stack).
#[cfg(not(feature = "rmk"))]
const ENTRIES: usize = 1024;
#[cfg(feature = "rmk")]
const ENTRIES: usize = 16;
/// Read only when the radio's next deadline is at least this far away (µs). One reading takes well under 1 ms; the
/// first one (with the set-up and the calibration) a few.
const RADIO_GUARD_US: i32 = 5000;
/// `battery` waits at most this long for the radio to be clear (ms), then reads anyway.
const WAIT_MS: u64 = 1000;
/// With USB power, the charger's power-path node is read this long after it came before its lead over the cell is
/// taken (s): a reading at the replug itself can come before the charger starts (`State::note`).
const LEAD_SETTLE_S: u64 = 60;
/// On battery the cell voltage is the highest reading of this window (s) up to now (`State::rest`).
const REST_WINDOW_S: u32 = 600;

const STORE_MAGIC: [u8; 4] = *b"C87B";
/// A record: magic, the cell voltage (mV, u32), four zero bytes, the CRC-32 of the twelve bytes before it.
const STORE_SLOT: u32 = 16;
const STORE_SLOTS: u32 = flash::SECTOR / STORE_SLOT;
/// On battery, store again when the cell is this far from the stored value (mV), at most every `STORE_PERIOD_S`.
const STORE_DELTA_MV: u32 = 10;
const STORE_PERIOD_S: u64 = 1800;
/// Store only with the radio clear for this long (µs): a page program takes a few ms, an erase tens.
const STORE_GUARD_US: i32 = 25_000;

const MODES: [&str; 3] = ["off", "auto", "test"];
const USB_STATES: [&str; 3] = ["none", "active", "suspended"];

#[derive(Clone, Copy)]
struct Entry {
    /// Seconds since start-up (the first pass of the polling loop).
    t: u32,
    /// Mean of the readings that succeeded (0 if none did).
    mv: u16,
    /// Tenths of a percent of the time since the entry before spent in `wfi` (`power.rs`).
    wfi: u16,
    /// Bits 1:0 power mode (`MODES`), bits 3:2 USB state (`USB_STATES`), `F_RADIO`, `F_PIN_POWER`, `F_PIN_FULL`.
    flags: u8,
    /// Readings that succeeded, of `READINGS`.
    ok: u8,
}

const F_RADIO: u8 = 0x10;
const F_PIN_POWER: u8 = 0x20;
const F_PIN_FULL: u8 = 0x40;

/// All zero, so the ring lands in `.bss` and not in the image.
static RING: Mutex<RefCell<[Entry; ENTRIES]>> =
    Mutex::new(RefCell::new([Entry { t: 0, mv: 0, wfi: 0, flags: 0, ok: 0 }; ENTRIES]));

struct State {
    adc: Option<Adc>,
    /// `mtime` of the first pass.
    start: Option<u64>,
    /// `mtime` at which the next entry is due (0: at once).
    next_due: u64,
    /// Entries recorded since start-up or the last `battery history clear`; the ring keeps the last `ENTRIES`.
    count: u32,
    /// `mtime` and the ticks slept in `wfi` at the entry before.
    prev: Option<(u64, u64)>,
    /// Passes that found an entry due but the radio busy.
    deferred: u32,
    /// Duration of the last and the slowest reading (µs).
    last_us: u32,
    max_us: u32,
    failed: u32,
    last_error: Option<Error>,
    /// The last entry had no successful reading (failures are logged once per change).
    failing: bool,
    /// The cell at the last reading without USB power, at rest (`rest`).
    cell_mv: Option<u32>,
    /// `mtime` of the first reading with USB power since the last one without.
    powered_since: Option<u64>,
    /// With USB power: how far the charger's power-path node read above `cell_mv` once settled (`note`).
    charge_lead: Option<u32>,
    /// What the last `note` returned: the cell voltage, measured or estimated.
    cell_now: Option<u32>,
    /// The cell voltage in the battery sector's last valid record.
    stored_mv: Option<u32>,
    /// The battery sector's next free slot (`STORE_SLOTS`: full, erase first); `None` without a battery sector.
    store_slot: Option<u32>,
    /// A cell voltage waiting to be stored (on a pass with the radio clear).
    store_due: Option<u32>,
    /// `mtime` of the last store on battery.
    stored_at: Option<u64>,
    store_error: Option<flash::Error>,
}

static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    adc: None,
    start: None,
    next_due: 0,
    count: 0,
    prev: None,
    deferred: 0,
    last_us: 0,
    max_us: 0,
    failed: 0,
    last_error: None,
    failing: false,
    cell_mv: None,
    powered_since: None,
    charge_lead: None,
    cell_now: None,
    stored_mv: None,
    store_slot: None,
    store_due: None,
    stored_at: None,
    store_error: None,
}));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    critical_section::with(|cs| f(&mut STATE.borrow_ref_mut(cs)))
}

/// The radio is off, has nothing timed, or its next deadline is at least `RADIO_GUARD_US` away.
fn radio_clear() -> bool {
    radio_clear_for(RADIO_GUARD_US)
}

/// The radio is off, has nothing timed, or its next deadline is at least `guard_us` away: work that blocks the polling
/// loop for up to about that long (a reading, a flash write) fits in before it.
pub fn radio_clear_for(guard_us: i32) -> bool {
    #[cfg(feature = "feat-radio")]
    let srf_ok = !RADIO_ON.load(Ordering::Relaxed)
        || with_link(|l| l.device.next_deadline().is_none_or(|t| t.wrapping_sub(radio::timer()) as i32 >= guard_us));
    #[cfg(not(feature = "feat-radio"))]
    let srf_ok = true;
    let ble_ok = super::link::ble_next_deadline_us().is_none_or(|us| us >= guard_us);
    srf_ok && ble_ok
}

fn usb_state() -> u8 {
    if !USB_RESET.load(Ordering::Relaxed) {
        0
    } else if SUSPENDED.load(Ordering::Relaxed) {
        2
    } else {
        1
    }
}

impl State {
    /// The ADC, set up (with the charger pins) on first use.
    fn adc(&mut self) -> Adc {
        *self.adc.get_or_insert_with(|| {
            battery::charge_pins_init();
            battery::init()
        })
    }

    fn read(&mut self, adc: &Adc) -> Result<Reading, Error> {
        let r = adc.read();
        match r {
            Ok(r) => {
                self.last_us = r.us;
                self.max_us = self.max_us.max(r.us);
                #[cfg(feature = "feat-ble")]
                crate::ble_ll::hw::mix_entropy(
                    (r.samples[0] as u32) ^ ((r.samples[1] as u32) << 12) ^ ((r.samples[2] as u32) << 20),
                );
            }
            Err(e) => {
                self.failed = self.failed.wrapping_add(1);
                self.last_error = Some(e);
            }
        }
        r
    }

    /// The mean of `READINGS` readings and how many succeeded.
    fn mean(&mut self, adc: &Adc) -> (u32, u32) {
        let (mut sum, mut ok) = (0, 0);
        for _ in 0..READINGS {
            if let Ok(r) = self.read(adc) {
                sum += r.mv;
                ok += 1;
            }
        }
        (if ok > 0 { sum / ok } else { 0 }, ok)
    }

    /// Follow the cell through a charge; returns the cell voltage, measured or estimated. On battery it is the cell at
    /// rest (`rest`). With USB power the ADC reads the charger's power-path node, not the cell, but while the charger
    /// works the node runs 170–350 mV above the cell's last reading without USB power and rises with the charge
    /// (analysis-log, 2026-11-17). So the first reading `LEAD_SETTLE_S` after USB power came fixes that lead, and
    /// later readings minus the lead estimate the cell; until then the estimate is the cell's last reading. A lead
    /// taken at the replug itself (0.21) read about 90 mV high, near the node's level without charging (2026-11-17
    /// 06:5x: 91 % at the replug, 80 % 30 s later). Inference: the lead falls with the charge current near the end, so
    /// the estimate runs low there, where the charger's "full" pin takes over. After a start with USB power the cell's
    /// last reading is the stored one (`load`), so the estimate starts from it; a cell charged after that reading makes
    /// the estimate run low.
    fn note(&mut self, mv: u32, power: bool, now: u64) -> Option<u32> {
        self.cell_now = if !power {
            let rest = self.rest(mv, now);
            self.cell_mv = Some(rest);
            self.powered_since = None;
            self.charge_lead = None;
            Some(rest)
        } else {
            let since = *self.powered_since.get_or_insert(now);
            if self.charge_lead.is_none() && now - since >= LEAD_SETTLE_S * rt::mtime_hz() as u64 {
                self.charge_lead = self.cell_mv.map(|cell| mv.saturating_sub(cell));
            }
            match self.charge_lead {
                Some(lead) => Some(mv.saturating_sub(lead)),
                None => self.cell_mv,
            }
        };
        self.cell_now
    }

    /// The cell at rest for a reading `mv` on battery at `now`: the highest of it and the history's readings on
    /// battery of the last `REST_WINDOW_S`. A load only pulls the cell down, and the curve (`battery::level`) is for a
    /// cell at rest. Before 0.37 the host's query and Fn+B each showed the latest single reading, and they swung
    /// between 88 and 94 % (about 40 mV) within minutes (2026-11-19; inference: the load of the lighting, the display
    /// and the radio after key presses). Now both show the same charge, which follows the rest voltage whenever the
    /// keyboard was idle in the window; under a load that lasts the whole window it shows the loaded cell.
    #[inline(never)]
    fn rest(&self, mv: u32, now: u64) -> u32 {
        let Some(start) = self.start else { return mv };
        let t = ((now - start) / rt::mtime_hz() as u64) as u32;
        let first = self.count.saturating_sub(ENTRIES as u32);
        critical_section::with(|cs| {
            let ring = RING.borrow_ref(cs);
            (first..self.count)
                .rev()
                .map(|i| ring[i as usize % ENTRIES])
                .take_while(|e| t.saturating_sub(e.t) <= REST_WINDOW_S)
                .filter(|e| e.flags & F_PIN_POWER == 0 && e.ok > 0)
                .fold(mv, |m, e| m.max(u32::from(e.mv)))
        })
    }
}

/// One look at the battery for the display (`screen.rs`).
#[derive(Clone, Copy)]
pub struct Sample {
    /// USB power (pin 2 high).
    pub power: bool,
    /// USB power and the charger reports the cell full (pin 25 low).
    pub full: bool,
    /// The cell voltage (mV): measured without USB power, estimated with it (`State::note`); `None` without an
    /// estimate or if every reading failed.
    pub cell_mv: Option<u32>,
}

impl Sample {
    /// The charge (%) as the display shows it: 100 when the charger reports full; with USB power an estimate, at most
    /// 99; `None` without a cell voltage.
    pub fn percent(&self) -> Option<u32> {
        if self.full {
            return Some(100);
        }
        self.cell_mv.map(|mv| {
            let p = battery::level(mv);
            if self.power { p.min(99) } else { p }
        })
    }
}

/// The charger pins (pin 2 high = USB power, pin 25 low = full), once the first history entry has set them up.
pub fn pins() -> Option<(bool, bool)> {
    with_state(|s| s.adc.is_some()).then(battery::charge_pins)
}

/// The cell voltage (mV) at the last reading (the history's, once a minute, or the gauge's): measured without USB
/// power, estimated with it (`State::note`); `None` before the first, or with USB power since start-up and nothing in
/// the battery sector.
pub fn cell_now() -> Option<u32> {
    with_state(|s| s.cell_now)
}

/// The battery for the host's query (vendor command `0x30`, `main.rs`): the charge (%) as the display shows it and the
/// charger state as fw 1.13 reports it (0 on battery, 1 charging, 2 full), from the last reading; `None` before it.
pub fn status() -> Option<(u8, u8)> {
    let (power, full_pin) = pins()?;
    let sample = Sample { power, full: power && !full_pin, cell_mv: cell_now() };
    let state = if sample.full {
        2
    } else if power {
        1
    } else {
        0
    };
    Some((sample.percent()? as u8, state))
}

/// One mean reading now, if the radio is clear (`None`: try again on a later pass).
pub fn sample() -> Option<Sample> {
    if !radio_clear() {
        return None;
    }
    Some(with_state(|s| {
        let adc = s.adc();
        let (mv, ok) = s.mean(&adc);
        let (power, full_pin) = battery::charge_pins();
        let cell_mv = if ok > 0 { s.note(mv, power, rt::mtime()) } else { None };
        Sample { power, full: power && !full_pin, cell_mv }
    }))
}

/// Called on every pass of the polling loop, after the other tasks: store a cell reading that is waiting for it, and
/// record a history entry when one is due; both only when the radio is clear.
pub fn poll() {
    if with_state(|s| s.store_due.is_some()) && radio_clear_for(STORE_GUARD_US) {
        store();
    }
    let now = rt::mtime();
    let due = with_state(|s| {
        s.start.get_or_insert(now);
        now >= s.next_due
    });
    if !due {
        return;
    }
    if !radio_clear() {
        with_state(|s| s.deferred = s.deferred.wrapping_add(1));
        return;
    }
    let (mode, slept) = power::snapshot();
    let mut flags = mode | usb_state() << 2;
    if RADIO_OUTPUT.load(Ordering::Relaxed) {
        flags |= F_RADIO;
    }
    let mut log = None;
    with_state(|s| {
        let first = s.count == 0;
        let adc = s.adc();
        let (mv, ok) = s.mean(&adc);
        let (power_pin, full_pin) = battery::charge_pins();
        flags |= if power_pin { F_PIN_POWER } else { 0 } | if full_pin { F_PIN_FULL } else { 0 };
        if ok > 0 {
            s.note(mv, power_pin, now);
            s.plan_store(power_pin, now);
        }
        let start = s.start.unwrap_or(now);
        let (t0, slept0) = s.prev.unwrap_or((start, slept));
        let wfi = ((slept - slept0) * 1000 / (now - t0).max(1)) as u16;
        let entry = Entry { t: ((now - start) / rt::mtime_hz() as u64) as u32, mv: mv as u16, wfi, flags, ok: ok as u8 };
        critical_section::with(|cs| RING.borrow_ref_mut(cs)[s.count as usize % ENTRIES] = entry);
        s.count = s.count.wrapping_add(1);
        s.prev = Some((now, slept));
        let period = PERIOD_S * rt::mtime_hz() as u64;
        s.next_due = if s.next_due == 0 || s.next_due + period <= now { now + period } else { s.next_due + period };
        let mut l = Line::new();
        if first {
            let _ = write!(l, "battery: {mv} mV ({ok} of {READINGS} readings), history started; ");
            write_adc(&mut l, &adc);
            let _ = write!(l, "; one reading {} us", s.last_us);
            log = Some(l);
        } else if (ok == 0) != s.failing {
            let _ = match s.last_error {
                Some(e) if ok == 0 => write!(l, "battery: readings failed ({e:?})"),
                _ => write!(l, "battery: readings work again, {mv} mV"),
            };
            log = Some(l);
        }
        s.failing = ok == 0;
    });
    if let Some(l) = log {
        console::log_line(&l);
    }
}

impl State {
    /// Decide whether the cell's last reading without USB power should go to the battery sector (`store`). With USB
    /// power the reading does not change, so it is stored once (the display's sample may see the replug first, so
    /// this does not wait for the transition). After a failed store, the next try waits `STORE_PERIOD_S`.
    #[inline(never)]
    fn plan_store(&mut self, power: bool, now: u64) {
        let Some(cell) = self.cell_mv else { return };
        let period_over = self.stored_at.is_none_or(|t| now - t >= STORE_PERIOD_S * rt::mtime_hz() as u64);
        let due = if power {
            self.stored_mv != Some(cell) && (self.store_error.is_none() || period_over)
        } else {
            self.stored_mv.is_none_or(|v| v.abs_diff(cell) >= STORE_DELTA_MV) && period_over
        };
        if due {
            self.store_due = Some(cell);
        }
    }
}

fn record_mv(r: &[u8; STORE_SLOT as usize]) -> Option<u32> {
    let crc = u32::from_le_bytes([r[12], r[13], r[14], r[15]]);
    (r[..4] == STORE_MAGIC && crc32(&r[..12]) == crc).then(|| u32::from_le_bytes([r[4], r[5], r[6], r[7]]))
}

/// At start-up: the battery sector's last valid record as the cell's last reading, and where the next record goes.
#[inline(never)]
pub fn load() {
    let Some(sector) = flash::battery_sector() else {
        console::log(b"battery: no battery sector (unknown boot bank): no stored cell reading\r\n");
        return;
    };
    let mut buf = [0u8; STORE_SLOT as usize];
    let (mut used, mut found) = (0, None);
    for slot in 0..STORE_SLOTS {
        if flash::read_raw(sector + slot * STORE_SLOT, &mut buf).is_err() || buf[..4] == [0xFF; 4] {
            break;
        }
        used = slot + 1;
        found = record_mv(&buf).or(found);
    }
    with_state(|s| {
        s.store_slot = Some(used);
        s.stored_mv = found;
        s.cell_mv = found;
    });
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = match found {
            Some(mv) => {
                write!(l, "battery: stored cell reading {mv} mV ({used} of {STORE_SLOTS} slots used, {sector:#x})")
            }
            None => write!(l, "battery: no stored cell reading ({used} of {STORE_SLOTS} slots used, {sector:#x})"),
        };
        console::log_line(&l);
    }
}

/// Write the waiting cell reading as the next record (erasing the sector first when it is full). Runs from XIP
/// (`link/m3/xip-sections.x`); the flash commands it calls are in SRAM.
#[inline(never)]
fn store() {
    let Some((mv, slot)) = with_state(|s| s.store_due.take().zip(s.store_slot)) else { return };
    let Some(sector) = flash::battery_sector() else { return };
    let mut r = [0u8; STORE_SLOT as usize];
    r[..4].copy_from_slice(&STORE_MAGIC);
    r[4..8].copy_from_slice(&mv.to_le_bytes());
    let crc = crc32(&r[..12]);
    r[12..].copy_from_slice(&crc.to_le_bytes());
    let erase = slot >= STORE_SLOTS;
    let slot = if erase { 0 } else { slot };
    let result = if erase { flash::erase_sector(sector) } else { Ok(()) }
        .and_then(|()| flash::program(sector + slot * STORE_SLOT, &r));
    let now = rt::mtime();
    with_state(|s| match result {
        Ok(()) => {
            s.stored_mv = Some(mv);
            s.stored_at = Some(now);
            s.store_slot = Some(slot + 1);
            s.store_error = None;
        }
        Err(e) => {
            // Start over on a freshly erased sector at the next try.
            s.store_error = Some(e);
            s.stored_at = Some(now);
            s.store_slot = Some(STORE_SLOTS);
        }
    });
    #[cfg(feature = "diag-logs")]
    {
        let mut l = Line::new();
        let _ = match result {
            Ok(()) => write!(
                l,
                "battery: cell reading {mv} mV stored (record {} of {STORE_SLOTS}{})",
                slot + 1,
                if erase { ", sector erased first" } else { "" }
            ),
            Err(e) => write!(l, "battery: storing the cell reading failed ({e})"),
        };
        console::log_line(&l);
    }
}

/// Reference, trim, calibration and set-up time.
fn write_adc(l: &mut Line, adc: &Adc) {
    let _ = match adc.trim {
        Some(t) => write!(l, "vref {} mV (eFuse trim {t:+})", adc.vref_mv),
        None => write!(l, "vref {} mV (eFuse read failed: trim 0)", adc.vref_mv),
    };
    let _ = match adc.calibration {
        Ok(c) => write!(
            l,
            ", calibration gain {}/2048 offset {} (means {} and {}, expected {} and {})",
            c.gain, c.offset, c.a, c.b, c.hi, c.lo
        ),
        Err(e) => write!(l, ", calibration failed ({e:?}): +0x0C left as it was"),
    };
    let _ = write!(l, ", set-up {} us", adc.init_us);
}

/// `battery`: one reading now, the ADC's state, the charger pins and the history's state.
async fn reading() {
    let until = rt::mtime() + WAIT_MS * rt::mtime_hz() as u64 / 1000;
    while !radio_clear() && rt::mtime() < until {
        yield_now().await;
    }
    let clear = radio_clear();
    let (adc, r, (power_pin, full_pin)) = with_state(|s| {
        let adc = s.adc();
        let r = s.read(&adc);
        (adc, r, battery::charge_pins())
    });
    let mut l = Line::new();
    let _ = match r {
        Ok(r) => write!(
            l,
            "battery: {} mV, {} % (vendor table, this reading alone); codes {:#06x} {:#06x} {:#06x} (the first is \
             dropped); {} us",
            r.mv,
            battery::percent(r.mv),
            r.samples[0],
            r.samples[1],
            r.samples[2],
            r.us
        ),
        Err(e) => write!(l, "battery: reading failed ({e:?})"),
    };
    if !clear {
        let _ = write!(l, " (the radio was busy for {WAIT_MS} ms; read anyway)");
    }
    console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "adc: ");
    write_adc(&mut l, &adc);
    console::out_line(&l).await;
    outln!(
        "pins: 2 = {} (high: USB/charger power), 25 = {} (low: charge full); meanings inferred from fw 1.13",
        power_pin as u8,
        full_pin as u8
    );
    let s = with_state(|s| (s.count, s.next_due, s.deferred, s.last_us, s.max_us, s.failed, s.last_error));
    let (count, next_due, deferred, last, max, failed, last_error) = s;
    let next = next_due.saturating_sub(rt::mtime()) / rt::mtime_hz() as u64;
    let mut l = Line::new();
    let _ = write!(
        l,
        "history: {count} entries (every {PERIOD_S} s, the last {ENTRIES} kept), next in {next} s; deferred for the \
         radio {deferred} times; one reading last {} us, max {} us; failed readings {failed}",
        last,
        max
    );
    if let Some(e) = last_error {
        let _ = write!(l, " (last: {e:?})");
    }
    console::out_line(&l).await;
    let (stored, slot, due, error) = with_state(|s| (s.stored_mv, s.store_slot, s.store_due, s.store_error));
    let mut l = Line::new();
    let _ = match (stored, slot) {
        (_, None) => write!(l, "stored: no battery sector"),
        (Some(mv), Some(n)) => write!(l, "stored: cell {mv} mV ({n} of {STORE_SLOTS} slots used)"),
        (None, Some(n)) => write!(l, "stored: nothing ({n} of {STORE_SLOTS} slots used)"),
    };
    if let Some(mv) = due {
        let _ = write!(l, "; {mv} mV waiting");
    }
    if let Some(e) = error {
        let _ = write!(l, "; last store failed ({e})");
    }
    console::out_line(&l).await;
}

/// `battery history`: one line per entry, oldest first.
async fn history() {
    let count = with_state(|s| s.count);
    let first = count.saturating_sub(ENTRIES as u32);
    outln!(
        "battery history: {} entries, oldest first; t = s since start-up, wfi = time in wfi since the entry before, \
         pins 2/25, ok = readings of {READINGS}",
        count - first
    );
    for i in first..count {
        let e = critical_section::with(|cs| RING.borrow_ref(cs)[i as usize % ENTRIES]);
        outln!(
            "{i:5} {:6} s {:5} mV  wfi {:3}.{} %  {:4}  usb {:9}  out {:5}  pins {}{}  ok {}",
            e.t,
            e.mv,
            e.wfi / 10,
            e.wfi % 10,
            MODES[(e.flags & 3).min(2) as usize],
            USB_STATES[(e.flags >> 2 & 3).min(2) as usize],
            if e.flags & F_RADIO != 0 { "radio" } else { "usb" },
            (e.flags & F_PIN_POWER != 0) as u8,
            (e.flags & F_PIN_FULL != 0) as u8,
            e.ok
        );
    }
    outln!("battery history: end");
}

/// Compact `battery` status for `ctrl87-rmk` (omits the 1024-entry history dumper to save flash).
pub async fn command_rmk() {
    let mv = with_state(|s| s.cell_now).unwrap_or(0);
    let (pct, state) = status().unwrap_or((0, 0));
    let state_s = match state {
        1 => "charging",
        2 => "full",
        _ => "discharging",
    };
    outln!("battery: {mv} mV, {pct}%, {state_s}");
}

/// `battery [history [clear]]`.
pub async fn command(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match (words.next(), words.next(), words.next()) {
        (None, _, _) => reading().await,
        (Some("history"), None, _) => history().await,
        (Some("history"), Some("clear"), None) => {
            with_state(|s| {
                s.count = 0;
                s.prev = None;
            });
            outln!("battery history cleared");
        }
        _ => outln!("usage: battery [history [clear]]"),
    }
}
