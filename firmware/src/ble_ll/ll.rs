//! BLE 4.2/5.0 Peripheral Link Layer on CEVA RivieraWaves baseband (`hw.rs`).
//!
//! Supports:
//! - Connectable undirected advertising (`ADV_IND`) with hardware-chained `SCAN_RSP` (T_IFS = 150 µs).
//! - `CONNECT_IND` parsing and Peripheral connection state (`CS1` format 3) with anchor-point resync and
//!   automatic RX window widening.
//! - Data channel TX/RX rings (3 TX descriptors + 6 RX descriptors, up to 251-byte payloads).
//! - Essential LL Control PDUs (`LL_CONNECTION_UPDATE_IND`, `LL_CHANNEL_MAP_IND`, `LL_TERMINATE_IND`,
//!   `LL_ENC_REQ/RSP`, `LL_START_ENC_REQ/RSP`, `LL_FEATURE_REQ/RSP`, `LL_VERSION_IND`, `LL_PING_REQ/RSP`,
//!   `LL_LENGTH_REQ/RSP`, `LL_PHY_REQ/RSP`, `LL_UNKNOWN_RSP`).
//! - Hardware AES-128 (`SK = AES(LTK, SKD)`) and hardware CCM encryption in `CS1`.

use crate::matrix::now_us;
use crate::radio::Radio;
use crate::soc::{read, write};

use super::hw::{
    self, EM_ADV_DATA_OFF, EM_ADV_TXDESC_OFF, EM_CONN_TXBUF_OFF, EM_CONN_TXBUF_STRIDE, EM_CONN_TXDESC_COUNT,
    EM_CONN_TXDESC_OFF, EM_CS0_OFF, EM_CS1_OFF, EM_RXDESC_COUNT, EM_RXDESC_OFF, EM_RXDESC_STRIDE, EM_SCANRSP_DATA_OFF,
    EM_SCANRSP_TXDESC_OFF, EM_TXDESC_STRIDE, HALF_SLOT_HUS, RWBLE_ERRORTYPESTAT, RWBLE_INTACK0, RWBLE_INTSTAT0,
    RWIP_ACTFIFOSTAT, RWIP_INTACK1, RWIP_INTSTAT1, RX_DELAY_1M_US, SLOT_MASK, abort_adv_et, abort_conn_et,
    aes128_encrypt, csprng_bytes16, em_clean, em_invalidate, em_read_bytes, em_read_u16, em_write_bytes, em_write_u16,
    normalize_time, read_slot_clock, schedule_et, slot_diff,
};

/// Single peripheral connection handle reported over HCI.
pub const CONN_HANDLE: u16 = 0x0040;

/// Advertising event duration in half-µs (3 channels × ~815 µs + 50 µs).
const ADV_DURATION_HALF_US: u32 = 3 * 0x65E + 100;

/// Master sleep clock accuracy table (ppm), indexed by 3-bit SCA field in `CONNECT_IND`.
const SCA_PPM: [u32; 8] = [500, 250, 150, 100, 75, 50, 30, 20];

// LL Control PDU opcodes (BLE Core Spec Vol 6 Part B §2.4.2).
const LL_CONNECTION_UPDATE_IND: u8 = 0x00;
const LL_CHANNEL_MAP_IND: u8 = 0x01;
const LL_TERMINATE_IND: u8 = 0x02;
const LL_ENC_REQ: u8 = 0x03;
const LL_ENC_RSP: u8 = 0x04;
const LL_START_ENC_REQ: u8 = 0x05;
const LL_START_ENC_RSP: u8 = 0x06;
const LL_UNKNOWN_RSP: u8 = 0x07;
const LL_FEATURE_REQ: u8 = 0x08;
const LL_FEATURE_RSP: u8 = 0x09;
const LL_PAUSE_ENC_REQ: u8 = 0x0A;
const LL_PAUSE_ENC_RSP: u8 = 0x0B;
const LL_VERSION_IND: u8 = 0x0C;
const LL_REJECT_IND: u8 = 0x0D;
const LL_SLAVE_FEATURE_REQ: u8 = 0x0E;
const LL_CONNECTION_PARAM_REQ: u8 = 0x0F;
const LL_CONNECTION_PARAM_RSP: u8 = 0x10;
const LL_REJECT_EXT_IND: u8 = 0x11;
const LL_PING_REQ: u8 = 0x12;
const LL_PING_RSP: u8 = 0x13;
const LL_LENGTH_REQ: u8 = 0x14;
const LL_LENGTH_RSP: u8 = 0x15;
const LL_PHY_REQ: u8 = 0x16;
const LL_PHY_RSP: u8 = 0x17;
const LL_PHY_UPDATE_IND: u8 = 0x18;

fn chm_used_channels(chm: &[u8; 5]) -> u32 {
    chm[0].count_ones()
        + chm[1].count_ones()
        + chm[2].count_ones()
        + chm[3].count_ones()
        + (chm[4] & 0x1F).count_ones()
}

fn valid_access_address(aa: u32) -> bool {
    // BLE Core Spec Vol 6 Part B §2.1.2: must not equal advertising AA (`0x8E89BED6`), all-0, or all-1,
    // and must not have all 4 octets equal.
    if aa == 0x8E89_BED6 || aa == 0 || aa == 0xFFFF_FFFF {
        return false;
    }
    let b = aa.to_le_bytes();
    !(b[0] == b[1] && b[1] == b[2] && b[2] == b[3])
}
/// Local LE supported features (8 bytes, little-endian):
/// bit 0: LE Encryption, bit 3: Slave-Initiated Features Exchange, bit 4: LE Ping,
/// bit 5: LE Data Packet Length Extension, bit 14: CSA #2.
pub const LOCAL_LE_FEATURES: [u8; 8] = [0x39, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

/// Events emitted from the Link Layer to the HCI layer (`hci.rs`).
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum LlEvent {
    None = 0,
    Connected {
        handle: u16,
        local_addr: [u8; 6],
        peer_addr_type: u8,
        peer_addr: [u8; 6],
        interval: u16,
        latency: u16,
        timeout: u16,
    },
    Disconnected {
        handle: u16,
        reason: u8,
    },
    LtkRequest {
        handle: u16,
        rand: [u8; 8],
        ediv: u16,
    },
    EncryptionChange {
        handle: u16,
        status: u8,
        enabled: u8,
    },
    AclRx {
        handle: u16,
        llid: u8,
        len: u8,
        data: [u8; 255],
    },
}

/// Pending connection parameter update from `LL_CONNECTION_UPDATE_IND`.
#[derive(Clone, Copy)]
struct PendingConnUpdate {
    instant: u16,
    win_size_hs: u32,
    win_offset_hs: u32,
    interval_hs: u32,
    latency: u16,
    timeout_hs: u32,
}

/// Pending channel map update from `LL_CHANNEL_MAP_IND`.
#[derive(Clone, Copy)]
struct PendingChMap {
    instant: u16,
    chm: [u8; 5],
}

/// Software TX queue entry (LL Control or ACL fragment).
#[derive(Clone, Copy)]
struct TxItem {
    llid: u8,
    len: u8,
    /// Number of host ACL link credits to return via `Num_Of_Completed_Packets` when `TXDONE` completes
    /// (`1` on the final LL fragment of an HCI ACL packet, `0` on intermediate fragments and LL control PDUs).
    acl_credit: u8,
    data: [u8; 251],
}

impl TxItem {
    const ZERO: Self = Self { llid: 0, len: 0, acl_credit: 0, data: [0; 251] };
}

// Sized to hold all 3 host ACL credits (fragmented up to 10 × 27 B before DLE or 3 × 251 B with DLE)
// plus concurrent LL Control PDUs (`LL_FEATURE_RSP`, `LL_VERSION_IND`, `LL_LENGTH_RSP`, `LL_ENC_RSP`, etc.).
const TX_QUEUE_CAP: usize = 16;
const EV_QUEUE_CAP: usize = 8;

/// Encryption handshake state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EncState {
    Off,
    WaitHostLtk,
    WaitPeerStartEncRsp,
    WaitPeerPauseEncRsp,
    Active,
}

/// Active connection parameters and timing state.
struct ConnState {
    anchor_slot: u32,
    anchor_fine: u16,
    last_rx_slot: u32,
    interval_hs: u32,
    latency: u16,
    timeout_hs: u32,
    win_widen_hs: u32,
    master_sca_ppm: u32,
    ch_sel: u8,
    hop: u8,
    event_cnt: u16,
    established: bool,
    rx_in_event: bool,
    version_sent: bool,
    max_tx_octets: u8,
    tx_enc: bool,
    rx_enc: bool,
    enc_state: EncState,
    skd: [u8; 16],
    iv: [u8; 8],
    tx_head: usize,
    tx_in_flight: usize,
    tx_in_flight_credits: [u8; EM_CONN_TXDESC_COUNT],
    pending_update: Option<PendingConnUpdate>,
    pending_chm: Option<PendingChMap>,
    disconnect_after_tx: Option<(u8, u8)>, // (air_reason, host_reason)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Off = 0,
    Idle = 1,
    Advertising = 2,
    Connected = 3,
}
pub struct BleLl {
    pub mode: Mode,
    pub want_adv: bool,
    pub addr: [u8; 6],
    pub adv_data: [u8; 31],
    pub adv_data_len: usize,
    pub scan_rsp_data: [u8; 31],
    pub scan_rsp_len: usize,
    pub adv_interval_hs: u32,
    pub adv_ch_map: u8,
    pub own_addr_random: bool,
    pub et_idx: u8,
    pub active_et: Option<(u8, u8)>,
    pub rx_idx: usize,
    pub next_slot: u32,
    pub pending_completed_acl: u16,
    pub adv_scheduled: u32,
    pub adv_events: u32,
    pub conn_events: u32,
    pub conn_sync_ok: u32,
    pub conn_sync_err: u32,
    pub conn_skips: u32,
    pub conn_rx_packets: u32,
    pub rx_packets: u32,
    pub tx_packets: u32,
    pub last_intstat1: u32,
    pub last_intstat0: u32,
    pub last_fifostat: u32,
    pub last_errstat: u32,
    pub last_rx_hdr: u16,
    pub last_rx_stat: u16,
    pub connect_ind_seen: u32,
    pub connect_ind_ok: u32,
    pub connect_ind_rej: u8,
    pub last_disc_reason: u8,
    pub last_ll_op: u8,
    pub rx_ring: [(u16, u16); 8],
    pub rx_ring_pos: u8,
    pub last_anchor_delta: i32,
    pub max_anchor_delta: i32,
    pub ch_ok: [u16; 37],
    pub ch_err: [u16; 37],
    pub last_rssi: u8,
    pub min_rssi: u8,
    pub max_rssi: u8,
    pub err_sync: u32,
    pub err_crc: u32,
    pub err_time: u32,
    pub err_len: u32,
    pub err_mic: u32,
    conn: Option<ConnState>,
    // Software TX queue (LL control + ACL; backing array in `.bss`)
    tx_q_head: usize,
    tx_q_len: usize,
    // Event queue to HCI (backing array in `.bss`)
    ev_q_head: usize,
    ev_q_len: usize,
}

