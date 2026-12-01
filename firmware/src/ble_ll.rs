//! CEVA RivieraWaves BLE 5.x baseband driver (Phase 2: clock/version probe and minimal `ADV_IND` advertising).
//!
//! Hardware facts confirmed from fw 1.13 static analysis + `tools/emu-vendor.py` trace (docs/hardware.md,
//! "RivieraWaves BLE bring-up, IRQ, and Exchange Memory"):
//! - Common IP registers at `0xB400_0000` (`IP_VERSION` `+0x04`, `INTCNTL1/STAT1/ACK1` `+0x18/1C/20`,
//!   `ACTFIFOSTAT` `+0x24`, `SLOTCLK/FINETIMECNT` `+0xF8/FC`, `ACTSCHCNTL` `+0x100`, `EM_BASE_ADDR` `+0x2B4`).
//! - BLE core registers at `0xB400_0800` (`RWBLECNTL` `+0x00`, `BLE_VERSION` `+0x04`,
//!   `INTCNTL0/STAT0/ACK0` `+0x0C/10/14`, `CURRENTRXDESCPTR` `+0x28`, `ETPTR` `+0x2C`).
//! - Exchange Memory lives in SRAM (pointed to by `0xB400_02B4` using the `0x3000_xxxx` SRAM alias).

use crate::matrix::now_us;
use crate::radio::{self, Board, Radio};
use crate::soc::{self, modify, read, write};

const BLE: usize = 0xB400_0000;
const RWIP_CNTL: usize = BLE + 0x000;
const RWIP_VERSION: usize = BLE + 0x004;
const RWIP_INTCNTL1: usize = BLE + 0x018;
const RWIP_INTSTAT1: usize = BLE + 0x01C;
const RWIP_INTACK1: usize = BLE + 0x020;
const RWIP_ACTFIFOSTAT: usize = BLE + 0x024;
const RWIP_TIMGENCNTL: usize = BLE + 0x0E0;
const RWIP_SLOTCLK: usize = BLE + 0x0F8;
const RWIP_FINETIMECNT: usize = BLE + 0x0FC;
const RWIP_ACTSCHCNTL: usize = BLE + 0x100;
const RWIP_EM_BASE: usize = BLE + 0x2B4;

const RWBLE_CNTL: usize = BLE + 0x800;
const RWBLE_VERSION: usize = BLE + 0x804;
const RWBLE_INTCNTL0: usize = BLE + 0x80C;
const RWBLE_INTSTAT0: usize = BLE + 0x810;
const RWBLE_INTACK0: usize = BLE + 0x814;
const RWBLE_CURRENTRXDESCPTR: usize = BLE + 0x828;
const RWBLE_ETPTR: usize = BLE + 0x82C;
const RWBLE_DIAGCNTL: usize = BLE + 0x850;
const RWBLE_RFTESTCNTL: usize = BLE + 0x8D0;
const RWBLE_TIFS: usize = BLE + 0x8E0;
const RWBLE_RALCNTL_920: usize = BLE + 0x920;
const RWBLE_WLCNTL: usize = BLE + 0x930;
const RWBLE_WLPTR: usize = BLE + 0x934;
const RWBLE_WL_938: usize = BLE + 0x938;
const RWBLE_RALCNTL: usize = BLE + 0x960;
const RWBLE_RALPTR: usize = BLE + 0x964;
const RWBLE_PRNG0: usize = BLE + 0x968;
const RWBLE_PRNG1: usize = BLE + 0x96C;

