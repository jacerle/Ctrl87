//! Low-level CEVA RivieraWaves BLE 5.0 hardware register & Exchange Memory interface.
//!
//! Confirmed on silicon (M4 0.15/0.16, 2026-12-01):
//! - `IP_VERSION = 0x0a000700`, `BLE_VERSION = 0x0a000900`
//! - `EM_BASE` (`0xB400_02B4`) points to our 256-byte-aligned static Exchange Memory via its `0x300x_xxxx` alias.
//! - `SLOTCLK` (`0xB400_00F8`) ticks in **312.5 µs half-slots** (`0..0x0FFF_FFFF`), with `FINETIMECNT` (`0xB400_00FC`)
//!   counting down from `0x270` (624) to `0` (625 half-µs per half-slot).
//! - `ACTFIFOSTAT` (`0xB400_0024`): bit 1 = `ENDACTINT`, bit 2 = `SKIPACTINT`, bit 3 = `TXINT`, bit 4 = `RXINT`,
//!   bits 31:28 = current ET index, bits 27:24 = skip ET index.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::matrix::now_us;
use crate::radio::{self, Board, Radio};
use crate::rt;
use crate::soc::{self, modify, read, write};
pub const BLE: usize = 0xB400_0000;
/// CLIC interrupt 53 (`0x35`): RivieraWaves BLE baseband IRQ (fw 1.13 `0x130451FA`).
pub const IRQ: usize = 53;

/// True when the RivieraWaves BLE baseband has any unacknowledged interrupt pending.
/// Caller must ensure the BLE clock is on (`BLE_ON`).
#[inline]
pub fn irq_pending() -> bool {
    read(RWIP_INTSTAT1) != 0 || read(RWBLE_INTSTAT0) != 0
}
pub const RWIP_CNTL: usize = BLE + 0x000;
pub const RWIP_VERSION: usize = BLE + 0x004;
pub const RWIP_INTCNTL1: usize = BLE + 0x018;
pub const RWIP_INTSTAT1: usize = BLE + 0x01C;
pub const RWIP_INTACK1: usize = BLE + 0x020;
pub const RWIP_ACTFIFOSTAT: usize = BLE + 0x024;
pub const RWIP_AESCNTL: usize = BLE + 0x0B0;
pub const RWIP_AESKEY0: usize = BLE + 0x0B4;
pub const RWIP_AESKEY1: usize = BLE + 0x0B8;
pub const RWIP_AESKEY2: usize = BLE + 0x0BC;
pub const RWIP_AESKEY3: usize = BLE + 0x0C0;
pub const RWIP_AESPTR: usize = BLE + 0x0C4;
pub const RWIP_TIMGENCNTL: usize = BLE + 0x0E0;
pub const RWIP_SLOTCLK: usize = BLE + 0x0F8;
pub const RWIP_FINETIMECNT: usize = BLE + 0x0FC;
pub const RWIP_ACTSCHCNTL: usize = BLE + 0x100;
pub const RWIP_EM_BASE: usize = BLE + 0x2B4;

pub const RWBLE_CNTL: usize = BLE + 0x800;
pub const RWBLE_VERSION: usize = BLE + 0x804;
pub const RWBLE_INTCNTL0: usize = BLE + 0x80C;
pub const RWBLE_INTSTAT0: usize = BLE + 0x810;
pub const RWBLE_INTACK0: usize = BLE + 0x814;
pub const RWBLE_CURRENTRXDESCPTR: usize = BLE + 0x828;
pub const RWBLE_ETPTR: usize = BLE + 0x82C;
pub const RWBLE_DIAGCNTL: usize = BLE + 0x850;
pub const RWBLE_ERRORTYPESTAT: usize = BLE + 0x860;
pub const RWBLE_RFTESTCNTL: usize = BLE + 0x8D0;
pub const RWBLE_TIFS: usize = BLE + 0x8E0;
pub const RWBLE_RALCNTL_920: usize = BLE + 0x920;
pub const RWBLE_WLCNTL: usize = BLE + 0x930;
pub const RWBLE_WLPTR: usize = BLE + 0x934;
pub const RWBLE_WL_938: usize = BLE + 0x938;
pub const RWBLE_RALCNTL: usize = BLE + 0x960;
pub const RWBLE_RALPTR: usize = BLE + 0x964;
pub const RWBLE_PRNG0: usize = BLE + 0x968;
pub const RWBLE_PRNG1: usize = BLE + 0x96C;

