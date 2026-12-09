//! Bank B **Asset Partition** reader (`0x78000`–`0xED000`, max 468 KiB; `docs/asset-partition.md`).

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::app::backlight::crc32_update;
use crate::flash;

pub const BANK_B: u32 = 0x78000;
pub const MAX_SIZE: u32 = 0x75000;
pub const HEADER_LEN: u32 = 64;
pub const MAGIC: [u8; 4] = *b"C87A";
pub const FORMAT_VERSION: u16 = 1;

pub const LIGHTING_TABLES_LEN: u32 = 1756;
pub const KEY_LABELS_COUNT: usize = 96;
pub const KEY_LABEL_LEN: usize = 24;
pub const KEY_LABELS_LEN: u32 = (KEY_LABELS_COUNT * KEY_LABEL_LEN) as u32;

pub const SLOT_TABLE_HEADER_LEN: u32 = 4;
pub const SLOT_DESCRIPTOR_LEN: u32 = 24;

pub const FLAG_MONO_GRADIENT: u8 = 0x01;
pub const FLAG_REACTIVE_SPEED: u8 = 0x02;
const KNOWN_SLOT_FLAGS: u8 = FLAG_MONO_GRADIENT | FLAG_REACTIVE_SPEED;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SlotEncoding {
    Mono = 0,
    Rgb565 = 1,
    Rgb888 = 2,
}