// Exchange Memory layout (matching fw 1.13 `0x1303AD60`, `0x1303BEC6`, `0x13044F86`).
const EM_SIZE: usize = 0x800;
const EM_ET_OFF: usize = 0x000; // 16 × 16 B Exchange Table
const EM_FT_OFF: usize = 0x100; // 40 B Frequency Table (`[2, 4, ..., 80]`)
const EM_CS0_OFF: usize = 0x158; // Control Structure 0 (`0x74` B)
const EM_RXDESC_OFF: usize = 0x350; // 6 × `0x20` B RX Descriptors
const EM_RXDESC_COUNT: usize = 6;
const EM_RXDESC_STRIDE: usize = 0x20;
const EM_TXDESC_OFF: usize = 0x410; // Advertising TX Descriptor (`0x10` B)
const EM_ADV_DATA_OFF: usize = 0x500; // Advertising payload buffer (up to 31 B)
const EM_RXBUF_OFF: usize = 0x600; // 6 × 64 B RX data buffers (up to 0x780)
const EM_RXBUF_STRIDE: usize = 0x40;

/// Advertising interval in 312.5 µs half-slots (320 half-slots = 100 ms; confirmed on silicon 2026-12-01).
const ADV_INTERVAL_SLOTS: u32 = 320;
/// Advertising event duration in half-µs (3 channels × ~815 µs + 50 µs = 4990 half-µs, as fw 1.13 `3 * 0x65E + 100`).
const ADV_DURATION_HALF_US: u32 = 3 * 0x65E + 100;

#[repr(C, align(256))]
struct EmStorage([u8; EM_SIZE]);

static mut EM_STORAGE: EmStorage = EmStorage([0; EM_SIZE]);

/// Cached SRAM address (`0x200x_xxxx`) of `EM_STORAGE`.
fn em_cached_addr() -> usize {
    (&raw const EM_STORAGE) as usize
}

/// Uncached SRAM alias (`0x300x_xxxx`) of `EM_STORAGE`, matching fw 1.13's `0x3000_0000` in `0xB400_02B4`.
pub fn em_base() -> usize {
    let a = em_cached_addr();
    if (0x2000_0000..0x3000_0000).contains(&a) {
        a + 0x1000_0000
    } else {
        a
    }
}

#[inline]
fn em_write_u16(off: usize, val: u16) {
    debug_assert!(off + 2 <= EM_SIZE);
    // SAFETY: `off + 2 <= EM_SIZE` inside our static `EM_STORAGE` via its `0x300x_xxxx` SRAM alias.
    unsafe { core::ptr::write_volatile((em_base() + off) as *mut u16, val) }
}

#[inline]
fn em_read_u16(off: usize) -> u16 {
    debug_assert!(off + 2 <= EM_SIZE);
    // SAFETY: `off + 2 <= EM_SIZE` inside our static `EM_STORAGE` via its `0x300x_xxxx` SRAM alias.
    unsafe { core::ptr::read_volatile((em_base() + off) as *const u16) }
}

#[inline]
fn em_write_bytes(off: usize, data: &[u8]) {
    debug_assert!(off + data.len() <= EM_SIZE);
    let base = em_base() + off;
    for (i, &b) in data.iter().enumerate() {
        // SAFETY: `off + i < EM_SIZE` inside our static `EM_STORAGE`.
        unsafe { core::ptr::write_volatile((base + i) as *mut u8, b) }
    }
}

/// Derive a deterministic BLE Static Random Address from chip eFuse, distinct from fw 1.13's address.
pub fn default_addr() -> [u8; 6] {
    let mut ef = [0u8; 8];
    let _ = soc::efuse_read(0, &mut ef);
    let mut addr = [
        ef[0] ^ 0xC8,
        ef[1] ^ 0x87,
        ef[2] ^ 0x42,
        ef[3] ^ 0x19,
        ef[4] ^ 0x5A,
        (ef[5] ^ 0xA5) | 0xC0, // Top two bits = 0b11: BLE Static Random Address
    ];
    // Avoid all-0 or all-1 random part (BLE spec requirement).
    if addr[0..5] == [0; 5] {
        addr[0] = 1;
    }
    addr
}