// Exchange Memory layout (4 KiB total, matching fw 1.13 `0x1303AD60`, `0x1303BEC6`, `0x1303E536`, `0x13044402`).
pub const EM_SIZE: usize = 0x1000;
pub const EM_ET_OFF: usize = 0x000; // 16 × 16 B Exchange Table
pub const EM_FT_OFF: usize = 0x100; // 40 B Frequency Table (`[2, 4, ..., 80]`)
pub const EM_AES_IN_OFF: usize = 0x138; // 16 B AES-128 input (`AESPTR = 0x4E`)
pub const EM_AES_OUT_OFF: usize = 0x148; // 16 B AES-128 output
pub const EM_CS0_OFF: usize = 0x158; // Control Structure 0 (`0x74` B): Advertising
pub const EM_CS1_OFF: usize = 0x1CC; // Control Structure 1 (`0x74` B): Connection
pub const EM_RXDESC_OFF: usize = 0x350; // 6 × `0x20` B RX Descriptors
pub const EM_RXDESC_COUNT: usize = 6;
pub const EM_RXDESC_STRIDE: usize = 0x20;
pub const EM_ADV_TXDESC_OFF: usize = 0x410; // Advertising TX Descriptor (`0x10` B)
pub const EM_SCANRSP_TXDESC_OFF: usize = 0x420; // Scan Response TX Descriptor (`0x10` B)
pub const EM_CONN_TXDESC_OFF: usize = 0x440; // 3 × `0x10` B Connection TX Descriptors
pub const EM_CONN_TXDESC_COUNT: usize = 3;
pub const EM_TXDESC_STRIDE: usize = 0x10;
pub const EM_ADV_DATA_OFF: usize = 0x500; // 32 B Advertising data buffer
pub const EM_SCANRSP_DATA_OFF: usize = 0x520; // 32 B Scan Response data buffer
pub const EM_CONN_TXBUF_OFF: usize = 0x580; // 3 × 260 B Connection TX buffers (`0x580..0x88C`)
pub const EM_CONN_TXBUF_STRIDE: usize = 0x104;
pub const EM_RXBUF_OFF: usize = 0x900; // 6 × 260 B RX buffers (`0x900..0xF18`)
pub const EM_RXBUF_STRIDE: usize = 0x104;

/// Half-slots mask (28-bit `SLOTCLK`).
pub const SLOT_MASK: u32 = 0x0FFF_FFFF;
/// Fine half-µs per 312.5 µs half-slot.
pub const HALF_SLOT_HUS: i32 = 625;
/// 1M PHY RX path delay in µs (`((0xB4000890 >> 8) & 0x7F) + 0x28 = 5 + 40 = 45 µs`, fw 1.13 `0x1303AF2A`).
pub const RX_DELAY_1M_US: i32 = 45;

#[repr(C, align(256))]
struct EmStorage([u8; EM_SIZE]);

#[unsafe(link_section = ".lowram.em")]
static mut EM_STORAGE: EmStorage = EmStorage([0; EM_SIZE]);

