//! The SPI NOR flash, through the SoC's DesignWare DWC_ssi controller at `0xA1000000` (docs/hardware.md, "SPI flash
//! controller").
//!
//! - **Reads** go through the memory-mapped XIP window at `0x13000000`, which the bootloader set up (quad I/O read).
//!   The window is cached, so the lines are invalidated first (`th.dcache.ipa`), like the vendor's `0x1300E40E`.
//! - **Commands** (status, write enable, erase, page program) are sent through the controller's data register, like
//!   the bootloader and the vendor's `gx_nor` driver do. The registers that differ from the XIP set-up are saved and
//!   restored around every command, so the XIP window keeps working. Commands that send more than their opcode hold
//!   the chip select low in software (`0xA1001080` = 2), as the vendor's page program does, so a FIFO underrun cannot
//!   end the transaction early.
//! - **Writes are limited to the boot bank's last 40 KiB**: the storage partition, its last 32 KiB (bank A
//!   `0x70000`–`0x78000`, bank B `0xE6000`–`0xEE000`; RMK's storage), the settings sector, the 4 KiB before it
//!   (`0x6F000`, `0xE5000`; M3's backlight), and the battery sector, the 4 KiB before that (`0x6E000`, `0xE4000`; M3's
//!   last cell reading). All of it is erased in the vendor layout. The bootloader, `BENV`, the other bank and the
//!   vendor's settings (`0xEE000`+) cannot be erased or programmed through this module.
//!   Every erase and program is read back and compared.
//!
//! **Code placement:** while a command reconfigures the controller, and while the flash is busy with an erase or a
//! program, the XIP window cannot be read. So `command_read`, `command_write`, `erase_sector` and `program`, and
//! everything they call, must run from SRAM, and they wait for the flash by busy-polling instead of yielding to other
//! tasks (which may run from XIP). `tools/check-xip.py` checks this in every build. The keyboard does not scan while
//! the flash is busy: about 1–3 ms per page program, longer for a sector erase.
//!
//! **Back to XIP:** on M4 0.10 the console's `flash` faulted on the first instruction fetch from XIP after a
//! `command_read` returned (docs/analysis-log.md, 2026-11-27 22:47): the fetch of the line right after the call's line.
//! The cause is not known: on M4 0.11 a return into a cold line did not fault, with or without the measures below
//! (2026-11-27 23:13). As a mitigation every command ends with `resync_xip`, selectable for tests (`flash resync N`,
//! RAM only): bit 0 reads the window's first word from SRAM (a fresh XIP transfer at an address no code uses), bit 1
//! invalidates the instruction cache (drops any line filled while the controller was out of XIP mode). The cost: a
//! few microseconds per command, and the XIP code after it is fetched again.

use core::fmt::Write;
use core::ops::Range;
use core::sync::atomic::{AtomicU8, Ordering};

use crate::console::Line;
use crate::rt;
use crate::soc::{read, wait_until, write};

const SSI: usize = 0xA100_0000;
const CTRLR0: usize = SSI;
const CTRLR1: usize = SSI + 0x04;
const SSIENR: usize = SSI + 0x08;
const SER: usize = SSI + 0x10;
const BAUDR: usize = SSI + 0x14;
const TXFTLR: usize = SSI + 0x18;
const SR: usize = SSI + 0x28;
const DMACR: usize = SSI + 0x4C;
const DR: usize = SSI + 0x60;
const RX_SAMPLE_DLY: usize = SSI + 0xF0;
const SPI_CTRLR0: usize = SSI + 0xF4;
const XIP_INCR_INST: usize = SSI + 0x100;
const XIP_CTRL: usize = SSI + 0x108;
const XIP_SER: usize = SSI + 0x10C;
/// Chip-select control, two bits per chip select: 1 = driven by the controller (XIP and short commands), 2 = held low,
/// 3 = held high (vendor `0x3000325E` and `0x300031FC`).
const CS_CTRL: usize = SSI + 0x1080;

const SR_BUSY: u32 = 1 << 0;
const SR_TFNF: u32 = 1 << 1;
const SR_TFE: u32 = 1 << 2;
const SR_RFNE: u32 = 1 << 3;

/// 8-bit frames; transfer mode in bits 11:10 (1 = transmit only, 3 = EEPROM read), as the bootloader writes them.
const CTRLR0_TX: u32 = 0x407;
const CTRLR0_EEPROM: u32 = 0xC07;