/// Latch and read the 28-bit RivieraWaves slot clock (625 µs ticks) and fine half-µs counter (`0x130438E4`).
pub fn read_slot_clock() -> (u32, u16) {
    write(RWIP_SLOTCLK, 0x8000_0000);
    for _ in 0..10_000 {
        let v = read(RWIP_SLOTCLK);
        if v & 0x8000_0000 == 0 {
            let slot = v & 0x0FFF_FFFF;
            let fine = 0x270u16.saturating_sub((read(RWIP_FINETIMECNT) & 0x3FF) as u16);
            return (slot, fine);
        }
    }
    (read(RWIP_SLOTCLK) & 0x0FFF_FFFF, 0)
}

/// Read-only silicon probe result (no RF transmission).
pub struct ProbeResult {
    pub ip_version: u32,
    pub ble_version: u32,
    pub rwblecntl: u32,
    pub em_base_written: u32,
    pub em_base_readback: u32,
    pub slot0: u32,
    pub fine0: u16,
    pub slot1: u32,
    pub fine1: u16,
    pub addr: [u8; 6],
}

/// Enable the BLE clock briefly, read RivieraWaves version registers, EM base readback, and verify the 625 µs
/// `SLOTCLK` ticks over ~2 ms, then disable the clock again. Performs zero RF transmission.
pub fn probe() -> ProbeResult {
    radio::ble_clock_on();
    let em = em_base() as u32;
    write(RWIP_EM_BASE, em);
    let ip_version = read(RWIP_VERSION);
    let ble_version = read(RWBLE_VERSION);
    let rwblecntl = read(RWBLE_CNTL);
    let em_base_readback = read(RWIP_EM_BASE);
    let (slot0, fine0) = read_slot_clock();
    let t0 = now_us();
    while now_us().wrapping_sub(t0) < 2_500 {}
    let (slot1, fine1) = read_slot_clock();
    radio::clock_off();
    ProbeResult {
        ip_version,
        ble_version,
        rwblecntl,
        em_base_written: em,
        em_base_readback,
        slot0,
        fine0,
        slot1,
        fine1,
        addr: default_addr(),
    }
}

/// Minimal RivieraWaves BLE link layer state (Phase 2: `ADV_IND` advertiser).
pub struct BleLl {
    pub active: bool,
    pub addr: [u8; 6],
    pub et_idx: u8,
    pub rx_idx: usize,
    pub next_slot: u32,
    pub adv_scheduled: u32,
    pub adv_events: u32,
    pub rx_packets: u32,
    pub last_intstat1: u32,
    pub last_intstat0: u32,
    pub last_fifostat: u32,
    pub last_rx_hdr: u16,
}

impl BleLl {
    pub const fn new() -> Self {
        Self {
            active: false,
            addr: [0; 6],
            et_idx: 0,
            rx_idx: 0,
            next_slot: 0,
            adv_scheduled: 0,
            adv_events: 0,
            rx_packets: 0,
            last_intstat1: 0,
            last_intstat0: 0,
            last_fifostat: 0,
            last_rx_hdr: 0,
        }
    }

