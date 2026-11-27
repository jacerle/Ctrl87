//! Persistent settings for the RMK build: RMK's own storage (sequential-storage, every key and Vial setting as an
//! item) on the boot bank's flash partition (`ctrl87_fw::flash`), through the `NorFlash` adapter `Partition`.
//!
//! M4 0.2 and 0.3 stored only the keymap, as full snapshots in a format of our own (`C87K` records, below). At
//! start-up the newest such record is still read: it becomes the keymap that RMK writes into a new storage. RMK
//! erases the partition when it starts a new storage, so a record is migrated once, and later starts find none.
//!
//! Legacy record layout (little-endian; records follow each other in a 4 KiB sector, 4-byte aligned):
//!
//! | Offset | Size | Field |
//! |---|---|---|
//! | 0 | 4 | magic `C87K` |
//! | 4 | 4 | sequence number: the valid record with the highest one is the newest |
//! | 8 | 4 | layers, rows, columns, format (1) |
//! | 12 | 2 | payload length |
//! | 14 | 2 | 0 |
//! | 16 | 4 | CRC-32 (zlib) of bytes 0–15 and the payload |
//! | 20 | length | postcard encoding of every `KeyAction`, layer by layer, row by row |

use core::cell::RefCell;

use critical_section::Mutex;
use ctrl87_fw::flash::{self, PARTITION_SIZE, SECTOR};
use ctrl87_fw::wdt;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use postcard::experimental::max_size::MaxSize;
use rmk::core_traits::Runnable;
use rmk::keymap::KeyMap;
use rmk::storage::Storage;
use rmk::types::action::KeyAction;
use static_cell::ConstStaticCell;

use crate::{COL, NUM_LAYER, ROW};

pub type Layers = [[[KeyAction; COL]; ROW]; NUM_LAYER];

/// What the console shows.
#[derive(Clone, Copy, Default)]
pub struct Status {
    pub partition: Option<(u32, u32)>,
    /// Sequence number of the legacy record migrated at this start-up.
    pub migrated: Option<u32>,
    /// CRC-32 of the keymap's postcard encoding (the legacy record's payload format) after start-up.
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
    migrated: None,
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
/// the flash is ready, so no other task runs while a sector is erased or a page is programmed. Reads go through the
/// data cache: RMK's uncached map scans all items for every lookup (about 22000 small reads at start-up), and an
/// invalidated line costs about 7 µs to fetch again.
pub struct Partition {
    base: Option<u32>,
}

impl Partition {
    pub fn new() -> Self {
        let range = flash::partition_range();
        if let Some(r) = &range {
            flash::invalidate(r.start, PARTITION_SIZE as usize);
        }
        publish(|s| s.partition = range.as_ref().map(|r| (r.start, r.end)));
        Self { base: range.map(|r| r.start) }
    }

    fn at(&self, offset: u32, len: usize) -> Result<u32, Error> {
        let base = self.base.ok_or(Error(flash::Error::OutOfBounds))?;
        match offset.checked_add(len as u32) {
            Some(end) if end <= PARTITION_SIZE => Ok(base + offset),
            _ => Err(Error(flash::Error::OutOfBounds)),
        }
    }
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
            wdt::feed();
            count(flash::erase_sector(sector), |s| s.erases += 1)?;
        }
        Ok(())
    }

    async fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        if offset as usize % Self::WRITE_SIZE != 0 || bytes.len() % Self::WRITE_SIZE != 0 {
            return Err(Error(flash::Error::NotAligned));
        }
        let at = self.at(offset, bytes.len())?;
        wdt::feed();
        count(flash::program(at, bytes), |s| s.writes += 1)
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

/// Note the flash operations of the start-up (RMK's storage set-up, `ms` long) and the keymap's CRC.
pub fn startup_done(keymap: &KeyMap<'_>, ms: u32) {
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
        s.keymap_crc = !crc;
        s.startup_erases = s.erases;
        s.startup_writes = s.writes;
        s.startup_reads = s.reads;
        s.startup_ms = ms;
    });
}

/// Erase the whole partition (the console's `keymap reset`); RMK sets up a new storage with the defaults at the next
/// start.
pub fn erase_all() -> Result<(), flash::Error> {
    let range = flash::partition_range().ok_or(flash::Error::OutOfBounds)?;
    for sector in range.step_by(SECTOR as usize) {
        wdt::feed();
        flash::erase_sector(sector)?;
    }
    Ok(())
}

const MAGIC: u32 = u32::from_le_bytes(*b"C87K");
const FORMAT: u8 = 1;
const HEADER: usize = 20;
const MAX_PAYLOAD: usize = NUM_LAYER * ROW * COL * KeyAction::POSTCARD_MAX_SIZE;

/// The payload buffer of the legacy reader, in the SRAM the bootloader leaves behind (link.x), next to the console's
/// log ring.
#[unsafe(link_section = ".lowram")]
static BUF: ConstStaticCell<[u8; MAX_PAYLOAD]> = ConstStaticCell::new([0; MAX_PAYLOAD]);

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

/// Decode every key action; with `layers`, also store them (call it without first, to check the whole payload).
fn decode(mut payload: &[u8], mut layers: Option<&mut Layers>) -> Option<()> {
    for layer in 0..NUM_LAYER {
        for row in 0..ROW {
            for col in 0..COL {
                let (action, rest) = postcard::take_from_bytes::<KeyAction>(payload).ok()?;
                if let Some(l) = layers.as_deref_mut() {
                    l[layer][row][col] = action;
                }
                payload = rest;
            }
        }
    }
    payload.is_empty().then_some(())
}

/// Replace `layers` by the newest legacy record in the partition, if it matches this firmware's layout and decodes
/// completely; returns its sequence number. RMK's storage starts every sector with a page marker, never `C87K`.
pub fn load_legacy(layers: &mut Layers) -> Option<u32> {
    let range = flash::partition_range()?;
    let buf = BUF.take();
    let mut newest: Option<(u32, u32, usize)> = None;
    for sector in range.step_by(SECTOR as usize) {
        let mut offset = 0u32;
        while offset as usize + HEADER <= SECTOR as usize {
            let addr = sector + offset;
            let mut h = [0u8; HEADER];
            if flash::read_raw(addr, &mut h).is_err() {
                break;
            }
            let word = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
            // Erased: the free space starts here. Anything else that is not a record ends the sector.
            if word(0) != MAGIC {
                break;
            }
            let len = u16::from_le_bytes([h[12], h[13]]) as usize;
            // A header that was only partly programmed can claim more than any record holds.
            if len > MAX_PAYLOAD || offset as usize + HEADER + len > SECTOR as usize {
                break;
            }
            let payload = &mut buf[..len];
            if h[8..12] == [NUM_LAYER as u8, ROW as u8, COL as u8, FORMAT]
                && flash::read_raw(addr + HEADER as u32, payload).is_ok()
                && !crc32_update(crc32_update(!0, &h[..16]), payload) == word(16)
                && newest.is_none_or(|(seq, _, _)| word(4) > seq)
            {
                newest = Some((word(4), addr + HEADER as u32, len));
            }
            offset += (HEADER + len) as u32 + 3 & !3;
        }
    }
    let (seq, addr, len) = newest?;
    let payload = &mut buf[..len];
    flash::read_raw(addr, payload).ok()?;
    decode(payload, None)?;
    decode(payload, Some(layers))?;
    publish(|s| s.migrated = Some(seq));
    Some(seq)
}