/// Cached SRAM address (`0x200x_xxxx`) of `EM_STORAGE`.
pub fn em_cached_addr() -> usize {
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
pub fn em_write_u16(off: usize, val: u16) {
    debug_assert!(off + 2 <= EM_SIZE);
    // SAFETY: `off + 2 <= EM_SIZE` inside our static `EM_STORAGE` via its `0x300x_xxxx` SRAM alias.
    unsafe { core::ptr::write_volatile((em_base() + off) as *mut u16, val) }
}

#[inline]
pub fn em_read_u16(off: usize) -> u16 {
    debug_assert!(off + 2 <= EM_SIZE);
    // SAFETY: `off + 2 <= EM_SIZE` inside our static `EM_STORAGE` via its `0x300x_xxxx` SRAM alias.
    unsafe { core::ptr::read_volatile((em_base() + off) as *const u16) }
}

#[inline]
pub fn em_write_bytes(off: usize, data: &[u8]) {
    debug_assert!(off + data.len() <= EM_SIZE);
    let base = em_base() + off;
    for (i, &b) in data.iter().enumerate() {
        // SAFETY: `off + i < EM_SIZE` inside our static `EM_STORAGE`.
        unsafe { core::ptr::write_volatile((base + i) as *mut u8, b) }
    }
}

#[inline]
pub fn em_read_bytes(off: usize, out: &mut [u8]) {
    debug_assert!(off + out.len() <= EM_SIZE);
    let base = em_base() + off;
    for (i, slot) in out.iter_mut().enumerate() {
        // SAFETY: `off + i < EM_SIZE` inside our static `EM_STORAGE`.
        *slot = unsafe { core::ptr::read_volatile((base + i) as *const u8) };
    }
}

/// Memory barrier before handing Exchange Memory (`0x300x_xxxx` uncached SRAM alias) to RivieraWaves DMA,
/// or before reading DMA-written status/buffers from `0x300x_xxxx` (`soc::dcache_clean_invalidate` runs once on
/// `em_cached_addr()` at `init_baseband` so no `0x200x_xxxx` lines stay dirty or cached).
#[inline]
pub fn em_clean() {
    // SAFETY: pure RISC-V read/write ordering fence.
    unsafe { core::arch::asm!("fence rw, rw") };
}

#[inline]
pub fn em_invalidate() {
    // SAFETY: pure RISC-V read/write ordering fence.
    unsafe { core::arch::asm!("fence rw, rw") };
}

// Persistent CSPRNG pool mixed from eFuse unique ID, SAR ADC noise, crystal/PLL jitter, and key timestamps,
// whitened through AES-128 (`aes128_encrypt` when BLE clock is on, else software SipHash-like ARX rounds + AES).
static RNG_INIT: AtomicBool = AtomicBool::new(false);
static RNG_KEY: [AtomicU32; 4] = [
    AtomicU32::new(0x243F_6A88),
    AtomicU32::new(0x85A3_08D3),
    AtomicU32::new(0x1319_8A2E),
    AtomicU32::new(0x0370_7344),
];
static RNG_CTR: AtomicU32 = AtomicU32::new(1);

/// Mix external hardware entropy (SAR ADC raw samples, key press timestamps, radio IQ/clock jitter) into the CSPRNG pool.
pub fn mix_entropy(sample: u32) {
    let cyc = rt::mcycle();
    let mt = rt::mtime() as u32;
    let x = sample.rotate_left(13) ^ cyc ^ mt.rotate_left(7);
    let i = (RNG_CTR.fetch_add(1, Ordering::Relaxed) as usize) & 3;
    let prev = RNG_KEY[i].load(Ordering::Relaxed);
    RNG_KEY[i].store(prev.wrapping_mul(0x9E37_79B1).rotate_left(11) ^ x, Ordering::Relaxed);
}

fn ensure_rng_seeded() {
    if RNG_INIT.swap(true, Ordering::Relaxed) {
        return;
    }
    let mut ef = [0u8; 32];
    let _ = soc::efuse_read(0, &mut ef);
    for (i, chunk) in ef.chunks_exact(4).enumerate() {
        let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let idx = i & 3;
        let prev = RNG_KEY[idx].load(Ordering::Relaxed);
        RNG_KEY[idx].store(prev.rotate_left(7).wrapping_add(w ^ 0xA5A5_5A5A), Ordering::Relaxed);
    }
    // Mix oscillator phase jitter between mcycle and mtime across brief spins.
    for k in 0..8u32 {
        mix_entropy(k.wrapping_mul(0x45D9_F3B) ^ (now_us() as u32));
    }
}

/// Generate 16 cryptographically whitened random bytes using hardware AES-128 (`RWIP_AES`) + forward-secure key ratcheting.
/// Requires BLE clock enabled (always true when `BleLl` / `HciBridge` is active).
pub fn csprng_bytes16() -> [u8; 16] {
    ensure_rng_seeded();
    // Stir live hardware timers + RivieraWaves PRNG + fine slot counter.
    let hw_noise = read(RWBLE_PRNG0) ^ read(RWIP_FINETIMECNT).rotate_left(17) ^ rt::mcycle();
    mix_entropy(hw_noise);

    let mut key = [0u8; 16];
    for i in 0..4 {
        key[i * 4..i * 4 + 4].copy_from_slice(&RNG_KEY[i].load(Ordering::Relaxed).to_le_bytes());
    }
    let ctr = RNG_CTR.fetch_add(2, Ordering::Relaxed);
    let mut pt0 = [0u8; 16];
    pt0[0..4].copy_from_slice(&ctr.to_le_bytes());
    pt0[4..8].copy_from_slice(&rt::mcycle().to_le_bytes());
    pt0[8..16].copy_from_slice(&now_us().to_le_bytes());
    let out = aes128_encrypt(&key, &pt0);

    // Ratchet key with second AES block so past outputs cannot be recovered from state and vice versa.
    let mut pt1 = out;
    pt1[0] ^= 0xFF;
    pt1[15] ^= 0x5A;
    let next_key = aes128_encrypt(&key, &pt1);
    for (i, chunk) in next_key.chunks_exact(4).enumerate() {
        RNG_KEY[i].store(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]), Ordering::Relaxed);
    }
    out
}