impl SlotEncoding {
    pub const fn frame_bytes(self) -> u32 {
        match self {
            Self::Mono => 24,
            Self::Rgb565 => 384,
            Self::Rgb888 => 576,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Mono),
            1 => Some(Self::Rgb565),
            2 => Some(Self::Rgb888),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
pub struct SlotDescriptor {
    pub encoding: SlotEncoding,
    pub flags: u8,
    pub frame_count: u16,
    pub data_off: u32,
    pub default_delay_ms: u16,
    pub order_len: u16,
    pub delays_off: u32,
    pub order_off: u32,
}

impl SlotDescriptor {
    pub const fn step_count(self) -> u16 {
        if self.order_len > 0 { self.order_len } else { self.frame_count }
    }
}

#[derive(Clone, Copy)]
pub struct Info {
    pub total_len: u32,
    pub lighting_off: u32,
    pub key_labels_off: u32,
    pub display_slots_off: u32,
    pub slot_count: u8,
}

const EMPTY_INFO: Info = Info { total_len: 0, lighting_off: 0, key_labels_off: 0, display_slots_off: 0, slot_count: 0 };

struct InfoCell(UnsafeCell<Info>);
// SAFETY: written once by `init()` while `VALID` is false, read only after `VALID` is set (Release/Acquire).
unsafe impl Sync for InfoCell {}

static INFO: InfoCell = InfoCell(UnsafeCell::new(EMPTY_INFO));
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static VALID: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Error {
    Absent,
    Crc,
    Version,
    Invalid,
}

impl Error {
    pub const fn as_str(self) -> &'static str {
        match self {
            Error::Absent => "absent",
            Error::Crc => "CRC",
            Error::Version => "version",
            Error::Invalid => "invalid",
        }
    }
}

fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn in_bounds(off: u32, len: u32, total: u32) -> bool {
    off >= HEADER_LEN && off.checked_add(len).is_some_and(|e| e <= total)
}

fn check_section(off: u32, len: u32, total: u32, exact: u32) -> Result<u32, Error> {
    if off == 0 && len == 0 {
        return Ok(0);
    }
    if len == 0 || !in_bounds(off, len, total) || (exact != 0 && len != exact) {
        return Err(Error::Invalid);
    }
    Ok(off)
}

fn read_descriptor(off: u32) -> Option<SlotDescriptor> {
    let mut d = [0u8; 24];
    flash::read_raw(BANK_B + off, &mut d).ok()?;
    Some(SlotDescriptor {
        encoding: SlotEncoding::from_u8(d[0])?,
        flags: d[1],
        frame_count: u16_le(&d, 2),
        data_off: u32_le(&d, 4),
        default_delay_ms: u16_le(&d, 8),
        order_len: u16_le(&d, 10),
        delays_off: u32_le(&d, 12),
        order_off: u32_le(&d, 16),
    })
}

fn validate_descriptor(off: u32, total: u32) -> Result<(), Error> {
    let d = read_descriptor(off).ok_or(Error::Invalid)?;
    let data_bytes = (d.frame_count as u32).checked_mul(d.encoding.frame_bytes()).ok_or(Error::Invalid)?;
    if d.flags & !KNOWN_SLOT_FLAGS != 0
        || (d.flags & FLAG_MONO_GRADIENT != 0 && d.encoding != SlotEncoding::Mono)
        || d.frame_count == 0
        || !in_bounds(d.data_off, data_bytes, total)
        || (d.delays_off != 0 && !in_bounds(d.delays_off, (d.step_count() as u32) * 2, total))
    {
        return Err(Error::Invalid);
    }
    if d.order_len == 0 {
        if d.order_off != 0 {
            return Err(Error::Invalid);
        }
    } else {
        if !in_bounds(d.order_off, (d.order_len as u32) * 2, total) {
            return Err(Error::Invalid);
        }
        for i in 0..d.order_len {
            if read_u16_at(d.order_off + (i as u32) * 2).is_none_or(|idx| idx >= d.frame_count) {
                return Err(Error::Invalid);
            }
        }
    }
    Ok(())
}

/// Validate the Bank B Asset Partition once at boot.
#[inline(never)]
pub fn init() -> Result<Info, Error> {
    if INITIALIZED.load(Ordering::Acquire) {
        return info().ok_or(Error::Absent);
    }
    let res = validate_bank_b();
    if let Ok(parsed) = res {
        // SAFETY: `VALID` is false and `init` runs once at boot before readers observe `VALID`.
        unsafe { *INFO.0.get() = parsed };
        VALID.store(true, Ordering::Release);
    }
    INITIALIZED.store(true, Ordering::Release);
    res
}

fn validate_bank_b() -> Result<Info, Error> {
    let mut hdr = [0u8; HEADER_LEN as usize];
    flash::read_raw(BANK_B, &mut hdr).map_err(|_| Error::Invalid)?;
    if hdr[0..4] != MAGIC {
        return Err(Error::Absent);
    }
    if !crc32_update(!0, &hdr[0..60]) != u32_le(&hdr, 60) {
        return Err(Error::Crc);
    }
    if u16_le(&hdr, 4) != FORMAT_VERSION || u16_le(&hdr, 6) != 0 {
        return Err(Error::Version);
    }
    let total_len = u32_le(&hdr, 8);
    if !(HEADER_LEN..=MAX_SIZE).contains(&total_len) {
        return Err(Error::Invalid);
    }

    let mut crc = !0u32;
    let mut buf = [0u8; 256];
    let mut pos = HEADER_LEN;
    while pos < total_len {
        let n = (total_len - pos).min(256) as usize;
        flash::read_raw(BANK_B + pos, &mut buf[..n]).map_err(|_| Error::Invalid)?;
        crc = crc32_update(crc, &buf[..n]);
        pos += n as u32;
    }
    if !crc != u32_le(&hdr, 12) {
        return Err(Error::Crc);
    }

    let lighting_off = check_section(u32_le(&hdr, 16), u32_le(&hdr, 20), total_len, LIGHTING_TABLES_LEN)?;
    let key_labels_off = check_section(u32_le(&hdr, 24), u32_le(&hdr, 28), total_len, KEY_LABELS_LEN)?;
    let slots_off = check_section(u32_le(&hdr, 32), u32_le(&hdr, 36), total_len, 0)?;
    let slots_len = u32_le(&hdr, 36);

    let slot_count = if slots_off == 0 {
        0
    } else {
        let mut th = [0u8; 4];
        flash::read_raw(BANK_B + slots_off, &mut th).map_err(|_| Error::Invalid)?;
        let count = th[0];
        if slots_len != SLOT_TABLE_HEADER_LEN + (count as u32) * SLOT_DESCRIPTOR_LEN {
            return Err(Error::Invalid);
        }
        for i in 0..count {
            validate_descriptor(slots_off + SLOT_TABLE_HEADER_LEN + (i as u32) * SLOT_DESCRIPTOR_LEN, total_len)?;
        }
        count
    };

    Ok(Info { total_len, lighting_off, key_labels_off, display_slots_off: slots_off, slot_count })
}

pub fn info() -> Option<Info> {
    // SAFETY: see `InfoCell`.
    VALID.load(Ordering::Acquire).then(|| unsafe { *INFO.0.get() })
}

pub fn slot_count() -> u8 {
    info().map_or(0, |i| i.slot_count)
}

pub fn read_bytes(partition_off: u32, buf: &mut [u8]) -> Result<(), Error> {
    let info = info().ok_or(Error::Absent)?;
    if !in_bounds(partition_off, buf.len() as u32, info.total_len) {
        return Err(Error::Invalid);
    }
    flash::read_raw(BANK_B + partition_off, buf).map_err(|_| Error::Invalid)
}

pub fn slot_descriptor(slot: u8) -> Option<SlotDescriptor> {
    let info = info()?;
    if slot == 0 || slot > info.slot_count || info.display_slots_off == 0 {
        return None;
    }
    read_descriptor(info.display_slots_off + SLOT_TABLE_HEADER_LEN + ((slot - 1) as u32) * SLOT_DESCRIPTOR_LEN)
}

fn read_u16_at(off: u32) -> Option<u16> {
    let mut raw = [0u8; 2];
    flash::read_raw(BANK_B + off, &mut raw).ok().map(|_| u16::from_le_bytes(raw))
}

pub fn slot_frame_index(desc: &SlotDescriptor, step: u16) -> u16 {
    if desc.order_len == 0 {
        step % desc.frame_count
    } else {
        read_u16_at(desc.order_off + ((step % desc.order_len) as u32) * 2).unwrap_or(0)
    }
}

pub fn slot_step_delay_ms(desc: &SlotDescriptor, step: u16) -> u16 {
    if desc.delays_off == 0 {
        desc.default_delay_ms
    } else {
        read_u16_at(desc.delays_off + ((step % desc.step_count().max(1)) as u32) * 2).unwrap_or(desc.default_delay_ms)
    }
}