const CS_LOW: u32 = 2;
const CS_HIGH: u32 = 3;

const XIP_BASE: usize = 0x1300_0000;
/// The vendor layout fills 1 MiB (the settings end at `0xFE000`); the chip may be larger.
pub const FLASH_SIZE: u32 = 0x10_0000;
pub const SECTOR: u32 = 0x1000;
const PAGE: u32 = 0x100;
const CACHE_LINE: usize = 32;

/// The copied `ABIN` header's word `0x38`: the bootloader stores the flash offset of the bank it booted there.
const HEADER_BANK_OFFSET: usize = 0x2000_2038;
/// Bank A and bank B as the CTRL87's `BENV` lists them; both are `0x76000` bytes long (bank B ends where the vendor
/// settings start, `0xEE000`).
const BANK_SIZE: u32 = 0x76000;
pub const PARTITION_SIZE: u32 = 0x8000;

const OP_PAGE_PROGRAM: u8 = 0x02;
const OP_WRITE_DISABLE: u8 = 0x04;
const OP_READ_STATUS_1: u8 = 0x05;
const OP_WRITE_ENABLE: u8 = 0x06;
const OP_READ_STATUS_3: u8 = 0x15;
const OP_SECTOR_ERASE: u8 = 0x20;
const OP_READ_STATUS_2: u8 = 0x35;
const OP_READ_JEDEC_ID: u8 = 0x9F;

const STATUS_WIP: u8 = 1 << 0;
const STATUS_WEL: u8 = 1 << 1;

/// Typical SPI NOR worst cases are 3 ms per page and 400 ms per 4 KiB sector; allow margin.
const PROGRAM_TIMEOUT_US: u64 = 20_000;
const ERASE_TIMEOUT_US: u64 = 2_000_000;
const SETTLE_TIMEOUT_US: u64 = 10_000_000;
/// One command's FIFO waits, in microseconds (a 260-byte page program at 12 MHz takes about 175 µs).
const STEP_TIMEOUT_US: u32 = 5_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The controller or the flash did not finish in time.
    Timeout,
    /// Write enable did not set the latch (the command did not reach the flash, or it is protected).
    WriteEnable,
    /// The read-back differs from what was written (or the erased sector is not all `0xFF`).
    Verify,
    /// Outside the partition, or no partition (unknown boot bank).
    OutOfBounds,
    NotAligned,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Timeout => "timeout",
            Error::WriteEnable => "write enable not latched",
            Error::Verify => "read-back differs",
            Error::OutOfBounds => "outside the partition",
            Error::NotAligned => "not aligned",
        })
    }
}

/// The flash offset of the bank this firmware was booted from, if it is one of the two known banks.
pub fn boot_bank() -> Option<u32> {
    match read(HEADER_BANK_OFFSET) {
        0x2000 => Some(0x2000),
        0x78000 => Some(0x78000),
        _ => None,
    }
}

/// The storage partition: the last `PARTITION_SIZE` bytes of the boot bank.
pub fn partition_range() -> Option<Range<u32>> {
    boot_bank().map(|bank| bank + BANK_SIZE - PARTITION_SIZE..bank + BANK_SIZE)
}

/// The settings sector: the `SECTOR` bytes just before the storage partition, outside RMK's storage (M3's backlight).
pub fn settings_sector() -> Option<u32> {
    partition_range().map(|p| p.start - SECTOR)
}

/// The battery sector: the `SECTOR` bytes just before the settings sector (M3's last cell reading).
pub fn battery_sector() -> Option<u32> {
    settings_sector().map(|s| s - SECTOR)
}

#[unsafe(link_section = ".sram.rodata.flash")]
static SAVED_REGS: [usize; 7] = [CTRLR0, CTRLR1, SER, TXFTLR, DMACR, SPI_CTRLR0, CS_CTRL];

/// What `resync_xip` does after every command (bits, see the module documentation); both by default.
static RESYNC: AtomicU8 = AtomicU8::new(3);

/// Run one command with the controller in manual mode, then put back the XIP set-up. Inlined into its callers, which
/// stay in SRAM.
fn with_controller<T>(f: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    critical_section::with(|_| {
        if !wait_until(STEP_TIMEOUT_US, || read(SR) & SR_BUSY == 0) {
            return Err(Error::Timeout);
        }
        let enabled = read(SSIENR);
        let saved = SAVED_REGS.map(read);
        write(SSIENR, 0);
        let result = f();
        write(SSIENR, 0);
        for (&reg, &value) in SAVED_REGS.iter().zip(&saved) {
            write(reg, value);
        }
        write(SSIENR, enabled);
        resync_xip();
        result
    })
}