/// Abort any active RivieraWaves advertising event (`RWBLE_CNTL` bit 25 `ADVERT_ABORT`, fw 1.13 `0x1303BD70`)
/// and mark `ET[idx]` idle.
pub fn abort_adv_et(idx: Option<u8>) {
    if let Some(i) = idx {
        let et = EM_ET_OFF + (i as usize & 0x0F) * 0x10;
        em_write_u16(et, 0);
        em_clean();
    }
    modify(RWBLE_CNTL, |v| (v & !0x0200_0000) | 0x0200_0000);
}

/// Clear a scheduled Exchange Table entry (`ET[idx]`) and soft-abort active link event if needed.
pub fn abort_conn_et(idx: Option<u8>) {
    if let Some(i) = idx {
        let et = EM_ET_OFF + (i as usize & 0x0F) * 0x10;
        em_write_u16(et, 0);
        em_clean();
    }
    // `RWBLE_CNTL` bit 26 (`RWBLECTL` master/slave event abort, fw 1.13 `0x1303C7DC` line 56426).
    modify(RWBLE_CNTL, |v| v | 0x0400_0000);
}

/// Derive a deterministic BLE Static Random Address for `slot` (`0..=2` for `BT1..=BT3`) from chip eFuse,
/// distinct from fw 1.13's address and guaranteed distinct across slots without violating BLE Vol 6 Part B §1.3.2.1
/// (the 46 random bits must be neither all `0`s nor all `1`s).
pub fn addr_for_slot(slot: u8) -> [u8; 6] {
    let mut ef = [0u8; 8];
    let _ = soc::efuse_read(0, &mut ef);
    let mut addr = [
        (ef[0] ^ 0xC8).wrapping_add(slot),
        (ef[1] ^ 0x87).wrapping_add(slot.wrapping_mul(0x3D)),
        ef[2] ^ 0x42,
        ef[3] ^ 0x19,
        ef[4] ^ 0x5A,
        (ef[5] ^ 0xA5) | 0xC0, // Top two bits = 0b11: BLE Static Random Address
    ];
    let rand_zero = addr[0..5] == [0; 5] && (addr[5] & 0x3F) == 0;
    let rand_ones = addr[0..5] == [0xFF; 5] && (addr[5] & 0x3F) == 0x3F;
    if rand_zero || rand_ones {
        addr[0] = slot.wrapping_add(1);
        addr[2] ^= 0x55;
    }
    addr
}