    /// Initialize BLE clocks, RF front-end, RivieraWaves baseband, and start periodic `ADV_IND` advertising.
    pub fn start_adv(&mut self, radio: &mut Radio, name: &[u8]) {
        self.addr = default_addr();
        self.et_idx = 0;
        self.rx_idx = 0;
        self.adv_scheduled = 0;
        self.adv_events = 0;
        self.rx_packets = 0;
        self.last_intstat1 = 0;
        self.last_intstat0 = 0;
        self.last_fifostat = 0;
        self.last_rx_hdr = 0;

        // Clear Exchange Memory and drop any cached lines of the 0x200x_xxxx view.
        soc::dcache_clean_invalidate(em_cached_addr(), EM_SIZE);
        for off in (0..EM_SIZE).step_by(2) {
            em_write_u16(off, 0);
        }

        // 1. Enable BLE clock and program Exchange Memory base (`0x13044598`).
        radio::ble_clock_on();
        write(RWIP_EM_BASE, em_base() as u32);

        // 2. Write 40-byte BLE frequency table `[2, 4, ..., 80]` to `EM + 0x100` (`0x13044F86`).
        let mut ft = [0u8; 40];
        for (i, slot) in ft.iter_mut().enumerate() {
            *slot = ((i + 1) * 2) as u8;
        }
        em_write_bytes(EM_FT_OFF, &ft);

        // 3. RF front-end init + synth/IQ calibration + hardware synth LUT (`0x13044F86` + `0x30004AA4`).
        radio.ble_rf_init(Board::Keyboard);

        // 4. RivieraWaves BLE core init (`0x1303AD60` + `0x13043F8A`).
        modify(RWBLE_CNTL, |v| (v & !0x100) | 0x8000_0000);
        for _ in 0..10_000 {
            if read(RWBLE_CNTL) & 0x8000_0000 == 0 {
                break;
            }
        }
        write(RWBLE_INTCNTL0, 0);
        write(RWBLE_INTACK0, 0xFFFF_FFFF);
        write(RWBLE_DIAGCNTL, 0);
        modify(RWBLE_RFTESTCNTL, |v| v & !0x1000);

        write(RWBLE_CNTL, 0x0010_0607);
        write(RWBLE_TIFS, 0x0190_012C);
        write(RWBLE_INTCNTL0, 0x0001_001E);
        write(RWBLE_RALCNTL_920, 0xFFFF_0271);
        write(RWBLE_WLCNTL, 0x0004_0090);
        write(RWBLE_WLPTR, 0x0000_0090);
        write(RWBLE_RALCNTL, 0x0004_009C);
        write(RWBLE_RALPTR, 0x0000_009C);
        write(RWBLE_WL_938, 0x0000_0010);

        // 6 RX descriptors ring at `EM + 0x350`, stride `0x20`.
        for i in 0..EM_RXDESC_COUNT {
            let desc = EM_RXDESC_OFF + i * EM_RXDESC_STRIDE;
            let next = EM_RXDESC_OFF + ((i + 1) % EM_RXDESC_COUNT) * EM_RXDESC_STRIDE;
            let buf = EM_RXBUF_OFF + i * EM_RXBUF_STRIDE;
            em_write_u16(desc, (next >> 2) as u16); // NEXTPTR, RXDONE=0
            em_write_u16(desc + 0x14, buf as u16); // RXDATAPTR (byte offset)
        }
        write(RWBLE_CURRENTRXDESCPTR, (EM_RXDESC_OFF >> 2) as u32);
        write(RWBLE_ETPTR, (EM_ET_OFF >> 2) as u32);

        // Seed hardware PRNG and enable BLE core (bit 8).
        let seed = (now_us() as u32) ^ 0x0016_8646;
        write(RWBLE_PRNG0, (seed & 0x003F_FFFF) | 0x8000_0000);
        write(RWBLE_PRNG1, ((seed.rotate_left(11)) & 0x003F_FFFF) | 0x8000_0000);
        modify(RWBLE_CNTL, |v| v | 0x100);

        // Common IP soft reset + interrupt enable (`0x13043F8A`).
        modify(RWIP_CNTL, |v| v | 0x8000_0000);
        for _ in 0..10_000 {
            if read(RWIP_CNTL) & 0x8000_0000 == 0 {
                break;
            }
        }
        write(RWIP_INTACK1, 0xFFFF_FFFF);
        write(RWIP_INTCNTL1, 0x0001_800C);
        write(RWIP_TIMGENCNTL, 0x012E_012C);

        // 5. Build `ADV_IND` payload at `EM + 0x500`: Flags (0x06) + Complete Local Name (0x09).
        let mut payload = [0u8; 31];
        payload[0] = 2;
        payload[1] = 0x01; // Flags
        payload[2] = 0x06; // LE General Discoverable | BR/EDR Not Supported
        let max_name = name.len().min(31 - 5);
        payload[3] = (max_name + 1) as u8;
        payload[4] = 0x09; // Complete Local Name
        payload[5..5 + max_name].copy_from_slice(&name[..max_name]);
        let adv_len = 5 + max_name;
        em_write_bytes(EM_ADV_DATA_OFF, &payload[..adv_len]);

        // Advertising TX descriptor at `EM + 0x410` (`0x1303BEC6`, `0x1303B536`).
        // TXPHADV: PDU type 0 (`ADV_IND`), bit 5 = ChSel(1), bit 6 = TxAdd(1, random), bits 15:8 = adv_len + 6.
        let txphadv: u16 = (((adv_len + 6) as u16) << 8) | (1 << 6) | (1 << 5) | 0x00;
        em_write_u16(EM_TXDESC_OFF, 0x0000); // TXDONE=0, NEXTPTR=0
        em_write_u16(EM_TXDESC_OFF + 2, txphadv);
        em_write_u16(EM_TXDESC_OFF + 4, EM_ADV_DATA_OFF as u16);

        // Control Structure 0 at `EM + 0x158` (`0x1303BEC6` legacy advertiser).
        em_write_u16(EM_CS0_OFF + 0x00, 4); // CNTL: format 4 = legacy advertiser
        em_write_u16(EM_CS0_OFF + 0x02, 0x0021); // LINK: id=0, bit5=1, txadd=1 (static random)
        em_write_u16(EM_CS0_OFF + 0x04, 0x0000); // THRCNTL
        em_write_u16(EM_CS0_OFF + 0x06, 0x0000); // TXRXPHY: 1M PHY
        em_write_u16(EM_CS0_OFF + 0x08, u16::from_le_bytes([self.addr[0], self.addr[1]]));
        em_write_u16(EM_CS0_OFF + 0x0A, u16::from_le_bytes([self.addr[2], self.addr[3]]));
        em_write_u16(EM_CS0_OFF + 0x0C, u16::from_le_bytes([self.addr[4], self.addr[5]]));
        em_write_u16(EM_CS0_OFF + 0x0E, 0xBED6); // SYNCWL (0x8E89BED6)
        em_write_u16(EM_CS0_OFF + 0x10, 0x8E89); // SYNCWH
        em_write_u16(EM_CS0_OFF + 0x12, 0x5555); // CRCINIT0 (0x555555)
        em_write_u16(EM_CS0_OFF + 0x14, 0x0055); // CRCINIT1
        em_write_u16(EM_CS0_OFF + 0x16, 0x0000); // FILTPOL_RALCNTL
        em_write_u16(EM_CS0_OFF + 0x18, 0xF100); // HOPCNTL (legacy adv)
        em_write_u16(EM_CS0_OFF + 0x1A, 0x0017); // TXRXCNTL: max TX power index (23)
        em_write_u16(EM_CS0_OFF + 0x24, (EM_TXDESC_OFF >> 2) as u16); // ADVDESCPTR
        em_write_u16(EM_CS0_OFF + 0x32, 0x00E0); // ADVCHMAP: ch 37, 38, 39 (0b111 << 5)
        em_write_u16(EM_CS0_OFF + 0x34, 0x0000); // RXMAXBUF
        em_write_u16(EM_CS0_OFF + 0x36, 0x0000); // RXMAXTIME

        soc::dcache_clean(em_base(), EM_SIZE);

        let (now_slot, _) = read_slot_clock();
        self.next_slot = (now_slot.wrapping_add(16)) & 0x0FFF_FFFF;
        self.active = true;
        self.schedule_adv(self.next_slot);
    }

