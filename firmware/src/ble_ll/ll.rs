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
    RWIP_ACTFIFOSTAT, RWIP_INTACK1, RWIP_INTSTAT1, RX_DELAY_1M_US, SLOT_MASK, aes128_encrypt, em_clean, em_invalidate,
    em_read_bytes, em_read_u16, em_write_bytes, em_write_u16, normalize_time, read_slot_clock, schedule_et, slot_diff,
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
const LL_VERSION_IND: u8 = 0x0C;
const LL_REJECT_IND: u8 = 0x0D;
const LL_SLAVE_FEATURE_REQ: u8 = 0x0E;
const LL_PING_REQ: u8 = 0x12;
const LL_PING_RSP: u8 = 0x13;
const LL_LENGTH_REQ: u8 = 0x14;
const LL_LENGTH_RSP: u8 = 0x15;
const LL_PHY_REQ: u8 = 0x16;
const LL_PHY_RSP: u8 = 0x17;

/// Local LE supported features (8 bytes, little-endian):
/// bit 0: LE Encryption, bit 3: Slave-Initiated Features Exchange, bit 4: LE Ping,
/// bit 5: LE Data Packet Length Extension, bit 14: CSA #2.
pub const LOCAL_LE_FEATURES: [u8; 8] = [0x39, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

/// Events emitted from the Link Layer to the HCI layer (`hci.rs`).
#[derive(Clone)]
pub enum LlEvent {
    Connected {
        handle: u16,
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
    NumCompletedPackets {
        handle: u16,
        count: u16,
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
    is_acl: bool,
    data: [u8; 251],
}

impl TxItem {
    const ZERO: Self = Self { llid: 0, len: 0, is_acl: false, data: [0; 251] };
}

const TX_QUEUE_CAP: usize = 8;
const EV_QUEUE_CAP: usize = 8;
/// Encryption handshake state.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EncState {
    Off,
    WaitHostLtk,
    WaitPeerStartEncRsp,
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
    first_win_size_hs: u32,
    master_sca_ppm: u32,
    ch_sel: u8,
    hop: u8,
    last_unmapped_ch: u8,
    event_cnt: u16,
    synced: bool,
    rx_in_event: bool,
    tx_enc: bool,
    rx_enc: bool,
    enc_state: EncState,
    skd: [u8; 16],
    iv: [u8; 8],
    tx_head: usize,
    tx_in_flight: usize,
    tx_in_flight_acl: [bool; EM_CONN_TXDESC_COUNT],
    pending_update: Option<PendingConnUpdate>,
    pending_chm: Option<PendingChMap>,
    disconnect_after_tx: Option<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    Idle,
    Advertising,
    Connected,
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
    pub et_idx: u8,
    pub rx_idx: usize,
    pub next_slot: u32,
    // Diagnostics
    pub adv_scheduled: u32,
    pub adv_events: u32,
    pub conn_events: u32,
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
    // Active connection state
    conn: Option<ConnState>,
    // Software TX queue (LL control + ACL)
    tx_q: [TxItem; TX_QUEUE_CAP],
    tx_q_head: usize,
    tx_q_len: usize,
    // Event queue to HCI
    ev_q: [Option<LlEvent>; EV_QUEUE_CAP],
    ev_q_head: usize,
    ev_q_len: usize,
}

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
            adv_interval_hs: 320, // 100 ms (320 × 312.5 µs)
            et_idx: 0,
            rx_idx: 0,
            next_slot: 0,
            adv_scheduled: 0,
            adv_events: 0,
            conn_events: 0,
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
            rx_ring: [(0, 0); 8],
            rx_ring_pos: 0,
            conn: None,
            tx_q: [TxItem::ZERO; TX_QUEUE_CAP],
            tx_q_head: 0,
            tx_q_len: 0,
            ev_q: [const { None }; EV_QUEUE_CAP],
            ev_q_head: 0,
            ev_q_len: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.mode != Mode::Off
    }

    /// Bring up the RivieraWaves baseband + RF front-end (stays Idle until advertising is enabled).
    pub fn start_baseband(&mut self, radio: &mut Radio) {
        if self.addr == [0; 6] {
            self.addr = hw::default_addr();
        }
        self.et_idx = 0;
        self.rx_idx = 0;
        self.adv_scheduled = 0;
        self.adv_events = 0;
        self.conn_events = 0;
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

    /// Stop all BLE activity and gate off the radio clock.
    pub fn stop(&mut self) {
        if self.mode == Mode::Off {
            return;
        }
        let was_conn = self.mode == Mode::Connected;
        self.mode = Mode::Off;
        self.conn = None;
        self.clear_tx_queue();
        hw::deinit_baseband();
        if was_conn {
            self.last_disc_reason = 0x16;
            self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason: 0x16 });
        }
    }

    pub fn set_random_addr(&mut self, addr: [u8; 6]) {
        self.addr = addr;
        if self.mode == Mode::Advertising {
            self.program_adv_cs();
        }
    }

    pub fn set_adv_interval_slots625(&mut self, interval_625: u16) {
        // Convert 625 µs slots to 312.5 µs half-slots (clamped to 20 ms .. 4 s).
        let hs = (interval_625 as u32).saturating_mul(2).clamp(64, 12_800);
        self.adv_interval_hs = hs;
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
                self.mode = Mode::Idle;
            }
            return;
        }
        if self.mode == Mode::Connected || self.mode == Mode::Advertising {
            return;
        }
        self.program_adv_descriptors();
        self.program_adv_cs();
        let (now_slot, _) = read_slot_clock();
        self.next_slot = now_slot.wrapping_add(16) & SLOT_MASK;
        self.mode = Mode::Advertising;
        self.schedule_adv(self.next_slot);
    }

    /// Pop the next LL → HCI event.
    pub fn pop_event(&mut self) -> Option<LlEvent> {
        if self.ev_q_len == 0 {
            return None;
        }
        let ev = self.ev_q[self.ev_q_head].take();
        self.ev_q_head = (self.ev_q_head + 1) % EV_QUEUE_CAP;
        self.ev_q_len -= 1;
        ev
    }

    fn push_event(&mut self, ev: LlEvent) {
        if self.ev_q_len >= EV_QUEUE_CAP {
            return;
        }
        let idx = (self.ev_q_head + self.ev_q_len) % EV_QUEUE_CAP;
        self.ev_q[idx] = Some(ev);
        self.ev_q_len += 1;
    }

    fn clear_ev_queue(&mut self) {
        for slot in &mut self.ev_q {
            *slot = None;
        }
        self.ev_q_head = 0;
        self.ev_q_len = 0;
    }

    fn clear_tx_queue(&mut self) {
        self.tx_q_head = 0;
        self.tx_q_len = 0;
    }

    fn push_tx(&mut self, llid: u8, data: &[u8], is_acl: bool) -> bool {
        if self.tx_q_len >= TX_QUEUE_CAP || data.len() > 251 {
            return false;
        }
        let idx = (self.tx_q_head + self.tx_q_len) % TX_QUEUE_CAP;
        let slot = &mut self.tx_q[idx];
        slot.llid = llid;
        slot.len = data.len() as u8;
        slot.is_acl = is_acl;
        slot.data[..data.len()].copy_from_slice(data);
        self.tx_q_len += 1;
        true
    }

    fn pop_tx(&mut self) -> Option<TxItem> {
        if self.tx_q_len == 0 {
            return None;
        }
        let item = self.tx_q[self.tx_q_head];
        self.tx_q_head = (self.tx_q_head + 1) % TX_QUEUE_CAP;
        self.tx_q_len -= 1;
        Some(item)
    }

    /// Queue an HCI ACL TX packet (`pb`: 0 or 2 = start -> LLID 2; 1 = continuation -> LLID 1).
    pub fn queue_acl_tx(&mut self, pb: u8, payload: &[u8]) -> bool {
        if self.mode != Mode::Connected {
            return false;
        }
        let llid = if pb == 1 { 1 } else { 2 };
        let ok = self.push_tx(llid, payload, true);
        if ok {
            self.pump_conn_tx();
        }
        ok
    }

    /// Host-initiated disconnect (`HCI Disconnect`).
    pub fn disconnect(&mut self, reason: u8) {
        if self.mode != Mode::Connected {
            return;
        }
        let _ = self.push_tx(3, &[LL_TERMINATE_IND, reason], false);
        if let Some(c) = &mut self.conn {
            c.disconnect_after_tx = Some(reason);
        }
        self.pump_conn_tx();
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
        // Enable RX encryption first (CS1 `+0x02` bit 1), then send unencrypted `LL_START_ENC_REQ`.
        let link = em_read_u16(EM_CS1_OFF + 0x02) | 0x0002;
        em_write_u16(EM_CS1_OFF + 0x02, link);
        em_clean();
        c.rx_enc = true;
        c.enc_state = EncState::WaitPeerStartEncRsp;
        let _ = self.push_tx(3, &[LL_START_ENC_REQ], false);
        self.pump_conn_tx();
    }

    /// Host reply to `LE_Long_Term_Key_Request` (negative): reject encryption.
    pub fn ltk_negative_reply(&mut self) {
        if let Some(c) = &mut self.conn {
            c.enc_state = EncState::Off;
        }
        let _ = self.push_tx(3, &[LL_REJECT_IND, 0x06], false); // 0x06 = PIN or Key Missing
        self.pump_conn_tx();
    }

    /// Program `ADV_IND` (`EM + 0x410`) chained to `SCAN_RSP` (`EM + 0x420`), matching `0x1303BEC6`.
    fn program_adv_descriptors(&self) {
        em_write_bytes(EM_ADV_DATA_OFF, &self.adv_data[..self.adv_data_len]);
        em_write_bytes(EM_SCANRSP_DATA_OFF, &self.scan_rsp_data[..self.scan_rsp_len]);

        // ADV_IND (`ADV_IND` is scannable: bit 5 = 1) MUST always chain a `SCAN_RSP` descriptor (`0x1303BEC6` lines
        // 129–155): otherwise RivieraWaves raises `ERRORINT` `0x4` (`UNDERRUN`) on `SCAN_REQ` and halts the event.
        let adv_hdr: u16 = (((self.adv_data_len + 6) as u16) << 8) | (1 << 6) | (1 << 5) | 0x00;
        em_write_u16(EM_ADV_TXDESC_OFF, (EM_SCANRSP_TXDESC_OFF >> 2) as u16);
        em_write_u16(EM_ADV_TXDESC_OFF + 2, adv_hdr);
        em_write_u16(EM_ADV_TXDESC_OFF + 4, EM_ADV_DATA_OFF as u16);

        let rsp_hdr: u16 = (((self.scan_rsp_len + 6) as u16) << 8) | (1 << 6) | 0x04;
        em_write_u16(EM_SCANRSP_TXDESC_OFF, (EM_ADV_TXDESC_OFF >> 2) as u16);
        em_write_u16(EM_SCANRSP_TXDESC_OFF + 2, rsp_hdr);
        em_write_u16(EM_SCANRSP_TXDESC_OFF + 4, if self.scan_rsp_len > 0 { EM_SCANRSP_DATA_OFF as u16 } else { 0 });
        em_clean();
    }

    fn program_adv_cs(&self) {
        em_write_u16(EM_CS0_OFF + 0x00, 4); // CNTL: format 4 = legacy advertiser
        em_write_u16(EM_CS0_OFF + 0x02, 0x0021); // LINK: id=0, bit5=1, txadd=1 (static random)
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
        em_write_u16(EM_CS0_OFF + 0x32, 0x00E0); // ch 37, 38, 39
        em_write_u16(EM_CS0_OFF + 0x34, 0x0000);
        em_write_u16(EM_CS0_OFF + 0x36, 0x0000);
        em_clean();
    }

    fn schedule_adv(&mut self, slot: u32) {
        // Clear TXDONE (bit 15) on both ADV_IND and SCAN_RSP descriptors.
        em_write_u16(EM_ADV_TXDESC_OFF, em_read_u16(EM_ADV_TXDESC_OFF) & 0x7FFF);
        em_write_u16(EM_SCANRSP_TXDESC_OFF, em_read_u16(EM_SCANRSP_TXDESC_OFF) & 0x7FFF);
        schedule_et(self.et_idx, EM_CS0_OFF, slot, 0, ADV_DURATION_HALF_US, 0x0F00);
        self.et_idx = (self.et_idx + 1) & 0x0F;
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
        let crc_lo = u16::from_le_bytes([pdu[16], pdu[17]]);
        let crc_hi = pdu[18] as u16;
        let win_size = pdu[19] as u16;
        let win_offset = u16::from_le_bytes([pdu[20], pdu[21]]);
        let interval = u16::from_le_bytes([pdu[22], pdu[23]]);
        let latency = u16::from_le_bytes([pdu[24], pdu[25]]);
        let timeout = u16::from_le_bytes([pdu[26], pdu[27]]);
        let chm = [pdu[28], pdu[29], pdu[30], pdu[31], pdu[32]];
        let hop = pdu[33] & 0x1F;
        let sca = (pdu[33] >> 5) & 0x07;

        // Validate BLE spec bounds (`0x1303BC5E` lines 120–122).
        if interval < 6 || timeout < 10 || win_size == 0 || (latency as u32 + 1) * (interval as u32) >= (timeout as u32) * 4 {
            self.connect_ind_rej = 2;
            return;
        }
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
        em_write_u16(EM_CS1_OFF + 0x2E, u16::from_le_bytes([chm[0], chm[1]]));
        em_write_u16(EM_CS1_OFF + 0x30, u16::from_le_bytes([chm[2], chm[3]]));
        em_write_u16(EM_CS1_OFF + 0x32, chm[4] as u16);
        em_write_u16(EM_CS1_OFF + 0x34, 251); // RXMAXBUF = 251
        em_write_u16(EM_CS1_OFF + 0x36, 0);
        em_write_u16(EM_CS1_OFF + 0x5C, 0); // EVT_CNT (`0x1B4 - 0x158 = 0x5C`, fw 1.13 `0x1303D504`)
        em_clean();

        let interval_hs = (interval as u32) * 4;
        let timeout_hs = (timeout as u32) * 32;
        let first_win_size_hs = (win_size as u32) * 4;
        self.clear_tx_queue();
        self.conn = Some(ConnState {
            anchor_slot,
            anchor_fine: base_fine,
            last_rx_slot: rx_slot,
            interval_hs,
            latency,
            timeout_hs,
            first_win_size_hs,
            master_sca_ppm: SCA_PPM[sca as usize],
            ch_sel,
            hop,
            last_unmapped_ch: 0,
            event_cnt: 0,
            synced: false,
            rx_in_event: false,
            tx_enc: false,
            rx_enc: false,
            enc_state: EncState::Off,
            skd: [0; 16],
            iv: [0; 8],
            tx_head: 0,
            tx_in_flight: 0,
            tx_in_flight_acl: [false; EM_CONN_TXDESC_COUNT],
            pending_update: None,
            pending_chm: None,
            disconnect_after_tx: None,
        });
        self.want_adv = false;
        self.mode = Mode::Connected;
        self.push_event(LlEvent::Connected {
            handle: CONN_HANDLE,
            peer_addr_type,
            peer_addr,
            interval,
            latency,
            timeout,
        });
        self.schedule_conn_event();
    }

    /// Schedule the next peripheral connection event on `CS1` (`0x1303D7A4`).
    fn schedule_conn_event(&mut self) {
        let Some(c) = &mut self.conn else {
            return;
        };
        loop {
            let (now_slot, _) = read_slot_clock();

            // Advance anchor if we fell behind current clock.
            while slot_diff(c.anchor_slot, now_slot.wrapping_add(4) & SLOT_MASK) < 0 {
                c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs) & SLOT_MASK;
                c.event_cnt = c.event_cnt.wrapping_add(1);
                if c.ch_sel == 0 {
                    c.last_unmapped_ch = ((c.last_unmapped_ch as u16 + c.hop as u16) % 37) as u8;
                }
                Self::apply_instants(c);
            }

            // Supervision timeout check (6 × interval before first sync, else supervision timeout).
            let elapsed_hs = slot_diff(c.anchor_slot, c.last_rx_slot).max(0) as u32;
            let limit_hs = if c.synced { c.timeout_hs } else { c.interval_hs * 6 };
            if elapsed_hs >= limit_hs {
                let reason = if c.synced { 0x08 } else { 0x3E };
                self.last_disc_reason = reason;
                self.conn = None;
                self.mode = Mode::Idle;
                self.clear_tx_queue();
                self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason });
                return;
            }

            // Window widening in half-µs: ((master_sca + 250) * elapsed_hs * 312.5 / 1e6 + 32 µs) * 2.
            let mut widen_hus = (((c.master_sca_ppm + 250) * elapsed_hs) / 1600 + 32) * 2;
            if !c.synced {
                widen_hus += c.first_win_size_hs * (HALF_SLOT_HUS as u32);
            }
            widen_hus = widen_hus.min(c.interval_hs * (HALF_SLOT_HUS as u32) / 2);

            // Start RX half of widen_hus before anchor. If window widening pushed `sched_slot` into the past
            // (or within 2 half-slots of `now_slot`), RWIP_ACTSCHCNTL would treat it as wrapped 23 h into the future
            // and freeze `Mode::Connected` without `ENDACTINT`! Skip to the next connection event instead.
            let (sched_slot, sched_fine) = normalize_time(c.anchor_slot, c.anchor_fine as i32 - (widen_hus as i32 / 2));
            let (now_after, _) = read_slot_clock();
            if slot_diff(sched_slot, now_after.wrapping_add(2) & SLOT_MASK) < 0 {
                c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs) & SLOT_MASK;
                c.event_cnt = c.event_cnt.wrapping_add(1);
                if c.ch_sel == 0 {
                    c.last_unmapped_ch = ((c.last_unmapped_ch as u16 + c.hop as u16) % 37) as u8;
                }
                Self::apply_instants(c);
                continue;
            }

            // Program CS1 RXWINSZDEF (`+0x1E`, fw 1.13 `0x1303D504`), EVT_CNT (`+0x5C`),
            // and CSA #1 unmapped channel index (`+0x18` bits 5:0).
            let rx_win_us = widen_hus / 2 + 40;
            let rx_win_reg = if rx_win_us < 0x4000 {
                rx_win_us as u16
            } else {
                (((rx_win_us + 624) / 625) as u16 & 0x3FFF) | 0x8000
            };
            em_write_u16(EM_CS1_OFF + 0x1E, rx_win_reg);
            em_write_u16(EM_CS1_OFF + 0x5C, c.event_cnt);
            if c.ch_sel == 0 {
                let unmapped = ((c.last_unmapped_ch as u16 + c.hop as u16) % 37) as u8;
                c.last_unmapped_ch = unmapped;
                let hopcntl = (em_read_u16(EM_CS1_OFF + 0x18) & 0xFFC0) | (unmapped as u16);
                em_write_u16(EM_CS1_OFF + 0x18, hopcntl);
            }

            c.rx_in_event = false;
            let dur_hus = widen_hus + 4000; // widen + 2 ms for packet exchange
            schedule_et(self.et_idx, EM_CS1_OFF, sched_slot, sched_fine, dur_hus, 0x0F00);
            self.et_idx = (self.et_idx + 1) & 0x0F;
            self.next_slot = sched_slot;
            return;
        }
    }

    fn apply_instants(c: &mut ConnState) {
        if let Some(upd) = c.pending_update {
            if c.event_cnt == upd.instant {
                c.anchor_slot = c.anchor_slot.wrapping_add(upd.win_offset_hs) & SLOT_MASK;
                c.interval_hs = upd.interval_hs;
                c.latency = upd.latency;
                c.timeout_hs = upd.timeout_hs;
                c.first_win_size_hs = upd.win_size_hs;
                c.synced = false; // widen window for new transmitWindowSize
                c.pending_update = None;
            }
        }
        if let Some(chm) = c.pending_chm {
            if c.event_cnt == chm.instant {
                em_write_u16(EM_CS1_OFF + 0x2E, u16::from_le_bytes([chm.chm[0], chm.chm[1]]));
                em_write_u16(EM_CS1_OFF + 0x30, u16::from_le_bytes([chm.chm[2], chm.chm[3]]));
                em_write_u16(EM_CS1_OFF + 0x32, chm.chm[4] as u16);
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
            while c.tx_in_flight > 0 {
                let tail = (c.tx_head + EM_CONN_TXDESC_COUNT - c.tx_in_flight) % EM_CONN_TXDESC_COUNT;
                let desc = EM_CONN_TXDESC_OFF + tail * EM_TXDESC_STRIDE;
                if em_read_u16(desc) & 0x8000 == 0 {
                    break;
                }
                if c.tx_in_flight_acl[tail] {
                    completed_acl += 1;
                    c.tx_in_flight_acl[tail] = false;
                }
                c.tx_in_flight -= 1;
                self.tx_packets = self.tx_packets.wrapping_add(1);
            }
            if c.tx_in_flight == 0 && self.tx_q_len == 0 {
                if let Some(reason) = c.disconnect_after_tx.take() {
                    finish_disconnect = Some(reason);
                }
            }
        }

        if completed_acl > 0 {
            self.push_event(LlEvent::NumCompletedPackets { handle: CONN_HANDLE, count: completed_acl });
        }
        if let Some(reason) = finish_disconnect {
            self.last_disc_reason = reason;
            self.conn = None;
            self.mode = Mode::Idle;
            self.clear_tx_queue();
            self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason });
            return;
        }

        // 2. Push queued TX items into free hardware TX descriptors.
        while self.tx_q_len > 0 {
            let can_push = self.conn.as_ref().is_some_and(|c| c.tx_in_flight < EM_CONN_TXDESC_COUNT);
            if !can_push {
                break;
            }
            let Some(item) = self.pop_tx() else {
                break;
            };
            let Some(c) = &mut self.conn else {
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
            // Clear TXDONE (bit 15) to hand descriptor to hardware.
            let next_word = em_read_u16(desc) & 0x7FFF;
            em_write_u16(desc, next_word);

            c.tx_in_flight_acl[idx] = item.is_acl;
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
        match op {
            LL_CONNECTION_UPDATE_IND if pdu.len() >= 12 => {
                let win_size = pdu[1] as u32;
                let win_offset = u16::from_le_bytes([pdu[2], pdu[3]]) as u32;
                let interval = u16::from_le_bytes([pdu[4], pdu[5]]) as u32;
                let latency = u16::from_le_bytes([pdu[6], pdu[7]]);
                let timeout = u16::from_le_bytes([pdu[8], pdu[9]]) as u32;
                let instant = u16::from_le_bytes([pdu[10], pdu[11]]);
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
            LL_CHANNEL_MAP_IND if pdu.len() >= 8 => {
                let chm = [pdu[1], pdu[2], pdu[3], pdu[4], pdu[5]];
                let instant = u16::from_le_bytes([pdu[6], pdu[7]]);
                if let Some(c) = &mut self.conn {
                    c.pending_chm = Some(PendingChMap { instant, chm });
                }
            }
            LL_TERMINATE_IND => {
                let reason = pdu.get(1).copied().unwrap_or(0x13);
                self.last_disc_reason = reason;
                self.conn = None;
                self.mode = Mode::Idle;
                self.clear_tx_queue();
                self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason });
            }
            LL_ENC_REQ if pdu.len() >= 23 => {
                // `Rand(8) | EDIV(2) | SKDm(8) | IVm(4)`
                let mut rand = [0u8; 8];
                rand.copy_from_slice(&pdu[1..9]);
                let ediv = u16::from_le_bytes([pdu[9], pdu[10]]);
                let mut skds = [0u8; 8];
                let mut ivs = [0u8; 4];
                let seed = now_us();
                for i in 0..8 {
                    skds[i] = ((seed >> (i * 4)) as u8) ^ (0xA5u8.wrapping_mul(i as u8 + 1));
                }
                for i in 0..4 {
                    ivs[i] = ((seed >> (i * 7 + 3)) as u8) ^ (0x3Cu8.wrapping_mul(i as u8 + 1));
                }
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
                let _ = self.push_tx(3, &rsp, false);
                self.push_event(LlEvent::LtkRequest { handle: CONN_HANDLE, rand, ediv });
            }
            LL_START_ENC_RSP => {
                let mut emit = false;
                if let Some(c) = &mut self.conn {
                    if c.enc_state == EncState::WaitPeerStartEncRsp {
                        c.enc_state = EncState::Active;
                        // Enable TX encryption (`CS1 + 0x02` bit 2) now that LL_START_ENC_REQ has been sent
                        // unencrypted and the central's encrypted LL_START_ENC_RSP was decrypted cleanly.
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
                    let _ = self.push_tx(3, &[LL_START_ENC_RSP], false);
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
                let _ = self.push_tx(3, &rsp, false);
            }
            LL_VERSION_IND => {
                // BLE 5.0 (0x09), Company ID 0xFFFF, Subversion 0x0001
                let rsp = [LL_VERSION_IND, 0x09, 0xFF, 0xFF, 0x01, 0x00];
                let _ = self.push_tx(3, &rsp, false);
            }
            LL_PING_REQ => {
                let _ = self.push_tx(3, &[LL_PING_RSP], false);
            }
            LL_LENGTH_REQ => {
                // MaxRxOctets=251, MaxRxTime=2120, MaxTxOctets=251, MaxTxTime=2120
                let rsp = [
                    LL_LENGTH_RSP,
                    251, 0,
                    0x48, 0x08, // 2120 us
                    251, 0,
                    0x48, 0x08,
                ];
                let _ = self.push_tx(3, &rsp, false);
            }
            LL_PHY_REQ => {
                // 1M PHY only (TX=0x01, RX=0x01)
                let _ = self.push_tx(3, &[LL_PHY_RSP, 0x01, 0x01], false);
            }
            _ => {
                let _ = self.push_tx(3, &[LL_UNKNOWN_RSP, op], false);
            }
        }
    }

    /// Drain completed hardware RX descriptors.
    fn drain_rx(&mut self) {
        em_invalidate();
        for _ in 0..EM_RXDESC_COUNT {
            let desc = EM_RXDESC_OFF + self.rx_idx * EM_RXDESC_STRIDE;
            let ptr_word = em_read_u16(desc);
            if ptr_word & 0x8000 == 0 {
                break;
            }
            let rxstat = em_read_u16(desc + 2);
            let rxhdr = em_read_u16(desc + 4);
            let rxclk = (em_read_u16(desc + 8) as u32) | ((em_read_u16(desc + 10) as u32) << 16);
            let rxfcnt = em_read_u16(desc + 12);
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
                    // Resync anchor on first valid SYNC/CRC packet in this event (`0x1303DF84`).
                    if rxstat & 0x01 == 0 {
                        if let Some(c) = &mut self.conn {
                            if !c.rx_in_event {
                                c.rx_in_event = true;
                                c.synced = true;
                                let fine_hus = (0x270i32 - (rxfcnt & 0x3FF) as i32) - 2 * RX_DELAY_1M_US;
                                let (slot, fine) = normalize_time(rxclk, fine_hus);
                                c.anchor_slot = slot;
                                c.anchor_fine = fine;
                                c.last_rx_slot = slot;
                            }
                            if rxstat & 0x08 == 0 {
                                c.last_rx_slot = rxclk;
                            }
                        }
                        // Valid payload (no CRC/MIC/sync/length error: `rxstat & 0x7F == 0`).
                        if rxstat & 0x7F == 0 {
                            let llid = (rxhdr & 0x03) as u8;
                            let mut len = (rxhdr >> 8) as usize;
                            let rx_enc = self.conn.as_ref().is_some_and(|c| c.rx_enc);
                            if rx_enc && len > 4 {
                                len -= 4; // Strip 4-byte MIC (`0x1303DF84` line 182)
                            }
                            if len > 0 && len <= 251 && dataptr + len <= hw::EM_SIZE {
                                let mut data = [0u8; 255];
                                em_read_bytes(dataptr, &mut data[..len]);
                                if llid == 3 {
                                    self.handle_ll_control(&data[..len]);
                                } else if llid == 1 || llid == 2 {
                                    self.push_event(LlEvent::AclRx {
                                        handle: CONN_HANDLE,
                                        llid,
                                        len: len as u8,
                                        data,
                                    });
                                }
                            }
                        } else if rxstat & 0x10 != 0 {
                            // MIC failure -> terminate immediately (BLE spec 0x3D).
                            self.last_disc_reason = 0x3D;
                            self.conn = None;
                            self.mode = Mode::Idle;
                            self.clear_tx_queue();
                            self.push_event(LlEvent::Disconnected { handle: CONN_HANDLE, reason: 0x3D });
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
    pub fn poll(&mut self) {
        if self.mode == Mode::Off {
            return;
        }

        let s1 = read(RWIP_INTSTAT1);
        let mut act_ended = false;
        if s1 != 0 {
            self.last_intstat1 = s1;
            if s1 & 0x8000 != 0 {
                let fifo = read(RWIP_ACTFIFOSTAT);
                self.last_fifostat = fifo;
                write(RWIP_INTACK1, 0x8000);
                // Bit 1 (`0x02`) = ENDACTINT, bit 2 (`0x04`) = SKIPACTINT.
                if fifo & (0x02 | 0x04) != 0 {
                    act_ended = true;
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
            if s0 & 0x10000 != 0 {
                self.last_errstat = read(RWBLE_ERRORTYPESTAT);
            }
            write(RWBLE_INTACK0, s0);
        }

        // Remember mode before draining RX: if CONNECT_IND transitions Advertising -> Connected, `act_ended` belongs
        // to the finished advertising event and must NOT also advance & double-schedule CS1.
        let mode_before = self.mode;
        self.drain_rx();

        if self.mode == Mode::Connected {
            self.pump_conn_tx();
        }

        if act_ended && self.mode == mode_before {
            match self.mode {
                Mode::Advertising => {
                    self.adv_events = self.adv_events.wrapping_add(1);
                    // Add 0..16 half-slots (0..5 ms) pseudo-random advDelay per BLE 5.0 Vol 6 Part B §4.4.2.2
                    // (`0x1303BC5E` line 279) so advertisements do not lockstep-collide with a scanner window.
                    let (now_slot, _) = read_slot_clock();
                    let jitter = ((now_us() as u32 >> 3) ^ self.adv_events.wrapping_mul(7)) % 17;
                    self.next_slot = now_slot.wrapping_add(self.adv_interval_hs + jitter) & SLOT_MASK;
                    self.schedule_adv(self.next_slot);
                }
                Mode::Connected => {
                    self.conn_events = self.conn_events.wrapping_add(1);
                    if let Some(c) = &mut self.conn {
                        c.anchor_slot = c.anchor_slot.wrapping_add(c.interval_hs) & SLOT_MASK;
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
                        self.schedule_conn_event();
                    }
                    _ => {}
                }
            }
        }
    }
}