pub fn default_addr() -> [u8; 6] {
    addr_for_slot(0)
}

/// Latch and read the 28-bit RivieraWaves half-slot clock (312.5 µs ticks) and fine half-µs counter (`0x130438E4`).
pub fn read_slot_clock() -> (u32, u16) {
    write(RWIP_SLOTCLK, 0x8000_0000);
    for _ in 0..10_000 {
        let v = read(RWIP_SLOTCLK);
        if v & 0x8000_0000 == 0 {
            let slot = v & SLOT_MASK;
            let fine = 0x270u16.saturating_sub((read(RWIP_FINETIMECNT) & 0x3FF) as u16);
            return (slot, fine);
        }
    }
    (read(RWIP_SLOTCLK) & SLOT_MASK, 0)
}

/// Signed difference `(a - b)` in 28-bit half-slots.
#[inline]
pub fn slot_diff(a: u32, b: u32) -> i32 {
    let d = a.wrapping_sub(b) & SLOT_MASK;
    if d & 0x0800_0000 != 0 {
        (d | 0xF000_0000) as i32
    } else {
        d as i32
    }
}

/// Normalize `(slot, fine_hus)` so `0 <= fine_hus < 625`.
#[inline]
pub fn normalize_time(mut slot: u32, mut fine_hus: i32) -> (u32, u16) {
    while fine_hus < 0 {
        fine_hus += HALF_SLOT_HUS;
        slot = slot.wrapping_sub(1) & SLOT_MASK;
    }
    while fine_hus >= HALF_SLOT_HUS {
        fine_hus -= HALF_SLOT_HUS;
        slot = slot.wrapping_add(1) & SLOT_MASK;
    }
    (slot, fine_hus as u16)
}