/// After a command, before the caller (possibly in XIP) fetches again: start the XIP side afresh (module
/// documentation). Inlined into `with_controller`, so it runs from SRAM.
#[inline(always)]
fn resync_xip() {
    let mode = RESYNC.load(Ordering::Relaxed);
    if mode & 1 != 0 {
        wait_until(STEP_TIMEOUT_US, || read(SR) & SR_BUSY == 0);
        // SAFETY: `th.dcache.ipa` on the window's first line (never dirty: nothing writes the window), then a read of
        // its first word, which misses the data cache and so goes to the controller.
        unsafe {
            core::arch::asm!("fence", ".insn r 0x0b, 0, 1, x0, {0}, x10", "fence", in(reg) XIP_BASE);
            core::hint::black_box((XIP_BASE as *const u32).read_volatile());
        }
    }
    if mode & 2 != 0 {
        icache_invalidate();
    }
}

/// `th.icache.iall`, framed by fences like the vendor's reset code.
#[inline(always)]
fn icache_invalidate() {
    // SAFETY: invalidating the instruction cache only costs refetches.
    unsafe { core::arch::asm!("fence", "fence", ".word 0x0100000b", "fence", "fence", "fence.i") };
}

/// Change the controller's input clock (clock ID 6) through `switch`, with the controller disabled, then set its receive
/// sample delay for the new rate `mhz`, as the vendor's `0x30003430`/`0x3000585C` (and `0x300034A0` at run time) do.
/// The delay is about 11.8 ns, counted in half periods of the input clock: ⌊mhz · 4 / 170 + 0.5⌋ (the vendor's floats
/// 4.0, 1e6, 170.0, 0.5), written as whole periods in bits 7:0 and the odd half period in bit 16 (`0x30002FF2`): at
/// 160 MHz 4 half periods, so 2. (The bootloader leaves 1, one whole period of its 24 MHz.) `BAUDR` stays 2 (the
/// bootloader's, and the vendor's for this part), so SCLK = `mhz` / 2. Nothing may read the XIP window until this
/// returns, so it runs from SRAM, as `switch` must.
#[inline(never)]
#[unsafe(link_section = ".sram.text.flash")]
pub fn set_input_clock(mhz: u32, switch: impl FnOnce()) -> Result<u32, Error> {
    let half = (mhz * 4 + 85) / 170;
    let delay = (half & 1) << 16 | half >> 1;
    critical_section::with(|_| {
        if !wait_until(STEP_TIMEOUT_US, || read(SR) & SR_BUSY == 0) {
            return Err(Error::Timeout);
        }
        let enabled = read(SSIENR);
        write(SSIENR, 0);
        switch();
        write(RX_SAMPLE_DLY, delay);
        write(SSIENR, enabled);
        Ok(delay)
    })
}

/// Send an opcode and read `rx.len()` bytes (at most 8, so they fit into the receive FIFO), like the bootloader's
/// `0x10000044`: EEPROM-read mode, chip select driven by the controller.
#[inline(never)]
#[unsafe(link_section = ".sram.text.flash")]
fn command_read(op: u8, rx: &mut [u8]) -> Result<(), Error> {
    assert!(!rx.is_empty() && rx.len() <= 8);
    with_controller(|| {
        write(DMACR, 0);
        write(CTRLR0, CTRLR0_EEPROM);
        write(CTRLR1, rx.len() as u32 - 1);
        write(SER, 1);
        write(TXFTLR, 0);
        write(SPI_CTRLR0, 0);
        write(SSIENR, 1);
        write(DR, op as u32);
        for b in rx.iter_mut() {
            if !wait_until(STEP_TIMEOUT_US, || read(SR) & SR_RFNE != 0) {
                return Err(Error::Timeout);
            }
            *b = read(DR) as u8;
        }
        if wait_until(STEP_TIMEOUT_US, || read(SR) & SR_BUSY == 0) { Ok(()) } else { Err(Error::Timeout) }
    })
}

