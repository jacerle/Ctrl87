//! Persistent settings for the RMK build: RMK's own storage (sequential-storage, every key and Vial setting as an
//! item) on the boot bank's flash partition (`ctrl87_fw::flash`), through the `NorFlash` adapter `Partition`.
//!
//! An unreadable storage (a flash error or an item that does not decode) is kept as it is: RMK starts with the default
//! keymap and saves nothing (firmware/patches/rmk-0.9.0.patch); `keymap reset` erases it.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};

use critical_section::Mutex;
use ctrl87_fw::app::tilt;
use ctrl87_fw::flash::{self, PARTITION_SIZE, SECTOR};
use ctrl87_fw::wdt;
use embassy_futures::yield_now;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use postcard::experimental::max_size::MaxSize;
use rmk::core_traits::Runnable;
use rmk::keymap::KeyMap;
use rmk::storage::Storage;
use rmk::types::action::KeyAction;

use crate::{COL, NUM_LAYER, ROW};

pub type Layers = [[[KeyAction; COL]; ROW]; NUM_LAYER];

/// Set by `erase_all` (the console's `keymap reset`, followed by a reboot): from then on `Partition` refuses every
/// erase and write, so the storage task, which may be in the middle of an operation (it yields between flash
/// commands), cannot write into the erased partition before the reboot.
static LOCKED: AtomicBool = AtomicBool::new(false);

/// Reads between two yields of the storage task (a read from the data cache takes a few microseconds).
const READS_PER_YIELD: u32 = 64;

/// Set by `startup_done`: the other tasks run from now on, so `Partition` yields to them. During RMK's storage set-up
/// and reading nothing else runs, and a yield there only costs time (several hundred of them at every start).
static SHARED: AtomicBool = AtomicBool::new(false);

/// Let the other tasks run, once there are any (`SHARED`). Only called where the XIP window is readable.
async fn let_others_run() {
    if SHARED.load(Ordering::Relaxed) {
        yield_now().await;
    }
}

/// What the console shows.
#[derive(Clone, Copy, Default)]
pub struct Status {
    pub partition: Option<(u32, u32)>,
    /// RMK found the storage unreadable at start-up and kept it: the defaults are in use and nothing is saved.
    pub unreadable: bool,
    /// CRC-32 (zlib) of the keymap's postcard encoding after start-up.
    pub keymap_crc: u32,
    /// Flash operations at start-up (RMK's storage set-up and reading), and how long that took.
    pub startup_erases: u32,
    pub startup_writes: u32,
    pub startup_reads: u32,
    pub startup_ms: u32,
    pub erases: u32,
    pub writes: u32,
    pub reads: u32,
    pub errors: u32,
    pub last_error: Option<flash::Error>,
}

pub static STATUS: Mutex<RefCell<Status>> = Mutex::new(RefCell::new(Status {
    partition: None,
    unreadable: false,
    keymap_crc: 0,
    startup_erases: 0,
    startup_writes: 0,
    startup_reads: 0,
    startup_ms: 0,
    erases: 0,
    writes: 0,
    reads: 0,
    errors: 0,
    last_error: None,
}));

pub fn status() -> Status {
    critical_section::with(|cs| *STATUS.borrow_ref(cs))
}

fn publish(f: impl FnOnce(&mut Status)) {
    critical_section::with(|cs| f(&mut STATUS.borrow_ref_mut(cs)));
}

#[derive(Clone, Copy)]
pub struct Error(pub flash::Error);

impl core::fmt::Debug for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

impl NorFlashError for Error {
    fn kind(&self) -> NorFlashErrorKind {
        match self.0 {
            flash::Error::OutOfBounds => NorFlashErrorKind::OutOfBounds,
            flash::Error::NotAligned => NorFlashErrorKind::NotAligned,
            _ => NorFlashErrorKind::Other,
        }
    }
}

/// The boot bank's storage partition as a `NorFlash` of `PARTITION_SIZE` bytes. Without a known boot bank every
/// operation fails, so RMK keeps the default keymap and saves nothing. The flash commands block (from SRAM) until
/// the flash is ready, so nothing else runs while a sector is erased or a page is programmed; between them (the XIP
/// window is readable then) the adapter yields, so a long operation such as a compaction does not hold up the scan,
/// USB and the radio for its whole length, and it waits while the tilt motor runs, whose end-of-travel stop is
/// checked on every pass. Reads go through the data cache (an invalidated line costs about 7 µs to fetch again).
pub struct Partition {
    base: Option<u32>,
    reads: u32,
}

impl Partition {
    pub fn new() -> Self {
        let range = flash::partition_range();
        if let Some(r) = &range {
            flash::invalidate(r.start, PARTITION_SIZE as usize);
        }
        publish(|s| s.partition = range.as_ref().map(|r| (r.start, r.end)));
        Self { base: range.map(|r| r.start), reads: 0 }
    }