    /// Program Exchange Table entry `self.et_idx` for CS0 and trigger `ACTSCHCNTL` (`0x1304088C`).
    fn schedule_adv(&mut self, slot: u32) {
        let idx = self.et_idx as usize;
        let et = EM_ET_OFF + idx * 0x10;
        // Clear TXDONE on the advertising TX descriptor before each event.
        em_write_u16(EM_TXDESC_OFF, em_read_u16(EM_TXDESC_OFF) & 0x7FFF);

        em_write_u16(et + 0x02, (slot & 0xFFFF) as u16);
        em_write_u16(et + 0x04, ((slot >> 16) & 0x0FFF) as u16);
        em_write_u16(et + 0x06, 0x270); // fine = 0 -> 0x270 - 0
        em_write_u16(et + 0x08, (EM_CS0_OFF >> 2) as u16);
        em_write_u16(et + 0x0A, ((ADV_DURATION_HALF_US + 1) >> 1) as u16);
        em_write_u16(et + 0x0C, 0x0F00); // prio
        em_write_u16(et + 0x0E, 0x0000);
        em_write_u16(et + 0x00, 0x0002); // BLE mode, Ready

        soc::dcache_clean(em_base(), EM_SIZE);
        write(RWIP_ACTSCHCNTL, (idx as u32) | 0x8000_0000);
        self.et_idx = (self.et_idx + 1) & 0x0F;
        self.adv_scheduled = self.adv_scheduled.wrapping_add(1);
    }