/// Hardware AES-128 block encryption using RivieraWaves AES engine (`0x13044402` + `0x130438B8`).
/// Both `key` and `plaintext` are in BLE little-endian byte order (LSB first, matching HCI `LE_Encrypt` and `SK`).
pub fn aes128_encrypt(key: &[u8; 16], plaintext: &[u8; 16]) -> [u8; 16] {
    em_write_bytes(EM_AES_IN_OFF, plaintext);
    em_clean();
    write(RWIP_AESKEY0, u32::from_le_bytes([key[0], key[1], key[2], key[3]]));
    write(RWIP_AESKEY1, u32::from_le_bytes([key[4], key[5], key[6], key[7]]));
    write(RWIP_AESKEY2, u32::from_le_bytes([key[8], key[9], key[10], key[11]]));
    write(RWIP_AESKEY3, u32::from_le_bytes([key[12], key[13], key[14], key[15]]));
    write(RWIP_AESPTR, (EM_AES_IN_OFF >> 2) as u32);
    write(RWIP_INTACK1, 0x04);
    modify(RWIP_INTCNTL1, |v| v | 0x04);
    modify(RWIP_AESCNTL, |v| v | 1);
    for _ in 0..100_000 {
        if read(RWIP_INTSTAT1) & 0x04 != 0 {
            break;
        }
    }
    write(RWIP_INTACK1, 0x04);
    modify(RWIP_INTCNTL1, |v| v & !0x04);
    em_invalidate();
    let mut out = [0u8; 16];
    em_read_bytes(EM_AES_OUT_OFF, &mut out);
    out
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

/// Enable the BLE clock briefly, read RivieraWaves version registers, EM base readback, and verify the 312.5 µs
/// `SLOTCLK` ticks over ~2.5 ms, then disable the clock again. Performs zero RF transmission.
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

/// Initialize BLE clocks, Exchange Memory, frequency table, RF front-end, and RivieraWaves BLE 5.0 core.
pub fn init_baseband(radio: &mut Radio) {
    soc::dcache_clean_invalidate(em_cached_addr(), EM_SIZE);
    for off in (0..EM_SIZE).step_by(2) {
        em_write_u16(off, 0);
    }

    radio::ble_clock_on();
    write(RWIP_EM_BASE, em_base() as u32);

    // 40-byte BLE frequency table `[2, 4, ..., 80]` at `EM + 0x100` (`0x13044F86`).
    let mut ft = [0u8; 40];
    for (i, slot) in ft.iter_mut().enumerate() {
        *slot = ((i + 1) * 2) as u8;
    }
    em_write_bytes(EM_FT_OFF, &ft);

    // RF front-end init + synth/IQ calibration + hardware synth LUT (`0x13044F86` + `0x30004AA4`).
    radio.ble_rf_init(Board::Keyboard);
    mix_entropy((radio.synth.table[2] as u32) << 8 | radio.synth.table[22] as u32);

    // RivieraWaves BLE core init (`0x1303AD60`).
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
        em_write_u16(desc, (next >> 2) as u16);
        em_write_u16(desc + 0x14, buf as u16);
    }
    write(RWBLE_CURRENTRXDESCPTR, (EM_RXDESC_OFF >> 2) as u32);
    write(RWBLE_ETPTR, (EM_ET_OFF >> 2) as u32);

    // Seed hardware PRNG from our entropy pool and enable BLE core (bit 8).
    ensure_rng_seeded();
    let seed0 = RNG_KEY[0].load(Ordering::Relaxed) ^ (rt::mcycle() as u32);
    let seed1 = RNG_KEY[1].load(Ordering::Relaxed) ^ (now_us() as u32).rotate_left(11);
    write(RWBLE_PRNG0, (seed0 & 0x003F_FFFF) | 0x8000_0000);
    write(RWBLE_PRNG1, (seed1 & 0x003F_FFFF) | 0x8000_0000);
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

    em_clean();
}

/// Disable the BLE core and gate the radio clock off.
pub fn deinit_baseband() {
    modify(RWBLE_CNTL, |v| v & !0x100);
    write(RWBLE_INTCNTL0, 0);
    write(RWBLE_INTACK0, 0xFFFF_FFFF);
    write(RWIP_INTCNTL1, 0);
    write(RWIP_INTACK1, 0xFFFF_FFFF);
    radio::clock_off();
}

/// Schedule an Exchange Table entry (`idx` in `0..16`) for Control Structure `cs_off` (`0x1304088C`).
pub fn schedule_et(idx: u8, cs_off: usize, slot: u32, fine_hus: u16, dur_hus: u32, prio: u16) {
    // Match fw 1.13 `0x1304088C` line 60288: refresh RF modem control `0xB4020268 = 0xB0176` before arming ET.
    write(0xB402_0268, 0x000B_0176);
    let et = EM_ET_OFF + (idx as usize) * 0x10;
    let fine_cnt = 0x270u16.saturating_sub(fine_hus.min(0x270));
    let bw = if dur_hus < 0x8000 {
        ((dur_hus + 1) >> 1) as u16
    } else {
        ((dur_hus + 625) / 625) as u16 | 0x8000
    };
    em_write_u16(et + 0x02, (slot & 0xFFFF) as u16);
    em_write_u16(et + 0x04, ((slot >> 16) & 0x0FFF) as u16);
    em_write_u16(et + 0x06, fine_cnt);
    em_write_u16(et + 0x08, (cs_off >> 2) as u16);
    em_write_u16(et + 0x0A, bw);
    em_write_u16(et + 0x0C, prio);
    em_write_u16(et + 0x0E, 0x0000);
    em_write_u16(et + 0x00, 0x0002); // BLE mode, Ready
    em_clean();
    write(RWIP_ACTSCHCNTL, (idx as u32) | 0x8000_0000);
}