static mut TX_Q_POOL: [TxItem; TX_QUEUE_CAP] = [TxItem::ZERO; TX_QUEUE_CAP];
static mut EV_Q_POOL: [LlEvent; EV_QUEUE_CAP] = [LlEvent::None; EV_QUEUE_CAP];

impl BleLl {
    pub const fn new() -> Self {
        Self {
            mode: Mode::Off,
            want_adv: false,
            addr: [0; 6],
            adv_data: [0; 31],
            adv_data_len: 0,
            scan_rsp_data: [0; 31],
            scan_rsp_len: 0,
            adv_interval_hs: 0,
            adv_ch_map: 0,
            own_addr_random: false,
            et_idx: 0,
            active_et: None,
            rx_idx: 0,
            next_slot: 0,
            pending_completed_acl: 0,
            adv_scheduled: 0,
            adv_events: 0,
            conn_events: 0,
            conn_sync_ok: 0,
            conn_sync_err: 0,
            conn_skips: 0,
            conn_rx_packets: 0,
            rx_packets: 0,
            tx_packets: 0,
            last_intstat1: 0,
            last_intstat0: 0,
            last_fifostat: 0,
            last_errstat: 0,
            last_rx_hdr: 0,
            last_rx_stat: 0,
            connect_ind_seen: 0,
            connect_ind_ok: 0,
            connect_ind_rej: 0,
            last_disc_reason: 0,
            last_ll_op: 0,
            last_anchor_delta: 0,
            max_anchor_delta: 0,
            ch_ok: [0; 37],
            ch_err: [0; 37],
            last_rssi: 0,
            min_rssi: 0xFF,
            max_rssi: 0,
            err_sync: 0,
            err_crc: 0,
            err_time: 0,
            err_len: 0,
            err_mic: 0,
            rx_ring: [(0, 0); 8],
            rx_ring_pos: 0,
            conn: None,
            tx_q_head: 0,
            tx_q_len: 0,
            ev_q_head: 0,
            ev_q_len: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.mode != Mode::Off
    }

    pub fn clear_ch_stats(&mut self) {
        self.ch_ok = [0; 37];
        self.ch_err = [0; 37];
        self.last_rssi = 0;
        self.min_rssi = 0xFF;
        self.max_rssi = 0;
        self.err_sync = 0;
        self.err_crc = 0;
        self.err_time = 0;
        self.err_len = 0;
        self.err_mic = 0;
    }

    /// Bring up the RivieraWaves baseband + RF front-end (stays Idle until advertising is enabled).
    pub fn start_baseband(&mut self, radio: &mut Radio) {
        if self.addr == [0; 6] {
            self.addr = hw::default_addr();
            self.own_addr_random = true;
        }
        if self.adv_interval_hs == 0 {
            self.adv_interval_hs = 320;
        }
        if self.adv_ch_map == 0 {
            self.adv_ch_map = 0x07;
        }
        self.et_idx = 0;
        self.active_et = None;
        self.rx_idx = 0;
        self.pending_completed_acl = 0;
        self.adv_scheduled = 0;
        self.adv_events = 0;
        self.conn_events = 0;
        self.conn_sync_ok = 0;
        self.conn_sync_err = 0;
        self.conn_skips = 0;
        self.conn_rx_packets = 0;
        self.rx_packets = 0;
        self.tx_packets = 0;
        self.last_intstat1 = 0;
        self.last_intstat0 = 0;
        self.last_fifostat = 0;
        self.last_errstat = 0;
        self.last_rx_hdr = 0;
        self.last_rx_stat = 0;
        self.conn = None;
        self.clear_tx_queue();
        self.clear_ev_queue();

        hw::init_baseband(radio);
        self.mode = Mode::Idle;
        if self.want_adv {
            self.set_adv_enable(true);
        }
    }

    /// Flush any leftover `RXDONE` descriptors in the hardware RX ring so stale PDUs never cross mode boundaries.
    fn flush_rx_ring(&mut self) {
        em_invalidate();
        for _ in 0..EM_RXDESC_COUNT {
            let desc = EM_RXDESC_OFF + self.rx_idx * EM_RXDESC_STRIDE;
            let ptr_word = em_read_u16(desc);
            if ptr_word & 0x8000 == 0 {
                break;
            }
            em_write_u16(desc, ptr_word & 0x7FFF);
            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
        }
        em_clean();
    }

    /// Return all queued/in-flight host ACL credits before tearing down `conn` / `tx_q`.
    fn reclaim_all_acl_credits(&mut self) {
        let mut credits = 0u16;
        if let Some(c) = &mut self.conn {
            for slot in &mut c.tx_in_flight_credits {
                credits = credits.saturating_add(*slot as u16);
                *slot = 0;
            }
            c.tx_in_flight = 0;
        }
        while let Some(item) = self.pop_tx() {
            credits = credits.saturating_add(item.acl_credit as u16);
        }
        self.pending_completed_acl = self.pending_completed_acl.saturating_add(credits);
    }

    fn terminate_conn_now(&mut self, reason: u8) {
        if let Some((idx, 3)) = self.active_et.take() {
            abort_conn_et(Some(idx));
        }
        self.reclaim_all_acl_credits();
        self.last_disc_reason = reason;
        self.conn = None;
        self.mode = Mode::Idle;
        self.flush_rx_ring();
        self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason });
    }

    /// Reset Link Layer state for `HCI_Reset` (`0x0C03`).
    pub fn hci_reset(&mut self) {
        self.want_adv = false;
        if self.mode == Mode::Off {
            return;
        }
        match self.active_et.take() {
            Some((idx, 2)) => abort_adv_et(Some(idx)),
            Some((idx, 3)) => abort_conn_et(Some(idx)),
            _ => {}
        }
        self.conn = None;
        self.mode = Mode::Idle;
        self.pending_completed_acl = 0;
        self.clear_tx_queue();
        self.clear_ev_queue();
        self.flush_rx_ring();
    }

    /// Stop all BLE activity and gate off the radio clock.
    pub fn stop(&mut self) {
        if self.mode == Mode::Off {
            return;
        }
        let was_conn = self.mode == Mode::Connected;
        if was_conn {
            self.reclaim_all_acl_credits();
        } else {
            self.clear_tx_queue();
        }
        self.active_et = None;
        self.mode = Mode::Off;
        self.conn = None;
        hw::deinit_baseband();
        if was_conn {
            self.last_disc_reason = 0x16;
            self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason: 0x16 });
        }
    }

    /// Microseconds until the next scheduled BLE advertising/connection activity (`None` when Off/Idle).
    pub fn next_deadline_us(&self) -> Option<i32> {
        match self.mode {
            Mode::Advertising | Mode::Connected => {
                let (now_slot, fine_hus) = read_slot_clock();
                let ds = slot_diff(self.next_slot, now_slot);
                Some((ds.saturating_mul(625) - fine_hus as i32) / 2)
            }
            Mode::Off | Mode::Idle => None,
        }
    }

    /// Active connection parameters `(interval_hs, latency, ch_sel, rx_win_us)` for diagnostics.
    pub fn conn_diag(&self) -> Option<(u32, u16, u8, u16)> {
        self.conn.as_ref().map(|c| (c.interval_hs, c.latency, c.ch_sel, em_read_u16(EM_CS1_OFF + 0x1E)))
    }

    /// Active connection channel map (`CHMAP0..2`) and `event_cnt` for diagnostics.
    pub fn conn_chm_diag(&self) -> (u16, u16, u16, u16) {
        let evc = self.conn.as_ref().map(|c| c.event_cnt).unwrap_or(0);
        (
            em_read_u16(EM_CS1_OFF + 0x2E),
            em_read_u16(EM_CS1_OFF + 0x30),
            em_read_u16(EM_CS1_OFF + 0x32) & 0x1F,
            evc,
        )
    }

    pub fn set_random_addr(&mut self, addr: [u8; 6]) {
        self.addr = addr;
        if self.mode == Mode::Advertising {
            self.program_adv_cs();
        }
    }

    pub fn set_adv_params(&mut self, interval_625: u16, own_addr_random: bool, ch_map: u8) {
        // Convert 625 µs slots to 312.5 µs half-slots (clamped to 20 ms .. 4 s).
        self.adv_interval_hs = (interval_625 as u32).saturating_mul(2).clamp(64, 12_800);
        self.own_addr_random = own_addr_random;
        let mask = ch_map & 0x07;
        self.adv_ch_map = if mask != 0 { mask } else { 0x07 };
        if self.mode == Mode::Advertising {
            self.program_adv_cs();
        }
    }

    pub fn set_adv_data(&mut self, data: &[u8]) {
        let n = data.len().min(31);
        self.adv_data[..n].copy_from_slice(&data[..n]);
        self.adv_data_len = n;
        if self.mode == Mode::Advertising {
            self.program_adv_descriptors();
        }
    }

    pub fn set_scan_rsp_data(&mut self, data: &[u8]) {
        let n = data.len().min(31);
        self.scan_rsp_data[..n].copy_from_slice(&data[..n]);
        self.scan_rsp_len = n;
        if self.mode == Mode::Advertising {
            self.program_adv_descriptors();
        }
    }

    /// Convenience helper for `ble adv [NAME]` console test: sets Flags + Complete Local Name and starts advertising.
    pub fn start_console_adv(&mut self, radio: &mut Radio, name: &[u8]) {
        self.start_baseband(radio);
        let mut adv = [0u8; 31];
        adv[0] = 2;
        adv[1] = 0x01; // Flags
        adv[2] = 0x06; // LE General Discoverable | BR/EDR Not Supported
        let max_name = name.len().min(31 - 5);
        adv[3] = (max_name + 1) as u8;
        adv[4] = 0x09; // Complete Local Name
        adv[5..5 + max_name].copy_from_slice(&name[..max_name]);
        self.set_adv_data(&adv[..5 + max_name]);
        // Put the same Complete Local Name in SCAN_RSP so active scanners get a valid reply at T_IFS.
        let mut rsp = [0u8; 31];
        rsp[0] = (max_name + 1) as u8;
        rsp[1] = 0x09;
        rsp[2..2 + max_name].copy_from_slice(&name[..max_name]);
        self.set_scan_rsp_data(&rsp[..2 + max_name]);
        self.set_adv_enable(true);
    }

    /// Enable or disable `ADV_IND` advertising (called by HCI `LE_Set_Advertising_Enable` or console).
    pub fn set_adv_enable(&mut self, enable: bool) {
        self.want_adv = enable;
        if self.mode == Mode::Off {
            return;
        }
        if !enable {
            if self.mode == Mode::Advertising {
                if let Some((idx, 2)) = self.active_et.take() {
                    abort_adv_et(Some(idx));
                }
                self.mode = Mode::Idle;
                self.flush_rx_ring();
            }
            return;
        }
        if self.mode == Mode::Connected || self.mode == Mode::Advertising {
            return;
        }
        self.flush_rx_ring();
        self.program_adv_descriptors();
        self.program_adv_cs();
        let (now_slot, _) = read_slot_clock();
        self.next_slot = now_slot.wrapping_add(16) & SLOT_MASK;
        self.mode = Mode::Advertising;
        self.schedule_adv(self.next_slot);
    }

    /// Peek whether any LL -> HCI event or completed-ACL count is waiting.
    pub fn has_pending_c2h(&self) -> bool {
        self.pending_completed_acl > 0 || self.ev_q_len > 0
    }

    /// True if an Exchange Table entry is currently armed in RivieraWaves hardware.
    pub fn is_et_armed(&self) -> bool {
        self.active_et.is_some()
    }

    pub fn take_completed_acl(&mut self) -> u16 {
        let n = self.pending_completed_acl;
        self.pending_completed_acl = 0;
        n
    }

    /// Pop the next LL → HCI event.
    pub fn pop_event(&mut self) -> Option<LlEvent> {
        if self.ev_q_len == 0 {
            return None;
        }
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `BleLl` instance.
        let ev_q = unsafe { &mut *(&raw mut EV_Q_POOL) };
        let ev = core::mem::replace(&mut ev_q[self.ev_q_head], LlEvent::None);
        self.ev_q_head = (self.ev_q_head + 1) % EV_QUEUE_CAP;
        self.ev_q_len -= 1;
        match ev {
            LlEvent::None => None,
            other => Some(other),
        }
    }

    fn push_event(&mut self, ev: LlEvent) {
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `BleLl` instance.
        let ev_q = unsafe { &mut *(&raw mut EV_Q_POOL) };
        if self.ev_q_len >= EV_QUEUE_CAP {
            // Never lose a critical lifecycle event (`Connected`, `Disconnected`, `LtkRequest`, `EncryptionChange`):
            // overwrite the oldest `AclRx` entry if the queue was filled by a burst of data packets.
            if !matches!(ev, LlEvent::AclRx { .. }) {
                for off in 0..self.ev_q_len {
                    let idx = (self.ev_q_head + off) % EV_QUEUE_CAP;
                    if matches!(ev_q[idx], LlEvent::AclRx { .. }) {
                        ev_q[idx] = ev;
                        return;
                    }
                }
            }
            return;
        }
        let idx = (self.ev_q_head + self.ev_q_len) % EV_QUEUE_CAP;
        ev_q[idx] = ev;
        self.ev_q_len += 1;
    }

    fn clear_ev_queue(&mut self) {
        self.ev_q_head = 0;
        self.ev_q_len = 0;
    }

    fn clear_tx_queue(&mut self) {
        self.tx_q_head = 0;
        self.tx_q_len = 0;
    }

    fn push_tx(&mut self, llid: u8, data: &[u8], acl_credit: u8) -> bool {
        if self.tx_q_len >= TX_QUEUE_CAP || data.len() > 251 {
            return false;
        }
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `BleLl` instance.
        let tx_q = unsafe { &mut *(&raw mut TX_Q_POOL) };
        let idx = (self.tx_q_head + self.tx_q_len) % TX_QUEUE_CAP;
        let slot = &mut tx_q[idx];
        slot.llid = llid;
        slot.len = data.len() as u8;
        slot.acl_credit = acl_credit;
        slot.data[..data.len()].copy_from_slice(data);
        self.tx_q_len += 1;
        true
    }

    fn pop_tx(&mut self) -> Option<TxItem> {
        if self.tx_q_len == 0 {
            return None;
        }
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `BleLl` instance.
        let tx_q = unsafe { &*(&raw const TX_Q_POOL) };
        let item = tx_q[self.tx_q_head];
        self.tx_q_head = (self.tx_q_head + 1) % TX_QUEUE_CAP;
        self.tx_q_len -= 1;
        Some(item)
    }

    /// Queue an HCI ACL TX packet (`pb`: 0 or 2 = start -> LLID 2; 1 = continuation -> LLID 1),
    /// fragmenting across the peer's negotiated `max_tx_octets` (`27..=251`, BLE Vol 6 Part B §4.5.10)
    /// and returning the host's ACL link credit only after the final fragment completes (or immediately if dropped).
    pub fn queue_acl_tx(&mut self, pb: u8, payload: &[u8]) -> bool {
        let Some(c) = &self.conn else {
            self.pending_completed_acl = self.pending_completed_acl.saturating_add(1);
            return false;
        };
        if self.mode != Mode::Connected {
            self.pending_completed_acl = self.pending_completed_acl.saturating_add(1);
            return false;
        }
        let max_frag = (c.max_tx_octets as usize).clamp(27, 251);
        let first_llid = if pb == 1 { 1 } else { 2 };
        if payload.is_empty() {
            if !self.push_tx(first_llid, &[], 1) {
                self.pending_completed_acl = self.pending_completed_acl.saturating_add(1);
                return false;
            }
            self.pump_conn_tx();
            return true;
        }
        let n_frags = payload.len().div_ceil(max_frag);
        if self.tx_q_len + n_frags > TX_QUEUE_CAP {
            // Return the host's link credit immediately so `trouble-host` never deadlocks on `link_credits == 0`.
            self.pending_completed_acl = self.pending_completed_acl.saturating_add(1);
            return false;
        }
        for (i, chunk) in payload.chunks(max_frag).enumerate() {
            let llid = if i == 0 { first_llid } else { 1 };
            let credit = if i + 1 == n_frags { 1 } else { 0 };
            let _ = self.push_tx(llid, chunk, credit);
        }
        self.pump_conn_tx();
        true
    }

    /// Host-initiated disconnect (`HCI Disconnect`): sends `air_reason` over the air and reports `0x16`
    /// (`Connection Terminated By Local Host`) in `Disconnection Complete`.
    pub fn disconnect(&mut self, air_reason: u8) -> bool {
        if self.mode != Mode::Connected {
            return false;
        }
        if self.push_tx(3, &[LL_TERMINATE_IND, air_reason], 0) {
            self.pump_conn_tx();
            if let Some(c) = &mut self.conn {
                c.disconnect_after_tx = Some((air_reason, 0x16));
            }
        } else {
            self.terminate_conn_now(0x16);
        }
        true
    }

    /// Host reply to `LE_Long_Term_Key_Request` (positive): compute `SK`, load `CS1`, start encryption.
    pub fn ltk_reply(&mut self, ltk: &[u8; 16]) {
        let Some(c) = &mut self.conn else {
            return;
        };
        if c.enc_state != EncState::WaitHostLtk {
            return;
        }
        let sk = aes128_encrypt(ltk, &c.skd);
        // Load SK (reversed bytes) and IV into CS1, zero TX/RX CCM packet counters (`0x1303F108`).
        for i in (0..16).step_by(2) {
            let hi = sk[15 - i - 1];
            let lo = sk[15 - i];
            em_write_u16(EM_CS1_OFF + 0x38 + i, u16::from_le_bytes([lo, hi]));
        }
        for i in (0..8).step_by(2) {
            em_write_u16(EM_CS1_OFF + 0x48 + i, u16::from_le_bytes([c.iv[i], c.iv[i + 1]]));
        }
        for off in (0x50..0x5C).step_by(2) {
            em_write_u16(EM_CS1_OFF + off, 0);
        }
        // Enable RX encryption first (CS1 `+0x02` bit 1), then queue unencrypted `LL_START_ENC_REQ`.
        let link = em_read_u16(EM_CS1_OFF + 0x02) | 0x0002;
        em_write_u16(EM_CS1_OFF + 0x02, link);
        em_clean();
        c.rx_enc = true;
        c.enc_state = EncState::WaitPeerStartEncRsp;
        let _ = self.push_tx(3, &[LL_START_ENC_REQ], 0);
        self.pump_conn_tx();
    }

    /// Host reply to `LE_Long_Term_Key_Request` (negative): reject encryption.
    pub fn ltk_negative_reply(&mut self) {
        if let Some(c) = &mut self.conn {
            c.enc_state = EncState::Off;
        }
        let _ = self.push_tx(3, &[LL_REJECT_IND, 0x06], 0); // 0x06 = PIN or Key Missing
        self.pump_conn_tx();
    }

    /// Program `ADV_IND` (`EM + 0x410`) chained to `SCAN_RSP` (`EM + 0x420`), matching `0x1303BEC6`.
    fn program_adv_descriptors(&self) {
        em_write_bytes(EM_ADV_DATA_OFF, &self.adv_data[..self.adv_data_len]);
        em_write_bytes(EM_SCANRSP_DATA_OFF, &self.scan_rsp_data[..self.scan_rsp_len]);

        // ADV_IND (`ADV_IND` is scannable: bit 5 = 1) MUST always chain a `SCAN_RSP` descriptor (`0x1303BEC6` lines
        // 129–155): otherwise RivieraWaves raises `ERRORINT` `0x4` (`UNDERRUN`) on `SCAN_REQ` and halts the event.
        let txadd: u16 = if self.own_addr_random { 1 << 6 } else { 0 };
        let adv_hdr: u16 = (((self.adv_data_len + 6) as u16) << 8) | txadd | (1 << 5) | 0x00;
        em_write_u16(EM_ADV_TXDESC_OFF, (EM_SCANRSP_TXDESC_OFF >> 2) as u16);
        em_write_u16(EM_ADV_TXDESC_OFF + 2, adv_hdr);
        em_write_u16(EM_ADV_TXDESC_OFF + 4, EM_ADV_DATA_OFF as u16);

        let rsp_hdr: u16 = (((self.scan_rsp_len + 6) as u16) << 8) | txadd | 0x04;
        em_write_u16(EM_SCANRSP_TXDESC_OFF, (EM_ADV_TXDESC_OFF >> 2) as u16);
        em_write_u16(EM_SCANRSP_TXDESC_OFF + 2, rsp_hdr);
        em_write_u16(EM_SCANRSP_TXDESC_OFF + 4, if self.scan_rsp_len > 0 { EM_SCANRSP_DATA_OFF as u16 } else { 0 });
        em_clean();
    }

    fn program_adv_cs(&self) {
        em_write_u16(EM_CS0_OFF + 0x00, 4); // CNTL: format 4 = legacy advertiser
        let link_txadd: u16 = if self.own_addr_random { 0x0021 } else { 0x0020 };
        em_write_u16(EM_CS0_OFF + 0x02, link_txadd); // LINK: id=0, bit5=1, txadd
        em_write_u16(EM_CS0_OFF + 0x04, 0x0000);
        em_write_u16(EM_CS0_OFF + 0x06, 0x0000); // 1M PHY
        em_write_u16(EM_CS0_OFF + 0x08, u16::from_le_bytes([self.addr[0], self.addr[1]]));
        em_write_u16(EM_CS0_OFF + 0x0A, u16::from_le_bytes([self.addr[2], self.addr[3]]));
        em_write_u16(EM_CS0_OFF + 0x0C, u16::from_le_bytes([self.addr[4], self.addr[5]]));
        em_write_u16(EM_CS0_OFF + 0x0E, 0xBED6);
        em_write_u16(EM_CS0_OFF + 0x10, 0x8E89);
        em_write_u16(EM_CS0_OFF + 0x12, 0x5555);
        em_write_u16(EM_CS0_OFF + 0x14, 0x0055);
        em_write_u16(EM_CS0_OFF + 0x16, 0x0000);
        em_write_u16(EM_CS0_OFF + 0x18, 0xF100);
        em_write_u16(EM_CS0_OFF + 0x1A, 0x0017);
        em_write_u16(EM_CS0_OFF + 0x24, (EM_ADV_TXDESC_OFF >> 2) as u16);
        em_write_u16(EM_CS0_OFF + 0x32, (self.adv_ch_map as u16 & 0x07) << 5); // ch 37, 38, 39
        em_write_u16(EM_CS0_OFF + 0x34, 0x0000);
        em_write_u16(EM_CS0_OFF + 0x36, 0x0000);
        em_clean();
    }

    fn schedule_adv(&mut self, slot: u32) {
        // Clear TXDONE (bit 15) on both ADV_IND and SCAN_RSP descriptors.
        em_write_u16(EM_ADV_TXDESC_OFF, em_read_u16(EM_ADV_TXDESC_OFF) & 0x7FFF);
        em_write_u16(EM_SCANRSP_TXDESC_OFF, em_read_u16(EM_SCANRSP_TXDESC_OFF) & 0x7FFF);
        let idx = self.et_idx;
        schedule_et(idx, EM_CS0_OFF, slot, 0, ADV_DURATION_HALF_US, 0x0F00);
        self.active_et = Some((idx, Mode::Advertising as u8));
        self.et_idx = (idx + 1) & 0x0F;
        self.adv_scheduled = self.adv_scheduled.wrapping_add(1);
    }

    /// Enter Connected state from a received `CONNECT_IND` PDU (`0x1303BC5E` + `0x1303E536`).
    fn enter_connection(&mut self, rx_hdr: u16, rx_clk: u32, rx_fcnt: u16, pdu: &[u8; 34]) {
        let peer_addr_type = ((rx_hdr >> 6) & 1) as u8;
        let ch_sel = ((rx_hdr >> 5) & 1) as u8;
        // Verify AdvA (`pdu[6..12]`) matches our own address (`BLE 5.0 Vol 6 Part B §4.4.2.3`);
        // otherwise ignore CONNECT_IND targeted at a neighboring BLE device.
        if pdu[6..12] != self.addr {
            self.connect_ind_rej = 1;
            return;
        }
        let mut peer_addr = [0u8; 6];
        peer_addr.copy_from_slice(&pdu[0..6]);
        let aa_lo = u16::from_le_bytes([pdu[12], pdu[13]]);
        let aa_hi = u16::from_le_bytes([pdu[14], pdu[15]]);
        let aa = (aa_lo as u32) | ((aa_hi as u32) << 16);
        let crc_lo = u16::from_le_bytes([pdu[16], pdu[17]]);
        let crc_hi = pdu[18] as u16;
        let win_size = pdu[19] as u16;
        let win_offset = u16::from_le_bytes([pdu[20], pdu[21]]);
        let interval = u16::from_le_bytes([pdu[22], pdu[23]]);
        let latency = u16::from_le_bytes([pdu[24], pdu[25]]);
        let timeout = u16::from_le_bytes([pdu[26], pdu[27]]);
        let mut chm = [pdu[28], pdu[29], pdu[30], pdu[31], pdu[32] & 0x1F];
        let hop = pdu[33] & 0x1F;
        let sca = (pdu[33] >> 5) & 0x07;

        // Validate full BLE Core Spec Vol 6 Part B §4.5.1 / §2.3.3.1 bounds (`0x1303BC5E` lines 120–122).
        if !valid_access_address(aa)
            || !(6..=3200).contains(&interval)
            || latency > 499
            || !(10..=3200).contains(&timeout)
            || win_size == 0
            || win_size > 8.min(interval)
            || win_offset > interval
            || !(5..=16).contains(&hop)
            || chm_used_channels(&chm) < 2
            || (latency as u32 + 1) * (interval as u32) >= (timeout as u32) * 4
        {
            self.connect_ind_rej = 2;
            return;
        }
        chm[4] &= 0x1F;
        self.connect_ind_ok = self.connect_ind_ok.wrapping_add(1);
        // Convert CONNECT_IND RX timestamp to packet-start time, then center on transmitWindow
        // (`1.25 ms + win_offset + win_size / 2`, as fw 1.13 `0x1303E536` line 491).
        let rx_fine_hus = (0x270i32 - (rx_fcnt & 0x3FF) as i32) - 2 * RX_DELAY_1M_US;
        let (rx_slot, rx_fine) = normalize_time(rx_clk, rx_fine_hus);
        let (base_slot, base_fine) = normalize_time(rx_slot, rx_fine as i32 + 704);
        let anchor_slot = base_slot.wrapping_add(4 + (win_offset as u32) * 4 + (win_size as u32) * 2) & SLOT_MASK;

        // Initialize 3 Connection TX descriptors ring at `EM_CONN_TXDESC_OFF` (`0x1303E536` line 444).
        for i in 0..EM_CONN_TXDESC_COUNT {
            let desc = EM_CONN_TXDESC_OFF + i * EM_TXDESC_STRIDE;
            let next = EM_CONN_TXDESC_OFF + ((i + 1) % EM_CONN_TXDESC_COUNT) * EM_TXDESC_STRIDE;
            em_write_u16(desc, ((next >> 2) as u16) | 0x8000); // TXDONE=1 (idle)
            em_write_u16(desc + 2, 0);
            em_write_u16(desc + 4, (EM_CONN_TXBUF_OFF + i * EM_CONN_TXBUF_STRIDE) as u16);
        }

        // Initialize Control Structure 1 (`EM_CS1_OFF`) for Peripheral connection (`0x1303E536`).
        for off in (0..0x74).step_by(2) {
            em_write_u16(EM_CS1_OFF + off, 0);
        }
        em_write_u16(EM_CS1_OFF + 0x00, 3); // CNTL: format 3 = Peripheral connection
        em_write_u16(EM_CS1_OFF + 0x02, (1 << 8) | 0x20); // LINK: id=1, bit5=1
        em_write_u16(EM_CS1_OFF + 0x06, 0x1100); // TXRXPHY: 1M PHY
        em_write_u16(EM_CS1_OFF + 0x0E, aa_lo);
        em_write_u16(EM_CS1_OFF + 0x10, aa_hi);
        em_write_u16(EM_CS1_OFF + 0x12, crc_lo);
        em_write_u16(EM_CS1_OFF + 0x14, crc_hi);
        em_write_u16(
            EM_CS1_OFF + 0x18,
            0x8000 | ((ch_sel as u16) << 13) | ((hop as u16 & 0x1F) << 8),
        );
        em_write_u16(EM_CS1_OFF + 0x1A, 0x0017); // TX power
        em_write_u16(EM_CS1_OFF + 0x1E, 0x000E);
        em_write_u16(EM_CS1_OFF + 0x24, (EM_CONN_TXDESC_OFF >> 2) as u16); // ACLTXDESCPTR
        // MAXEVTIME (`+0x2A`) and MIN/MAX slot limit (`+0x2C`, fw 1.13 `0x1303CF52` lines 56570-56572):
        // MUST be non-zero or RivieraWaves aborts the connection event after 0 slots (cutting off back-to-back TX/RX
        // and forcing 1 packet per event)! Set to `(interval_hs / 2).saturating_sub(4).max(4)` slots.
        let max_ev_slots = ((interval as u32) * 2).saturating_sub(4).max(4) as u16;
        em_write_u16(EM_CS1_OFF + 0x2A, max_ev_slots);
        em_write_u16(EM_CS1_OFF + 0x2C, max_ev_slots);
        em_write_u16(EM_CS1_OFF + 0x2E, u16::from_le_bytes([chm[0], chm[1]]));
        em_write_u16(EM_CS1_OFF + 0x30, u16::from_le_bytes([chm[2], chm[3]]));
        em_write_u16(EM_CS1_OFF + 0x32, (chm[4] & 0x1F) as u16);
        em_write_u16(EM_CS1_OFF + 0x34, 251); // RXMAXBUF = 251
        em_write_u16(EM_CS1_OFF + 0x36, 0);
        em_write_u16(EM_CS1_OFF + 0x5C, 0); // EVT_CNT (`0x1B4 - 0x158 = 0x5C`, fw 1.13 `0x1303D504`)
        em_clean();
        if let Some((idx, 2)) = self.active_et.take() {
            abort_adv_et(Some(idx));
        }

        let interval_hs = (interval as u32) * 4;
        let timeout_hs = (timeout as u32) * 32;
        let win_widen_hs = (win_size as u32) * 4;
        self.clear_tx_queue();
        self.flush_rx_ring();
        self.conn = Some(ConnState {
            anchor_slot,
            anchor_fine: base_fine,
            last_rx_slot: rx_slot,
            interval_hs,
            latency,
            timeout_hs,
            win_widen_hs,
            master_sca_ppm: SCA_PPM[sca as usize],
            ch_sel,
            hop,
            event_cnt: 0,
            established: false,
            rx_in_event: false,
            version_sent: false,
            max_tx_octets: 27, // BLE default 27 B until DLE `LL_LENGTH_REQ`/`RSP` completes
            tx_enc: false,
            rx_enc: false,
            enc_state: EncState::Off,
            skd: [0; 16],
            iv: [0; 8],
            tx_head: 0,
            tx_in_flight: 0,
            tx_in_flight_credits: [0; EM_CONN_TXDESC_COUNT],
            pending_update: None,
            pending_chm: None,
            disconnect_after_tx: None,
        });
        self.want_adv = false;
        self.mode = Mode::Connected;
        self.push_event(LlEvent::Connected {
            handle: CONN_HANDLE,
            local_addr: self.addr,
            peer_addr_type,
            peer_addr,
            interval,
            latency,
            timeout,
        });
        // Proactively offer Data Length Extension (`251` octets / `2120 µs`) so capable centrals upgrade immediately
        // while non-DLE centrals stay safely at `max_tx_octets = 27`.
        let dle_req = [LL_LENGTH_REQ, 251, 0, 0x48, 0x08, 251, 0, 0x48, 0x08];
        let _ = self.push_tx(3, &dle_req, 0);
        self.pump_conn_tx();
        self.schedule_conn_event();
    }

    /// Schedule the next peripheral connection event on `CS1` (`0x1303D7A4`).
    fn schedule_conn_event(&mut self) {
        let Some(c) = &mut self.conn else {
            return;
        };
        // Defensive lower bound so `interval_hs` can never be 0 even if corrupted.
        let min_step_hs = c.interval_hs.max(24);
        c.interval_hs = min_step_hs;

        loop {
            let (now_slot, _) = read_slot_clock();

            // Advance anchor if we fell behind current clock.
            while slot_diff(c.anchor_slot, now_slot.wrapping_add(4) & SLOT_MASK) < 0 {
                c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs.max(24)) & SLOT_MASK;
                c.event_cnt = c.event_cnt.wrapping_add(1);
                self.conn_skips = self.conn_skips.wrapping_add(1);
                Self::apply_instants(c);
            }
            // Supervision timeout check (`6 × interval` before first packet establishes the link -> `0x3E`;
            // full `timeout_hs` once established -> `0x08`, including across `LL_CONNECTION_UPDATE_IND` instants).
            let elapsed_hs = slot_diff(c.anchor_slot, c.last_rx_slot).max(0) as u32;
            let limit_hs = if c.established { c.timeout_hs } else { c.interval_hs * 6 };
            if elapsed_hs >= limit_hs {
                let reason = if c.established { 0x08 } else { 0x3E };
                self.terminate_conn_now(reason);
                return;
            }

            // Window widening in half-µs: ((master_sca + 250) * elapsed_hs * 312.5 / 1e6 + 100 µs) * 2.
            // Note: `widen_hus` is the total half-µs window (`±widen_hus/2` around `anchor_slot`).
            // Never let `widen_hus` exceed half the interval (`interval_hs * 625 / 2`) so `sched_slot` never
            // collides with `now_after` on a 7.5 ms / 15 ms link!
            let mut widen_hus = (((c.master_sca_ppm + 250) * elapsed_hs) / 1600 + 100) * 2;
            if c.win_widen_hs > 0 {
                widen_hus += c.win_widen_hs * (HALF_SLOT_HUS as u32);
            }
            widen_hus = widen_hus.min(c.interval_hs * (HALF_SLOT_HUS as u32) / 2);

            // Start RX half of widen_hus before anchor.
            let (sched_slot, sched_fine) = normalize_time(c.anchor_slot, c.anchor_fine as i32 - (widen_hus as i32 / 2));
            let (now_after, _) = read_slot_clock();
            if slot_diff(sched_slot, now_after.wrapping_add(2) & SLOT_MASK) < 0 {
                c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs.max(24)) & SLOT_MASK;
                c.event_cnt = c.event_cnt.wrapping_add(1);
                self.conn_skips = self.conn_skips.wrapping_add(1);
                Self::apply_instants(c);
                continue;
            }
            // Program CS1 RXWINSZDEF (`+0x1E`, fw 1.13 `0x1303D504`), EVT_CNT (`+0x5C`), and CSA #1 unmapped channel.
            // `RXWINSZDEF` is the total RX search window width in µs: `widen_hus` is in half-µs (`±widen_hus/2`), so
            // `widen_hus / 2` µs + `14 µs` matches fw 1.13 (`0x1303D7A4` line 251: `uVar12 + 0x1C` half-µs -> `>> 1`).
            // Add a small safety margin (`+40 µs`) without exceeding `interval_hs * 312.5 µs / 2`.
            let rx_win_us = (widen_hus + 0x1D) / 2 + 40;
            let rx_win_reg = if rx_win_us < 0x4000 {
                rx_win_us as u16
            } else {
                (((rx_win_us + 624) / 625) as u16 & 0x3FFF) | 0x8000
            };
            em_write_u16(EM_CS1_OFF + 0x1E, rx_win_reg);
            em_write_u16(EM_CS1_OFF + 0x5C, c.event_cnt);
            if c.ch_sel == 0 {
                // RivieraWaves HOPCNTL (`CS1 + 0x18` bits 5:0) holds `lastUnmappedChannel` (`(event_cnt * hop) % 37`),
                // and hardware adds `hop` once at event start (`0x1303D504`).
                let last_unmapped = (((c.event_cnt as u32) * (c.hop as u32)) % 37) as u16;
                let hopcntl = (em_read_u16(EM_CS1_OFF + 0x18) & 0xFFC0) | last_unmapped;
                em_write_u16(EM_CS1_OFF + 0x18, hopcntl);
            }

            c.rx_in_event = false;
            let dur_hus = widen_hus + 4000; // widen + 2 ms for packet exchange
            let idx = self.et_idx;
            schedule_et(idx, EM_CS1_OFF, sched_slot, sched_fine, dur_hus, 0x0F00);
            self.active_et = Some((idx, Mode::Connected as u8));
            self.et_idx = (idx + 1) & 0x0F;
            self.next_slot = sched_slot;
            return;
        }
    }

    fn apply_instants(c: &mut ConnState) {
        if let Some(upd) = c.pending_update {
            if c.event_cnt.wrapping_sub(upd.instant) < 0x8000 {
                // Center on `[anchor + win_offset, anchor + win_offset + win_size]`, matching `enter_connection`.
                c.anchor_slot = c.anchor_slot.wrapping_add(upd.win_offset_hs + upd.win_size_hs / 2) & SLOT_MASK;
                c.interval_hs = upd.interval_hs.max(24);
                let max_ev_slots = (c.interval_hs / 2).saturating_sub(4).max(4) as u16;
                em_write_u16(EM_CS1_OFF + 0x2A, max_ev_slots);
                em_write_u16(EM_CS1_OFF + 0x2C, max_ev_slots);
                em_clean();
                c.latency = upd.latency;
                c.timeout_hs = upd.timeout_hs;
                c.win_widen_hs = upd.win_size_hs;
                c.pending_update = None;
            }
        }
        if let Some(chm) = c.pending_chm {
            if c.event_cnt.wrapping_sub(chm.instant) < 0x8000 {
                em_write_u16(EM_CS1_OFF + 0x2E, u16::from_le_bytes([chm.chm[0], chm.chm[1]]));
                em_write_u16(EM_CS1_OFF + 0x30, u16::from_le_bytes([chm.chm[2], chm.chm[3]]));
                let prev_hi = em_read_u16(EM_CS1_OFF + 0x32) & 0xFFE0;
                em_write_u16(EM_CS1_OFF + 0x32, prev_hi | (chm.chm[4] as u16 & 0x1F));
                em_clean();
                c.pending_chm = None;
            }
        }
    }

    /// Reclaim completed TX descriptors and fill free slots from `self.tx_q`.
    fn pump_conn_tx(&mut self) {
        if self.mode != Mode::Connected {
            return;
        }
        em_invalidate();
        let mut completed_acl = 0u16;
        let mut finish_disconnect = None;

        if let Some(c) = &mut self.conn {
            // 1. Reclaim TXDONE descriptors from the tail.
            // Also clear MD (bit 4) on reclaimed descriptors as fw 1.13 `0x1303E2F2` line 57538 does.
            while c.tx_in_flight > 0 {
                let tail = (c.tx_head + EM_CONN_TXDESC_COUNT - c.tx_in_flight) % EM_CONN_TXDESC_COUNT;
                let desc = EM_CONN_TXDESC_OFF + tail * EM_TXDESC_STRIDE;
                if em_read_u16(desc) & 0x8000 == 0 {
                    break;
                }
                let hdr = em_read_u16(desc + 2);
                em_write_u16(desc + 2, hdr & !0x10);
                let cred = c.tx_in_flight_credits[tail] as u16;
                if cred > 0 {
                    completed_acl += cred;
                    c.tx_in_flight_credits[tail] = 0;
                }
                c.tx_in_flight -= 1;
                self.tx_packets = self.tx_packets.wrapping_add(1);
            }
            if c.tx_in_flight == 0 && self.tx_q_len == 0 {
                if let Some((_, host_reason)) = c.disconnect_after_tx.take() {
                    finish_disconnect = Some(host_reason);
                }
            }
        }
        if completed_acl > 0 {
            self.pending_completed_acl = self.pending_completed_acl.saturating_add(completed_acl);
        }
        if let Some(reason) = finish_disconnect {
            self.terminate_conn_now(reason);
            return;
        }

        // 2. Push queued TX items into free hardware TX descriptors.
        // Per BLE Vol 6 Part B §5.1.3, pause ACL data PDUs (`llid != 3`) while an encryption start/pause
        // handshake is in flight (`enc_state` not `Off` or `Active`).
        while self.tx_q_len > 0 {
            // SAFETY: accessed solely inside `with_ble` (`critical_section`).
            let next_is_acl = unsafe { (*(&raw const TX_Q_POOL))[self.tx_q_head].llid != 3 };
            let can_push = self.conn.as_ref().is_some_and(|c| {
                if c.tx_in_flight >= EM_CONN_TXDESC_COUNT {
                    return false;
                }
                let enc_busy = !matches!(c.enc_state, EncState::Off | EncState::Active);
                !(enc_busy && next_is_acl)
            });
            if !can_push {
                break;
            }
            let Some(item) = self.pop_tx() else {
                break;
            };
            let Some(c) = &mut self.conn else {
                self.pending_completed_acl = self.pending_completed_acl.saturating_add(item.acl_credit as u16);
                break;
            };
            let idx = c.tx_head;
            let desc = EM_CONN_TXDESC_OFF + idx * EM_TXDESC_STRIDE;
            let buf_off = EM_CONN_TXBUF_OFF + idx * EM_CONN_TXBUF_STRIDE;
            em_write_bytes(buf_off, &item.data[..item.len as usize]);

            let mut tx_len = item.len as u16;
            if c.tx_enc && tx_len > 0 {
                tx_len += 4; // Hardware appends 4-byte MIC (`0x1303D070` line 402)
            }
            let md: u16 = if self.tx_q_len > 0 { 0x10 } else { 0 };
            let hdr = (tx_len << 8) | md | (item.llid as u16 & 0x03);
            em_write_u16(desc + 2, hdr);
            em_write_u16(desc + 4, buf_off as u16);
            // Also set MD=1 on the immediately preceding in-flight descriptor (matching fw 1.13 `0x1303D070`
            // line 56697) so the central keeps the connection event open for back-to-back key press + release!
            if c.tx_in_flight > 0 {
                let prev_idx = (idx + EM_CONN_TXDESC_COUNT - 1) % EM_CONN_TXDESC_COUNT;
                let prev_desc = EM_CONN_TXDESC_OFF + prev_idx * EM_TXDESC_STRIDE;
                if em_read_u16(prev_desc) & 0x8000 == 0 {
                    let prev_hdr = em_read_u16(prev_desc + 2);
                    em_write_u16(prev_desc + 2, prev_hdr | 0x10);
                }
            }
            em_clean(); // Ensure payload + header writes complete before clearing TXDONE ownership bit
            let next_word = em_read_u16(desc) & 0x7FFF;
            em_write_u16(desc, next_word);

            c.tx_in_flight_credits[idx] = item.acl_credit;
            c.tx_head = (idx + 1) % EM_CONN_TXDESC_COUNT;
            c.tx_in_flight += 1;
        }
        em_clean();
    }

    /// Process a received LL Control PDU (`LLID == 3`).
    fn handle_ll_control(&mut self, pdu: &[u8]) {
        if pdu.is_empty() {
            return;
        }
        let op = pdu[0];
        self.last_ll_op = op;

        // While waiting for the central's encrypted `LL_START_ENC_RSP` (or `LL_PAUSE_ENC_RSP`), only the expected
        // encryption response or `LL_TERMINATE_IND` is permitted on the link (BLE Vol 6 Part B §5.1.3.1 / §5.1.3.2).
        if let Some(c) = &self.conn {
            match c.enc_state {
                EncState::WaitPeerStartEncRsp if op != LL_START_ENC_RSP && op != LL_TERMINATE_IND => {
                    self.terminate_conn_now(0x3D);
                    return;
                }
                EncState::WaitPeerPauseEncRsp if op != LL_PAUSE_ENC_RSP && op != LL_TERMINATE_IND => {
                    self.terminate_conn_now(0x3D);
                    return;
                }
                _ => {}
            }
        }

        match op {
            LL_CONNECTION_UPDATE_IND => {
                if pdu.len() < 12 {
                    self.terminate_conn_now(0x1E);
                    return;
                }
                let win_size = pdu[1] as u32;
                let win_offset = u16::from_le_bytes([pdu[2], pdu[3]]) as u32;
                let interval = u16::from_le_bytes([pdu[4], pdu[5]]) as u32;
                let latency = u16::from_le_bytes([pdu[6], pdu[7]]);
                let timeout = u16::from_le_bytes([pdu[8], pdu[9]]) as u32;
                let instant = u16::from_le_bytes([pdu[10], pdu[11]]);

                if !(6..=3200).contains(&interval)
                    || latency > 499
                    || !(10..=3200).contains(&timeout)
                    || win_size == 0
                    || win_size > 8.min(interval)
                    || win_offset > interval
                    || (latency as u32 + 1) * interval >= timeout * 4
                {
                    self.terminate_conn_now(0x1E); // Invalid LL Parameters
                    return;
                }
                let past_instant = self
                    .conn
                    .as_ref()
                    .is_some_and(|c| {
                        let delta = instant.wrapping_sub(c.event_cnt);
                        delta == 0 || delta >= 0x8000
                    });
                if past_instant {
                    self.terminate_conn_now(0x28); // Instant Passed
                    return;
                }
                if let Some(c) = &mut self.conn {
                    c.pending_update = Some(PendingConnUpdate {
                        instant,
                        win_size_hs: win_size * 4,
                        win_offset_hs: win_offset * 4,
                        interval_hs: interval * 4,
                        latency,
                        timeout_hs: timeout * 32,
                    });
                }
            }
            LL_CHANNEL_MAP_IND => {
                if pdu.len() < 8 {
                    self.terminate_conn_now(0x1E);
                    return;
                }
                let chm = [pdu[1], pdu[2], pdu[3], pdu[4], pdu[5] & 0x1F];
                let instant = u16::from_le_bytes([pdu[6], pdu[7]]);
                if chm_used_channels(&chm) < 1 {
                    self.terminate_conn_now(0x1E);
                    return;
                }
                let past_instant = self
                    .conn
                    .as_ref()
                    .is_some_and(|c| {
                        let delta = instant.wrapping_sub(c.event_cnt);
                        delta == 0 || delta >= 0x8000
                    });
                if past_instant {
                    self.terminate_conn_now(0x28); // Instant Passed
                    return;
                }
                if let Some(c) = &mut self.conn {
                    c.pending_chm = Some(PendingChMap { instant, chm });
                }
            }
            LL_TERMINATE_IND => {
                let reason = pdu.get(1).copied().unwrap_or(0x13);
                self.terminate_conn_now(reason);
            }
            LL_PAUSE_ENC_REQ => {
                // Encryption Pause procedure (BLE Vol 6 Part B §5.1.3.2): disable RX encryption, send encrypted
                // `LL_PAUSE_ENC_RSP`, then disable TX encryption once central's unencrypted `LL_PAUSE_ENC_RSP` arrives.
                let can_pause = self
                    .conn
                    .as_ref()
                    .is_some_and(|c| c.enc_state == EncState::Active && c.rx_enc && c.tx_enc);
                if !can_pause {
                    let _ = self.push_tx(3, &[LL_REJECT_IND, 0x24], 0); // PDU Not Allowed
                    return;
                }
                if let Some(c) = &mut self.conn {
                    let link = em_read_u16(EM_CS1_OFF + 0x02) & !0x0002; // Clear RXCRYPT_EN
                    em_write_u16(EM_CS1_OFF + 0x02, link);
                    em_clean();
                    c.rx_enc = false;
                    c.enc_state = EncState::WaitPeerPauseEncRsp;
                }
                let _ = self.push_tx(3, &[LL_PAUSE_ENC_RSP], 0);
            }
            LL_PAUSE_ENC_RSP => {
                if let Some(c) = &mut self.conn {
                    if c.enc_state == EncState::WaitPeerPauseEncRsp {
                        let link = em_read_u16(EM_CS1_OFF + 0x02) & !0x0004; // Clear TXCRYPT_EN
                        em_write_u16(EM_CS1_OFF + 0x02, link);
                        em_clean();
                        c.tx_enc = false;
                        c.enc_state = EncState::Off;
                    }
                }
            }
            LL_ENC_REQ => {
                if pdu.len() < 23 {
                    self.terminate_conn_now(0x1E);
                    return;
                }
                // Reject `LL_ENC_REQ` if encryption is already active or mid-handshake without `LL_PAUSE_ENC_REQ`.
                let allowed = self
                    .conn
                    .as_ref()
                    .is_some_and(|c| c.enc_state == EncState::Off && !c.tx_enc && !c.rx_enc);
                if !allowed {
                    let _ = self.push_tx(3, &[LL_REJECT_IND, 0x24], 0); // PDU Not Allowed
                    return;
                }
                // `Rand(8) | EDIV(2) | SKDm(8) | IVm(4)`
                let mut rand = [0u8; 8];
                rand.copy_from_slice(&pdu[1..9]);
                let ediv = u16::from_le_bytes([pdu[9], pdu[10]]);
                let rnd = csprng_bytes16();
                let mut skds = [0u8; 8];
                let mut ivs = [0u8; 4];
                skds.copy_from_slice(&rnd[0..8]);
                ivs.copy_from_slice(&rnd[8..12]);
                if let Some(c) = &mut self.conn {
                    c.skd[0..8].copy_from_slice(&pdu[11..19]); // SKDm
                    c.skd[8..16].copy_from_slice(&skds); // SKDs
                    c.iv[0..4].copy_from_slice(&pdu[19..23]); // IVm
                    c.iv[4..8].copy_from_slice(&ivs); // IVs
                    c.enc_state = EncState::WaitHostLtk;
                }
                let mut rsp = [0u8; 13];
                rsp[0] = LL_ENC_RSP;
                rsp[1..9].copy_from_slice(&skds);
                rsp[9..13].copy_from_slice(&ivs);
                let _ = self.push_tx(3, &rsp, 0);
                self.push_event(LlEvent::LtkRequest { handle: CONN_HANDLE, rand, ediv });
            }
            LL_START_ENC_RSP => {
                let mut emit = false;
                if let Some(c) = &mut self.conn {
                    if c.enc_state == EncState::WaitPeerStartEncRsp {
                        // Flush any pre-encryption descriptors before enabling TXCRYPT_EN (`CS1 + 0x02` bit 2),
                        // and resync `c.tx_head` with hardware's `CS1 + 0x24` (`ACLTXDESCPTR`) so subsequent
                        // TX packets are written into the exact descriptor hardware will read next!
                        if c.tx_in_flight > 0 {
                            for i in 0..EM_CONN_TXDESC_COUNT {
                                let desc = EM_CONN_TXDESC_OFF + i * EM_TXDESC_STRIDE;
                                em_write_u16(desc, em_read_u16(desc) | 0x8000);
                                self.pending_completed_acl =
                                    self.pending_completed_acl.saturating_add(c.tx_in_flight_credits[i] as u16);
                                c.tx_in_flight_credits[i] = 0;
                            }
                            c.tx_in_flight = 0;
                        }
                        let hw_ptr = (em_read_u16(EM_CS1_OFF + 0x24) as usize) << 2;
                        if hw_ptr >= EM_CONN_TXDESC_OFF
                            && hw_ptr < EM_CONN_TXDESC_OFF + EM_CONN_TXDESC_COUNT * EM_TXDESC_STRIDE
                        {
                            c.tx_head = (hw_ptr - EM_CONN_TXDESC_OFF) / EM_TXDESC_STRIDE;
                        }
                        c.enc_state = EncState::Active;
                        if !c.tx_enc {
                            let link = em_read_u16(EM_CS1_OFF + 0x02) | 0x0004;
                            em_write_u16(EM_CS1_OFF + 0x02, link);
                            em_clean();
                            c.tx_enc = true;
                        }
                        emit = true;
                    }
                }
                if emit {
                    let _ = self.push_tx(3, &[LL_START_ENC_RSP], 0);
                    self.push_event(LlEvent::EncryptionChange {
                        handle: CONN_HANDLE,
                        status: 0,
                        enabled: 1,
                    });
                }
            }
            LL_FEATURE_REQ | LL_SLAVE_FEATURE_REQ => {
                let mut rsp = [0u8; 9];
                rsp[0] = LL_FEATURE_RSP;
                rsp[1..9].copy_from_slice(&LOCAL_LE_FEATURES);
                let _ = self.push_tx(3, &rsp, 0);
            }
            LL_VERSION_IND => {
                // BLE Core Spec Vol 6 Part B §5.1.5: send `LL_VERSION_IND` at most once per connection.
                let should_send = self.conn.as_mut().is_some_and(|c| {
                    if c.version_sent {
                        false
                    } else {
                        c.version_sent = true;
                        true
                    }
                });
                if should_send {
                    // BLE 5.0 (0x09), Company ID 0x000E (CEVA, Inc.), Subversion 0x0001
                    let rsp = [LL_VERSION_IND, 0x09, 0x0E, 0x00, 0x01, 0x00];
                    let _ = self.push_tx(3, &rsp, 0);
                }
            }
            LL_PING_REQ => {
                let _ = self.push_tx(3, &[LL_PING_RSP], 0);
            }
            LL_LENGTH_REQ | LL_LENGTH_RSP => {
                if pdu.len() >= 9 {
                    let peer_max_rx = u16::from_le_bytes([pdu[1], pdu[2]]);
                    if let Some(c) = &mut self.conn {
                        c.max_tx_octets = peer_max_rx.clamp(27, 251) as u8;
                    }
                }
                if op == LL_LENGTH_REQ {
                    // MaxRxOctets=251, MaxRxTime=2120, MaxTxOctets=251, MaxTxTime=2120
                    let rsp = [LL_LENGTH_RSP, 251, 0, 0x48, 0x08, 251, 0, 0x48, 0x08];
                    let _ = self.push_tx(3, &rsp, 0);
                }
            }
            LL_PHY_REQ => {
                // 1M PHY only (TX=0x01, RX=0x01)
                let _ = self.push_tx(3, &[LL_PHY_RSP, 0x01, 0x01], 0);
            }
            // Never reply `LL_UNKNOWN_RSP` to response/rejection/indication PDUs (BLE Vol 6 Part B §5.1).
            LL_UNKNOWN_RSP
            | LL_FEATURE_RSP
            | LL_ENC_RSP
            | LL_START_ENC_REQ
            | LL_REJECT_IND
            | LL_REJECT_EXT_IND
            | LL_PING_RSP
            | LL_PHY_RSP
            | LL_PHY_UPDATE_IND
            | LL_CONNECTION_PARAM_RSP => {}
            LL_CONNECTION_PARAM_REQ => {
                let _ = self.push_tx(3, &[LL_UNKNOWN_RSP, op], 0);
            }
            _ => {
                let _ = self.push_tx(3, &[LL_UNKNOWN_RSP, op], 0);
            }
        }
    }

    /// Drain completed hardware RX descriptors.
    fn drain_rx(&mut self, c2h_busy: bool) {
        em_invalidate();
        for _ in 0..EM_RXDESC_COUNT {
            // Natural hardware flow-control backpressure: if our software event queue or HCI C2H queue is nearly full
            // during a connection, leave RX descriptors un-reclaimed so RivieraWaves NACKs (`NESN` unchanged) and the
            // peer retransmits on the next connection event instead of dropping L2CAP fragments!
            if self.mode == Mode::Connected && (self.ev_q_len + 2 > EV_QUEUE_CAP || c2h_busy) {
                break;
            }

            let desc = EM_RXDESC_OFF + self.rx_idx * EM_RXDESC_STRIDE;
            let ptr_word = em_read_u16(desc);
            if ptr_word & 0x8000 == 0 {
                break;
            }
            let rxstat = em_read_u16(desc + 2);
            let rxhdr = em_read_u16(desc + 4);
            let rxch_rssi = em_read_u16(desc + 6);
            let rxch = ((rxch_rssi >> 8) & 0x3F) as usize;
            let rxclk = ((em_read_u16(desc + 8) as u32) | ((em_read_u16(desc + 10) as u32) << 16)) & SLOT_MASK;
            let rxfcnt = em_read_u16(desc + 12) & 0x3FF;
            let dataptr = em_read_u16(desc + 0x14) as usize;

            self.rx_packets = self.rx_packets.wrapping_add(1);
            self.last_rx_hdr = rxhdr;
            self.last_rx_stat = rxstat;
            self.rx_ring[(self.rx_ring_pos as usize) & 7] = (rxstat, rxhdr);
            self.rx_ring_pos = self.rx_ring_pos.wrapping_add(1);
            match self.mode {
                Mode::Advertising => {
                    if (rxhdr & 0x0F) == 5 {
                        self.connect_ind_seen = self.connect_ind_seen.wrapping_add(1);
                        if rxstat & 0x3D != 0 {
                            self.connect_ind_rej = 0x80 | (rxstat as u8 & 0x3F);
                        } else if (rxhdr >> 8) != 34 {
                            self.connect_ind_rej = 3;
                        } else if dataptr + 34 <= hw::EM_SIZE {
                            let mut pdu = [0u8; 34];
                            em_read_bytes(dataptr, &mut pdu);
                            // Release descriptor before entering connection (`enter_connection` may reject if AdvA != ours).
                            em_write_u16(desc, ptr_word & 0x7FFF);
                            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
                            em_clean();
                            self.enter_connection(rxhdr, rxclk, rxfcnt, &pdu);
                            if self.mode == Mode::Connected {
                                return;
                            }
                            continue;
                        }
                    }
                }
                Mode::Connected => {
                    self.conn_rx_packets = self.conn_rx_packets.wrapping_add(1);
                    if rxstat & 0x01 != 0 {
                        self.err_sync = self.err_sync.wrapping_add(1);
                    }
                    if rxstat & 0x02 != 0 {
                        self.err_time = self.err_time.wrapping_add(1);
                    }
                    if rxstat & 0x04 != 0 {
                        self.err_len = self.err_len.wrapping_add(1);
                    }
                    if rxstat & 0x08 != 0 {
                        self.err_crc = self.err_crc.wrapping_add(1);
                    }
                    if rxstat & 0x10 != 0 {
                        self.err_mic = self.err_mic.wrapping_add(1);
                    }
                    // Resync anchor on first valid SYNC/CRC packet in this event (`0x1303DF84`).
                    if rxstat & 0x01 == 0 {
                        self.conn_sync_ok = self.conn_sync_ok.wrapping_add(1);
                        if rxch < 37 {
                            self.ch_ok[rxch] = self.ch_ok[rxch].saturating_add(1);
                        }
                        // a CRC-error packet (`rxstat & 0x08 != 0`), because a false Access-Address sync in noise
                        // corrupts `anchor_slot`/`anchor_fine` by up to `±widen_hus/2` and knocks the link off-grid!
                        // Also reject any stale/corrupt descriptor timestamp outside the current event's window
                        // (`|d_hus| > interval_hs * HALF_SLOT_HUS`) so a deferred RX descriptor left behind by
                        // `c2h_busy` backpressure (or a bogus `rxclk`) can never rewind `anchor_slot` into the past
                        // and trigger an `event_cnt` desync!
                        if rxstat & 0x08 == 0 {
                            let rssi = (rxch_rssi & 0xFF) as u8;
                            self.last_rssi = rssi;
                            if rssi < self.min_rssi {
                                self.min_rssi = rssi;
                            }
                            if rssi > self.max_rssi {
                                self.max_rssi = rssi;
                            }
                            if let Some(c) = &mut self.conn {
                                let fine_hus = (0x270i32 - rxfcnt as i32) - 2 * RX_DELAY_1M_US;
                                let (slot, fine) = normalize_time(rxclk, fine_hus);
                                let ds = slot_diff(slot, c.anchor_slot);
                                let d_hus = ds * HALF_SLOT_HUS + (fine as i32 - c.anchor_fine as i32);
                                let max_valid_hus = (c.interval_hs as i32) * HALF_SLOT_HUS;
                                if d_hus.abs() < max_valid_hus {
                                    if !c.rx_in_event {
                                        self.last_anchor_delta = d_hus;
                                        if d_hus.abs() > self.max_anchor_delta.abs() {
                                            self.max_anchor_delta = d_hus;
                                        }
                                        c.rx_in_event = true;
                                        c.established = true;
                                        c.win_widen_hs = 0;
                                        c.anchor_slot = slot;
                                        c.anchor_fine = fine;
                                        c.last_rx_slot = slot;
                                    } else {
                                        c.last_rx_slot = slot;
                                    }
                                }
                            }
                        }
                        if rxstat & 0x7F == 0 {
                            let llid = (rxhdr & 0x03) as u8;
                            let raw_len = (rxhdr >> 8) as usize;
                            let (rx_enc, enc_paused) = self
                                .conn
                                .as_ref()
                                .map(|c| (c.rx_enc, !matches!(c.enc_state, EncState::Off | EncState::Active)))
                                .unwrap_or((false, false));

                            if raw_len > 0 {
                                // On an encrypted link every non-empty PDU carries a 4-byte MIC (`raw_len >= 5`);
                                // `1..=4` is malformed and must terminate immediately with MIC failure (`0x3D`).
                                if rx_enc && raw_len <= 4 {
                                    em_write_u16(desc, ptr_word & 0x7FFF);
                                    self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
                                    em_clean();
                                    self.terminate_conn_now(0x3D);
                                    return;
                                }
                                let len = if rx_enc { raw_len - 4 } else { raw_len };
                                if len > 0 && len <= 251 && dataptr + len <= hw::EM_SIZE {
                                    let mut data = [0u8; 255];
                                    em_read_bytes(dataptr, &mut data[..len]);
                                    if llid == 3 {
                                        self.handle_ll_control(&data[..len]);
                                        if self.mode != Mode::Connected {
                                            em_write_u16(desc, ptr_word & 0x7FFF);
                                            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
                                            em_clean();
                                            return;
                                        }
                                    } else if (llid == 1 || llid == 2) && !enc_paused {
                                        self.push_event(LlEvent::AclRx {
                                            handle: CONN_HANDLE,
                                            llid,
                                            len: len as u8,
                                            data,
                                        });
                                    }
                                }
                            }
                        } else if rxstat & 0x10 != 0 {
                            // MIC failure -> terminate immediately (BLE spec 0x3D).
                            em_write_u16(desc, ptr_word & 0x7FFF);
                            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
                            em_clean();
                            self.terminate_conn_now(0x3D);
                            return;
                        }
                    } else {
                        self.conn_sync_err = self.conn_sync_err.wrapping_add(1);
                        if rxch < 37 {
                            self.ch_err[rxch] = self.ch_err[rxch].saturating_add(1);
                        }
                    }
                }
                _ => {}
            }

            // Release descriptor back to hardware.
            em_write_u16(desc, ptr_word & 0x7FFF);
            self.rx_idx = (self.rx_idx + 1) % EM_RXDESC_COUNT;
            em_clean();
        }
    }

    /// Poll RivieraWaves interrupts, drain RX descriptors, pump TX descriptors, and schedule next event.
    pub fn poll(&mut self, c2h_busy: bool) {
        if self.mode == Mode::Off {
            return;
        }

        let mut act_ended = false;
        // Drain the entire `ACTFIFOSTAT` hardware FIFO: a connection event emits `RXINT` (`0x10`) and/or `TXINT`
        // (`0x08`) ahead of `ENDACTINT` (`0x02`) in the same FIFO; reading only one entry per `poll()` left
        // `ENDACTINT` stuck behind `RXINT`/`TXINT` until a later pass or the 100 ms watchdog!
        for _ in 0..16 {
            let s1 = read(RWIP_INTSTAT1);
            if s1 == 0 {
                break;
            }
            self.last_intstat1 = s1;
            if s1 & 0x8000 != 0 {
                let fifo = read(RWIP_ACTFIFOSTAT);
                self.last_fifostat = fifo;
                write(RWIP_INTACK1, 0x8000);
                // Match `ACTFIFOSTAT` ET index (`0x13040838`: bits 27:24 for ENDACTINT `0x02`, bits 31:28 for
                // SKIPACTINT `0x04`) against our currently armed `active_et` so stale events from a prior mode
                // or aborted activity are ignored cleanly.
                if let Some((expect_i, expect_mode)) = self.active_et {
                    if expect_mode == self.mode as u8 {
                        let end_match = (fifo & 0x02 != 0) && (((fifo >> 24) & 0x0F) as u8 == expect_i);
                        let skip_match = (fifo & 0x04 != 0) && (((fifo >> 28) & 0x0F) as u8 == expect_i);
                        if end_match || skip_match {
                            self.active_et = None;
                            act_ended = true;
                        }
                    }
                }
            }
            let other = s1 & !0x8000;
            if other != 0 {
                write(RWIP_INTACK1, other);
            }
            if s1 & 0x8000 == 0 {
                break;
            }
        }

        let s0 = read(RWBLE_INTSTAT0);
        if s0 != 0 {
            self.last_intstat0 = s0;
            if s0 & 0x10000 != 0 {
                self.last_errstat = read(RWBLE_ERRORTYPESTAT);
            }
            write(RWBLE_INTACK0, s0);
        }

        let mode_before = self.mode;
        // Never block `drain_rx` on `c2h_busy` when an activity just ended: we MUST drain the current event's RX
        // descriptor BEFORE advancing `anchor_slot` / `event_cnt` below, otherwise its older `rxclk` would be
        // drained on a later event!
        self.drain_rx(c2h_busy && !act_ended);

        if self.mode == Mode::Connected {
            self.pump_conn_tx();
        }

        if act_ended && self.mode == mode_before {
            match self.mode {
                Mode::Advertising => {
                    self.adv_events = self.adv_events.wrapping_add(1);
                    // Add 0..32 half-slots (0..10 ms) pseudo-random advDelay per BLE 5.0 Vol 6 Part B §4.4.2.2
                    // (`0x1303BC5E` line 279) so advertisements do not lockstep-collide with a scanner window.
                    let (now_slot, _) = read_slot_clock();
                    let jitter = ((now_us() as u32 >> 3) ^ self.adv_events.wrapping_mul(13)) % 33;
                    self.next_slot = now_slot.wrapping_add(self.adv_interval_hs + jitter) & SLOT_MASK;
                    self.schedule_adv(self.next_slot);
                }
                Mode::Connected => {
                    self.conn_events = self.conn_events.wrapping_add(1);
                    if let Some(c) = &mut self.conn {
                        c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs.max(24)) & SLOT_MASK;
                        c.event_cnt = c.event_cnt.wrapping_add(1);
                        Self::apply_instants(c);
                    }
                    self.schedule_conn_event();
                }
                _ => {}
            }
        } else {
            // Safety recovery: if a baseband error, flash stall, or missed FIFO entry left `next_slot` >100 ms
            // in the past without an `ENDACTINT`, reschedule cleanly so neither Advertising nor Connected ever stalls.
            let (now_slot, _) = read_slot_clock();
            if slot_diff(now_slot, self.next_slot) > 320 {
                match self.mode {
                    Mode::Advertising => {
                        self.next_slot = now_slot.wrapping_add(16) & SLOT_MASK;
                        self.schedule_adv(self.next_slot);
                    }
                    Mode::Connected => {
                        self.conn_skips = self.conn_skips.wrapping_add(0x10000);
                        self.schedule_conn_event();
                    }
                    _ => {}
                }
            }
        }
    }
}