    /// Poll RivieraWaves interrupt/FIFO status, drain RX descriptors, and reschedule periodic `ADV_IND` events.
    pub fn poll(&mut self) {
        if !self.active {
            return;
        }
        let s1 = read(RWIP_INTSTAT1);
        if s1 != 0 {
            self.last_intstat1 = s1;
            if s1 & 0x8000 != 0 {
                let fifo = read(RWIP_ACTFIFOSTAT);
                self.last_fifostat = fifo;
                write(RWIP_INTACK1, 0x8000);
                // `ACTFIFOSTAT` bits (confirmed from fw 1.13 `0x13040838` + silicon `0x8002`):
                // bit 1 (`0x02`) = ENDACTINT, bit 2 (`0x04`) = SKIPACTINT, bit 3 (`0x08`) = TXINT, bit 4 (`0x10`) = RXINT.
                if fifo & (0x02 | 0x04) != 0 {
                    self.adv_events = self.adv_events.wrapping_add(1);
                    let (now_slot, _) = read_slot_clock();
                    self.next_slot = now_slot.wrapping_add(ADV_INTERVAL_SLOTS) & 0x0FFF_FFFF;
                    self.schedule_adv(self.next_slot);
                }
            }
            let other = s1 & !0x8000;
            if other != 0 {
                write(RWIP_INTACK1, other);
            }
        }
        let s0 = read(RWBLE_INTSTAT0);
        if s0 != 0 {
            self.last_intstat0 = s0;
            write(RWBLE_INTACK0, s0);
        }

        // Drain any completed RX descriptors (e.g., SCAN_REQ / CONNECT_IND seen while advertising).
        // SAFETY: `EM_STORAGE` is exclusively owned by `BleLl` and `EM_SIZE` is cache-line aligned.
        unsafe { soc::dcache_invalidate(em_base(), EM_SIZE) };
        for _ in 0..EM_RXDESC_COUNT {
            let desc = EM_RXDESC_OFF + self.rx_idx * EM_RXDESC_STRIDE;
            let ptr_word = em_read_u16(desc);
            if ptr_word & 0x8000 == 0 {
                break;
            }
            self.rx_packets = self.rx_packets.wrapping_add(1);
            self.last_rx_hdr = em_read_u16(desc + 4);
            // Release descriptor back to hardware (clear RXDONE bit 15).
            em_write_u16(desc, ptr_word & 0x7FFF);
            soc::dcache_clean(em_base() + desc, 32);
            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
        }
    }

    /// Stop BLE advertising and gate the radio clock off.
    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        modify(RWBLE_CNTL, |v| v & !0x100);
        write(RWBLE_INTCNTL0, 0);
        write(RWBLE_INTACK0, 0xFFFF_FFFF);
        write(RWIP_INTCNTL1, 0);
        write(RWIP_INTACK1, 0xFFFF_FFFF);
        radio::clock_off();
    }
}