    fn at(&self, offset: u32, len: usize) -> Result<u32, Error> {
        let base = self.base.ok_or(Error(flash::Error::OutOfBounds))?;
        match offset.checked_add(len as u32) {
            Some(end) if end <= PARTITION_SIZE => Ok(base + offset),
            _ => Err(Error(flash::Error::OutOfBounds)),
        }
    }
}

/// Before an erase or a program: wait while the tilt motor runs, and refuse after `erase_all`.
async fn before_write() -> Result<(), Error> {
    while tilt::running() {
        yield_now().await;
    }
    if LOCKED.load(Ordering::Relaxed) { Err(Error(flash::Error::OutOfBounds)) } else { Ok(()) }
}

fn count<T>(result: Result<T, flash::Error>, f: impl FnOnce(&mut Status)) -> Result<T, Error> {
    publish(|s| match &result {
        Ok(_) => f(s),
        Err(e) => {
            s.errors += 1;
            s.last_error = Some(*e);
        }
    });
    result.map_err(Error)
}

impl ErrorType for Partition {
    type Error = Error;
}

impl ReadNorFlash for Partition {
    const READ_SIZE: usize = 1;

    async fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        let at = self.at(offset, bytes.len())?;
        self.reads = self.reads.wrapping_add(1);
        if self.reads % READS_PER_YIELD == 0 {
            let_others_run().await;
        }
        // Every write to the partition goes through `flash::erase_sector`/`program`, so cached lines stay valid.
        count(flash::read_cached(at, bytes), |s| s.reads += 1)
    }

    fn capacity(&self) -> usize {
        PARTITION_SIZE as usize
    }
}

impl NorFlash for Partition {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR as usize;

    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Error> {
        if from % SECTOR != 0 || to % SECTOR != 0 || to < from {
            return Err(Error(flash::Error::NotAligned));
        }
        let at = self.at(from, (to - from) as usize)?;
        for sector in (at..at + (to - from)).step_by(SECTOR as usize) {
            before_write().await?;
            wdt::feed();
            count(flash::erase_sector(sector), |s| s.erases += 1)?;
            let_others_run().await;
        }
        Ok(())
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        if offset as usize % Self::WRITE_SIZE != 0 || bytes.len() % Self::WRITE_SIZE != 0 {
            return Err(Error(flash::Error::NotAligned));
        }
        let at = self.at(offset, bytes.len())?;
        before_write().await?;
        wdt::feed();
        let result = count(flash::program(at, bytes), |s| s.writes += 1);
        let_others_run().await;
        result
    }
}

/// RMK's storage task. Its `run` is polled through `xip::Cold`: the task waits for a message from the Vial handler on
/// almost every pass, and everything it does then (sequential-storage, postcard) runs from XIP.
pub struct Task<'a>(pub &'a mut Storage<Partition, ROW, COL, NUM_LAYER>);

impl Runnable for Task<'_> {
    async fn run(&mut self) -> ! {
        ctrl87_fw::xip::cold(self.0.run()).await
    }
}

/// Note the flash operations of the start-up (RMK's storage set-up, `ms` long), whether RMK found the storage
/// unreadable, and the keymap's CRC; from now on `Partition` yields to the other tasks.
pub fn startup_done(keymap: &KeyMap<'_>, unreadable: bool, ms: u32) {
    let mut crc = !0u32;
    let mut buf = [0u8; KeyAction::POSTCARD_MAX_SIZE];
    for layer in 0..NUM_LAYER {
        for row in 0..ROW {
            for col in 0..COL {
                if let Ok(bytes) = postcard::to_slice(&keymap.action_at_pos(layer, row as u8, col as u8), &mut buf) {
                    crc = crc32_update(crc, bytes);
                }
            }
        }
    }
    publish(|s| {
        s.unreadable = unreadable;
        s.keymap_crc = !crc;
        s.startup_erases = s.erases;
        s.startup_writes = s.writes;
        s.startup_reads = s.reads;
        s.startup_ms = ms;
    });
    SHARED.store(true, Ordering::Relaxed);
}

/// Erase the whole partition (the console's `keymap reset`); RMK sets up a new storage with the defaults at the next
/// start, so the caller reboots. `Partition` refuses to write from here on.
pub fn erase_all() -> Result<(), flash::Error> {
    let range = flash::partition_range().ok_or(flash::Error::OutOfBounds)?;
    LOCKED.store(true, Ordering::Relaxed);
    for sector in range.step_by(SECTOR as usize) {
        wdt::feed();
        flash::erase_sector(sector)?;
    }
    Ok(())
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// CRC-32 as zlib computes it, in two steps: `crc32_update(!0, ..)` and then `!state`.
fn crc32_update(mut state: u32, data: &[u8]) -> u32 {
    for &b in data {
        state = CRC_TABLE[((state ^ b as u32) & 0xFF) as usize] ^ state >> 8;
    }
    state
}