/// Send `op`, then the 24-bit `addr` if given, then `data`, transmit only, with the chip select held low for the
/// whole command. The opcode and address come by value and `data` must be in SRAM (`program` stages it on its stack):
/// once the controller has left XIP mode, nothing here may load from the XIP window, and a caller in XIP would pass
/// constant bytes or slice descriptors from `.rodata` there.
#[inline(never)]
#[unsafe(link_section = ".sram.text.flash")]
fn command_write(op: u8, addr: Option<u32>, data: &[u8]) -> Result<(), Error> {
    with_controller(|| {
        write(CS_CTRL, CS_LOW);
        write(DMACR, 0);
        write(CTRLR0, CTRLR0_TX);
        write(CTRLR1, 0);
        write(SER, 1);
        write(TXFTLR, 0);
        write(SPI_CTRLR0, 0);
        write(SSIENR, 1);
        let send = |b: u8| {
            let ready = wait_until(STEP_TIMEOUT_US, || read(SR) & SR_TFNF != 0);
            if ready {
                write(DR, b as u32);
            }
            ready
        };
        let mut ok = send(op);
        if let Some(a) = addr {
            ok = ok && send((a >> 16) as u8) && send((a >> 8) as u8) && send(a as u8);
        }
        for &b in data {
            ok = ok && send(b);
        }
        // Empty FIFO first, then not busy: the last frame has left the shift register.
        ok = ok
            && wait_until(STEP_TIMEOUT_US, || read(SR) & SR_TFE != 0)
            && wait_until(STEP_TIMEOUT_US, || read(SR) & SR_BUSY == 0);
        write(CS_CTRL, CS_HIGH);
        if ok { Ok(()) } else { Err(Error::Timeout) }
    })
}

fn read_status(op: u8) -> Result<u8, Error> {
    let mut b = [0u8];
    command_read(op, &mut b)?;
    Ok(b[0])
}

pub fn jedec_id() -> Result<[u8; 3], Error> {
    let mut id = [0u8; 3];
    command_read(OP_READ_JEDEC_ID, &mut id)?;
    Ok(id)
}

/// Write enable, checked through the status register. Status-register writes (`0x01`, non-volatile protection and QE
/// bits) are never sent by this module.
fn write_enable() -> Result<(), Error> {
    command_write(OP_WRITE_ENABLE, None, &[])?;
    if read_status(OP_READ_STATUS_1)? & STATUS_WEL == 0 {
        return Err(Error::WriteEnable);
    }
    Ok(())
}

/// Poll the status register until the flash is no longer busy. No yield: other tasks may run from XIP.
fn wait_ready(timeout_us: u64) -> Result<(), Error> {
    let start = rt::mtime();
    let ticks = timeout_us * (rt::mtime_hz() / 1_000_000) as u64;
    loop {
        if read_status(OP_READ_STATUS_1)? & STATUS_WIP == 0 {
            return Ok(());
        }
        if rt::mtime().wrapping_sub(start) > ticks {
            return Err(Error::Timeout);
        }
    }
}

pub(crate) fn invalidate_xip(offset: u32, len: usize) {
    let start = (XIP_BASE + offset as usize) & !(CACHE_LINE - 1);
    let end = XIP_BASE + offset as usize + len;
    // SAFETY: `th.dcache.ipa` invalidates the data-cache line of an address; flash lines are never dirty, because
    // nothing writes to the XIP window.
    unsafe {
        core::arch::asm!("fence");
        for line in (start..end).step_by(CACHE_LINE) {
            core::arch::asm!(".insn r 0x0b, 0, 1, x0, {0}, x10", in(reg) line);
        }
        core::arch::asm!("fence");
    }
}

/// Read any part of the first `FLASH_SIZE` bytes through the XIP window.
pub fn read_raw(offset: u32, buf: &mut [u8]) -> Result<(), Error> {
    if offset.checked_add(buf.len() as u32).is_none_or(|end| end > FLASH_SIZE) {
        return Err(Error::OutOfBounds);
    }
    invalidate_xip(offset, buf.len());
    for (i, b) in buf.iter_mut().enumerate() {
        // SAFETY: inside the XIP window of the first `FLASH_SIZE` bytes.
        *b = unsafe { ((XIP_BASE + offset as usize + i) as *const u8).read_volatile() };
    }
    Ok(())
}

