//! Keymap persistence for the RMK build. RMK's own storage (sequential-storage) does not fit into the SRAM next to
//! RMK, so this module keeps only the keymap: Vial changes are saved as full keymap snapshots in the boot bank's flash
//! partition (`ctrl87_fw::flash`), and at start-up the newest valid snapshot replaces the default keymap.
//!
//! The partition is a ring of 4 KiB sectors. Each sector holds records one after the other from its start; a record
//! never crosses a sector. Record layout (little-endian; the next record starts at the next multiple of 4):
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
//!
//! A new record goes right after the newest one. If it does not fit there, the next sector of the ring is erased and
//! the record goes to its start. An interrupted write leaves a record with a bad CRC, so the previous one stays in
//! effect; the newest record is never in the sector that gets erased.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, Ordering};

use critical_section::Mutex;
use ctrl87_fw::flash::{self, SECTOR};
use ctrl87_fw::rt;
use embassy_futures::yield_now;
use postcard::experimental::max_size::MaxSize;
use rmk::keymap::KeyMap;
use rmk::types::action::KeyAction;
use static_cell::ConstStaticCell;

use crate::{COL, NUM_LAYER, ROW};

pub type Layers = [[[KeyAction; COL]; ROW]; NUM_LAYER];

const MAGIC: u32 = u32::from_le_bytes(*b"C87K");
const FORMAT: u8 = 1;
const HEADER: usize = 20;
const MAX_PAYLOAD: usize = NUM_LAYER * ROW * COL * KeyAction::POSTCARD_MAX_SIZE;
const MAX_RECORD: usize = HEADER + MAX_PAYLOAD;
const _: () = assert!(MAX_RECORD <= SECTOR as usize, "a full keymap snapshot must fit into one sector");

/// The record buffer, in the SRAM the bootloader leaves behind (link.x), next to the console's log ring.
#[unsafe(link_section = ".lowram")]
static BUF: ConstStaticCell<[u8; MAX_RECORD]> = ConstStaticCell::new([0; MAX_RECORD]);

/// How often the keymap is compared with the saved one, and how long it has to stay unchanged before it is saved
/// (Vial sends a layout file as many single-key changes).
const POLL_MS: u64 = 250;
const SETTLE_MS: u64 = 2000;

/// A record found by the scan.
#[derive(Clone, Copy)]
pub struct Record {
    pub sector: u32,
    pub offset: u32,
    pub seq: u32,
    pub len: u16,
    /// Same layout and format as this firmware.
    pub matches: bool,
}

/// What the console shows.
#[derive(Clone, Copy, Default)]
pub struct Status {
    pub partition: Option<(u32, u32)>,
    pub newest: Option<Record>,
    /// Sequence number of the record the keymap was loaded from at start-up.
    pub loaded: Option<u32>,
    pub saves: u32,
    pub last_error: Option<flash::Error>,
}

pub static STATUS: Mutex<RefCell<Status>> = Mutex::new(RefCell::new(Status {
    partition: None,
    newest: None,
    loaded: None,
    saves: 0,
    last_error: None,
}));

/// Console requests to the store task (`REQ_SAVE`, `REQ_RESET`); the task answers with `REQ_DONE` or `REQ_FAILED`.
pub static REQUEST: AtomicU8 = AtomicU8::new(REQ_IDLE);
pub const REQ_IDLE: u8 = 0;
/// Save the keymap now, even if it has not changed.
pub const REQ_SAVE: u8 = 1;
/// Erase the partition.
pub const REQ_RESET: u8 = 2;
pub const REQ_DONE: u8 = 3;
pub const REQ_FAILED: u8 = 4;