/// Like `read_raw`, but through the data cache as it is, without invalidating the lines first. Only for ranges whose
/// cached lines cannot be stale: `erase_sector` and `program` leave every line they touched fresh (their read-back
/// invalidates and reloads it, and an error invalidates the whole range), so this holds for the storage partition once
/// `invalidate` has run after start-up.
pub fn read_cached(offset: u32, buf: &mut [u8]) -> Result<(), Error> {
    if offset.checked_add(buf.len() as u32).is_none_or(|end| end > FLASH_SIZE) {
        return Err(Error::OutOfBounds);
    }
    for (i, b) in buf.iter_mut().enumerate() {
        // SAFETY: inside the XIP window of the first `FLASH_SIZE` bytes.
        *b = unsafe { ((XIP_BASE + offset as usize + i) as *const u8).read_volatile() };
    }
    Ok(())
}

/// Invalidate the data-cache lines of a flash range (for `read_cached`).
pub fn invalidate(offset: u32, len: usize) {
    if offset.checked_add(len as u32).is_some_and(|end| end <= FLASH_SIZE) {
        invalidate_xip(offset, len);
    }
}

/// Compare `len` bytes at `offset` with `expected(i)`, through the XIP window.
fn verify(offset: u32, len: u32, expected: impl Fn(usize) -> u8) -> Result<(), Error> {
    let mut chunk = [0u8; 64];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(chunk.len() as u32);
        read_raw(offset + done, &mut chunk[..n as usize])?;
        for (i, &b) in chunk[..n as usize].iter().enumerate() {
            if b != expected(done as usize + i) {
                return Err(Error::Verify);
            }
        }
        done += n;
    }
    Ok(())
}

/// Inside the storage partition or the battery and settings sectors, not across the partition's start.
fn check_in_partition(offset: u32, len: u32) -> Result<(), Error> {
    let (p, s) = partition_range().zip(battery_sector()).ok_or(Error::OutOfBounds)?;
    match offset.checked_add(len) {
        Some(end) if offset >= s && end <= p.end && (end <= p.start || offset >= p.start) => Ok(()),
        _ => Err(Error::OutOfBounds),
    }
}

/// Erase one 4 KiB sector inside the partition (absolute flash offset) and check that it reads back as `0xFF`.
/// Blocks until the flash is ready (typically tens of milliseconds). On success the read-back has left every cache line
/// of the sector fresh; on an error the whole sector is invalidated (`read_cached` relies on both).
#[inline(never)]
#[unsafe(link_section = ".sram.text.flash")]
pub fn erase_sector(offset: u32) -> Result<(), Error> {
    if offset % SECTOR != 0 {
        return Err(Error::NotAligned);
    }
    check_in_partition(offset, SECTOR)?;
    let erase = || {
        wait_ready(ERASE_TIMEOUT_US)?;
        write_enable()?;
        command_write(OP_SECTOR_ERASE, Some(offset), &[])?;
        wait_ready(ERASE_TIMEOUT_US)
    };
    erase()
        .map_err(settle)
        .and_then(|()| verify(offset, SECTOR, |_| 0xFF))
        .inspect_err(|_| invalidate_xip(offset, SECTOR as usize))
}

/// Program `data` inside the partition (absolute flash offset), one page program per 256-byte page, and compare the
/// read-back. Bits can only go from 1 to 0, as with any NOR flash. Blocks until done (a few ms per page). As with
/// `erase_sector`, every cache line of the range is fresh afterwards, also after an error.
#[inline(never)]
#[unsafe(link_section = ".sram.text.flash")]
pub fn program(offset: u32, data: &[u8]) -> Result<(), Error> {
    check_in_partition(offset, data.len() as u32)?;
    let pages = || {
        wait_ready(ERASE_TIMEOUT_US)?;
        let mut done = 0usize;
        // One page at a time on the stack (SRAM): `data` may be anywhere, the XIP window included, and the window
        // can be read here (the flash is idle) but not inside `command_write`.
        let mut page = [0u8; PAGE as usize];
        while done < data.len() {
            let at = offset + done as u32;
            let n = ((PAGE - at % PAGE) as usize).min(data.len() - done);
            page[..n].copy_from_slice(&data[done..done + n]);
            write_enable()?;
            command_write(OP_PAGE_PROGRAM, Some(at), &page[..n])?;
            wait_ready(PROGRAM_TIMEOUT_US)?;
            done += n;
        }
        Ok(())
    };
    pages()
        .map_err(settle)
        .and_then(|()| verify(offset, data.len() as u32, |i| data[i]))
        .inspect_err(|_| invalidate_xip(offset, data.len()))
}

/// After an error in the middle of an erase or a program (a timeout, possibly after the command started), wait until
/// the flash is idle before returning to a caller that may run from XIP. If it does not become idle, or its status
/// cannot be read, reset the chip from SRAM: returning into XIP while the flash is busy would fetch garbage.
fn settle(e: Error) -> Error {
    if wait_ready(SETTLE_TIMEOUT_US).is_err() {
        crate::soc::system_reset(None);
    }
    e
}

/// The console's `flash` command: `flash` reports, `flash resync N` sets what `resync_xip` does (0–3, RAM only).
pub async fn command(arg: Option<&str>, value: Option<&str>) {
    match (arg, value.and_then(|v| v.parse::<u8>().ok())) {
        (None, _) => report().await,
        (Some("resync"), Some(mode @ 0..=3)) => {
            RESYNC.store(mode, Ordering::Relaxed);
            outln!("flash: resync {mode} (bit 0: fresh XIP read, bit 1: I-cache invalidate)");
        }
        (Some("resync"), _) => outln!("flash: resync {} (usage: flash resync 0-3)", RESYNC.load(Ordering::Relaxed)),
        _ => outln!("usage: flash [resync 0-3]"),
    }
}

/// Identification, status registers, controller set-up and the partition. Read-only, apart from a
/// write-enable/write-disable pair that tests the command path (it changes no flash content). Every command starts with
/// the instruction cache invalidated, so the code it returns into must be fetched from XIP again (the case that faulted
/// on M4 0.10).
async fn report() {
    outln!("flash: resync {}", RESYNC.load(Ordering::Relaxed));
    match icache_cold(jedec_id) {
        Ok([m, t, c]) => outln!("flash: JEDEC ID {m:02x} {t:02x} {c:02x}"),
        Err(e) => outln!("flash: JEDEC ID read failed: {e}"),
    }
    let mut l = Line::new();
    let _ = write!(l, "status:");
    for (name, op) in [("SR1", OP_READ_STATUS_1), ("SR2", OP_READ_STATUS_2), ("SR3", OP_READ_STATUS_3)] {
        match icache_cold(|| read_status(op)) {
            Ok(v) => {
                let _ = write!(l, " {name} {v:02x}");
            }
            Err(e) => {
                let _ = write!(l, " {name} {e}");
            }
        }
    }
    crate::console::out_line(&l).await;
    let mut l = Line::new();
    let _ = write!(l, "ssi:");
    for (name, reg) in [
        ("ctrlr0", CTRLR0),
        ("ssienr", SSIENR),
        ("ser", SER),
        ("baudr", BAUDR),
        ("txftlr", TXFTLR),
        ("rx_dly", RX_SAMPLE_DLY),
        ("spi_ctrlr0", SPI_CTRLR0),
        ("xip_inst", XIP_INCR_INST),
        ("xip_ctrl", XIP_CTRL),
        ("xip_ser", XIP_SER),
        ("cs", CS_CTRL),
    ] {
        let _ = write!(l, " {name} {:#x}", read(reg));
    }
    crate::console::out_line(&l).await;
    let wel = icache_cold(|| command_write(OP_WRITE_ENABLE, None, &[]).and_then(|_| read_status(OP_READ_STATUS_1)));
    let cleared =
        icache_cold(|| command_write(OP_WRITE_DISABLE, None, &[]).and_then(|_| read_status(OP_READ_STATUS_1)));
    match (wel, cleared) {
        (Ok(a), Ok(b)) => outln!(
            "write enable test: SR1 {a:02x} after 06, {b:02x} after 04 ({})",
            if a & STATUS_WEL != 0 && b & STATUS_WEL == 0 { "ok" } else { "UNEXPECTED" }
        ),
        (Err(e), _) | (_, Err(e)) => outln!("write enable test failed: {e}"),
    }
    match partition_range() {
        Some(p) => outln!(
            "partition {:#x}..{:#x}, settings sector {:#x} (boot bank {:#x})",
            p.start,
            p.end,
            p.start - SECTOR,
            boot_bank().unwrap_or(0)
        ),
        None => outln!("no partition: unknown boot bank {:#x}", read(HEADER_BANK_OFFSET)),
    }
}

/// Run `f` with the instruction cache invalidated first.
fn icache_cold<T>(f: impl FnOnce() -> T) -> T {
    icache_invalidate();
    f()
}