fn publish(f: impl FnOnce(&mut Status)) {
    critical_section::with(|cs| f(&mut STATUS.borrow_ref_mut(cs)));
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

fn pad4(n: usize) -> u32 {
    (n as u32 + 3) & !3
}

/// Encode every key action; returns the payload length.
fn encode(action: impl Fn(usize, usize, usize) -> KeyAction, out: &mut [u8]) -> Option<usize> {
    let mut len = 0;
    for layer in 0..NUM_LAYER {
        for row in 0..ROW {
            for col in 0..COL {
                len += postcard::to_slice(&action(layer, row, col), &mut out[len..]).ok()?.len();
            }
        }
    }
    Some(len)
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

pub struct Store {
    /// The partition's first flash offset and its number of sectors; `None` without a known boot bank.
    partition: Option<(u32, u32)>,
    newest: Option<Record>,
    /// Payload CRC of the keymap that is in flash (the newest record, or what was there after a reset).
    saved_crc: Option<u32>,
    buf: &'static mut [u8; MAX_RECORD],
}

impl Store {
    /// Only once: the store takes the record buffer.
    pub fn new() -> Self {
        Self { partition: None, newest: None, saved_crc: None, buf: BUF.take() }
    }

    fn sector_addr(&self, sector: u32) -> u32 {
        self.partition.map_or(0, |(base, _)| base + sector * SECTOR)
    }

    /// Find the newest valid record in the partition.
    pub fn open(&mut self) {
        self.partition = flash::partition_range().map(|r| (r.start, (r.end - r.start) / SECTOR));
        self.newest = None;
        let Some((_, sectors)) = self.partition else { return };
        for sector in 0..sectors {
            let mut offset = 0u32;
            while offset as usize + HEADER <= SECTOR as usize {
                let addr = self.sector_addr(sector) + offset;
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
                let payload = &mut self.buf[..len];
                if flash::read_raw(addr + HEADER as u32, payload).is_ok()
                    && !crc32_update(crc32_update(!0, &h[..16]), payload) == word(16)
                {
                    let seq = word(4);
                    if self.newest.is_none_or(|n| seq > n.seq) {
                        let matches = h[8..12] == [NUM_LAYER as u8, ROW as u8, COL as u8, FORMAT];
                        self.newest = Some(Record { sector, offset, seq, len: len as u16, matches });
                    }
                }
                offset += pad4(HEADER + len);
            }
        }
        let (partition, newest) = (self.partition, self.newest);
        publish(|s| {
            s.partition = partition.map(|(base, n)| (base, base + n * SECTOR));
            s.newest = newest;
        });
    }

    /// Replace `layers` by the newest record, if it matches this firmware's layout and decodes completely.
    pub fn load(&mut self, layers: &mut Layers) -> Option<u32> {
        let r = self.newest.filter(|r| r.matches)?;
        let addr = self.sector_addr(r.sector) + r.offset + HEADER as u32;
        let payload = &mut self.buf[..r.len as usize];
        flash::read_raw(addr, payload).ok()?;
        decode(payload, None)?;
        decode(payload, Some(layers))?;
        self.saved_crc = Some(!crc32_update(!0, payload));
        publish(|s| s.loaded = Some(r.seq));
        Some(r.seq)
    }

    fn is_blank(addr: u32, len: u32) -> bool {
        let mut chunk = [0u8; 64];
        let mut done = 0;
        while done < len {
            let n = (len - done).min(chunk.len() as u32) as usize;
            if flash::read_raw(addr + done, &mut chunk[..n]).is_err() || chunk[..n].iter().any(|&b| b != 0xFF) {
                return false;
            }
            done += n as u32;
        }
        true
    }

    /// Write a record with the payload in `buf[HEADER..HEADER + len]`. Blocks while the flash is busy.
    fn save(&mut self, len: usize, payload_crc: u32) -> Result<(), flash::Error> {
        let (_, sectors) = self.partition.ok_or(flash::Error::OutOfBounds)?;
        let seq = self.newest.map_or(1, |n| n.seq.wrapping_add(1));
        let size = (HEADER + len) as u32;
        let mut h = [0u8; 16];
        h[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        h[4..8].copy_from_slice(&seq.to_le_bytes());
        h[8..12].copy_from_slice(&[NUM_LAYER as u8, ROW as u8, COL as u8, FORMAT]);
        h[12..14].copy_from_slice(&(len as u16).to_le_bytes());
        let crc = !crc32_update(crc32_update(!0, &h), &self.buf[HEADER..HEADER + len]);
        self.buf[..16].copy_from_slice(&h);
        self.buf[16..20].copy_from_slice(&crc.to_le_bytes());

        // After the newest record if it fits into the rest of its sector, else at the start of the next sector.
        let mut place = self.newest.and_then(|n| {
            let offset = n.offset + pad4(HEADER + n.len as usize);
            (offset + size <= SECTOR).then_some((n.sector, offset))
        });
        if let Some((sector, offset)) = place
            && !Self::is_blank(self.sector_addr(sector) + offset, size)
        {
            place = None;
        }
        let (sector, offset) = match place {
            Some(p) => p,
            None => {
                let sector = self.newest.map_or(0, |n| (n.sector + 1) % sectors);
                flash::erase_sector(self.sector_addr(sector))?;
                (sector, 0)
            }
        };
        flash::program(self.sector_addr(sector) + offset, &self.buf[..size as usize])?;
        self.newest = Some(Record { sector, offset, seq, len: len as u16, matches: true });
        self.saved_crc = Some(payload_crc);
        let newest = self.newest;
        publish(|s| {
            s.newest = newest;
            s.saves += 1;
        });
        Ok(())
    }

    fn reset(&mut self) -> Result<(), flash::Error> {
        let (_, sectors) = self.partition.ok_or(flash::Error::OutOfBounds)?;
        for sector in 0..sectors {
            flash::erase_sector(self.sector_addr(sector))?;
        }
        self.newest = None;
        publish(|s| s.newest = None);
        Ok(())
    }

    /// Encode the live keymap into `buf` after the header; returns its length and CRC.
    fn snapshot(&mut self, keymap: &KeyMap<'_>) -> Option<(usize, u32)> {
        let payload = &mut self.buf[HEADER..];
        let len = encode(|layer, row, col| keymap.action_at_pos(layer, row as u8, col as u8), payload)?;
        Some((len, !crc32_update(!0, &payload[..len])))
    }

    /// Save the keymap whenever it has changed and then stayed the same for `SETTLE_MS`; serve console requests.
    pub async fn run(&mut self, keymap: &KeyMap<'_>) -> ! {
        let ms = |n: u64| n * (rt::mtime_hz() / 1000) as u64;
        let mut changed: Option<(u32, u64)> = None;
        let mut last_poll = rt::mtime();
        loop {
            while rt::mtime().wrapping_sub(last_poll) < ms(POLL_MS) {
                yield_now().await;
            }
            last_poll = rt::mtime();
            let snapshot = self.snapshot(keymap);
            let request = REQUEST.load(Ordering::SeqCst);
            if request == REQ_SAVE || request == REQ_RESET {
                let result = match (request, snapshot) {
                    (REQ_SAVE, Some((len, crc))) => self.save(len, crc),
                    (REQ_SAVE, None) => Err(flash::Error::OutOfBounds),
                    // The keymap in RAM stays as it is until the reboot; it counts as saved, so it is not written
                    // back.
                    _ => self.reset().inspect(|_| self.saved_crc = snapshot.map(|(_, crc)| crc)),
                };
                changed = None;
                publish(|s| s.last_error = result.err());
                REQUEST.store(if result.is_ok() { REQ_DONE } else { REQ_FAILED }, Ordering::SeqCst);
                continue;
            }
            let Some((len, crc)) = snapshot else { continue };
            // Nothing loaded at start-up: the keymap the keyboard started with is not written until it changes.
            if self.partition.is_none() || self.saved_crc.is_none() {
                self.saved_crc = Some(crc);
                continue;
            }
            if Some(crc) == self.saved_crc {
                changed = None;
                continue;
            }
            match changed {
                Some((c, since)) if c == crc => {
                    if rt::mtime().wrapping_sub(since) >= ms(SETTLE_MS) {
                        let result = self.save(len, crc);
                        if let Err(e) = result {
                            // Retry after the next change only, so a failing flash is not hammered.
                            self.saved_crc = Some(crc);
                            publish(|s| s.last_error = Some(e));
                        }
                        changed = None;
                    }
                }
                _ => changed = Some((crc, rt::mtime())),
            }
        }
    }
}
