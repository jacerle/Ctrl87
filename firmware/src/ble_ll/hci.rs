//! Minimal BLE 5.0 Peripheral HCI command/event/ACL layer over `BleLl` (H4 framing).
//!
//! Bridges standard HCI packets (`0x01` Command, `0x02` ACL Data, `0x04` Event) between a BLE host
//! (`trouble-host` via `bt_hci::controller::ExternalController`) and `BleLl`.

use super::hw;
use super::ll::{BleLl, CONN_HANDLE, LOCAL_LE_FEATURES, LlEvent};

const C2H_CAP: usize = 12;
const C2H_MAX_LEN: usize = 260; // 1 (H4) + 4 (ACL hdr) + 255
#[derive(Clone, Copy)]
struct C2hPacket {
    len: u16,
    buf: [u8; C2H_MAX_LEN],
}

impl C2hPacket {
    const ZERO: Self = Self { len: 0, buf: [0; C2H_MAX_LEN] };
}

static mut C2H_POOL: [C2hPacket; C2H_CAP] = [C2hPacket::ZERO; C2H_CAP];

pub struct HciBridge {
    head: usize,
    len: usize,
    pub cmds_rx: u32,
    pub evts_tx: u32,
    pub c2h_drops: u32,
}

impl HciBridge {
    pub const fn new() -> Self {
        Self {
            head: 0,
            len: 0,
            cmds_rx: 0,
            evts_tx: 0,
            c2h_drops: 0,
        }
    }

    pub fn has_c2h(&self) -> bool {
        self.len > 0
    }

    /// True when the C2H queue has fewer than 3 free slots (reserving headroom for HCI Command Complete / Status
    /// and Disconnection Complete so `drain_rx` applies natural hardware backpressure instead of dropping packets).
    pub fn is_nearly_full(&self) -> bool {
        self.len + 3 > C2H_CAP
    }
    pub fn pop_c2h(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `HciBridge` instance.
        let pkt = unsafe { &(*(&raw const C2H_POOL))[self.head] };
        let n = (pkt.len as usize).min(out.len());
        out[..n].copy_from_slice(&pkt.buf[..n]);
        self.head = (self.head + 1) % C2H_CAP;
        self.len -= 1;
        Some(n)
    }

    fn push_c2h(&mut self, h4_type: u8, payload: &[u8]) {
        if 1 + payload.len() > C2H_MAX_LEN {
            self.c2h_drops = self.c2h_drops.wrapping_add(1);
            return;
        }
        // SAFETY: accessed solely inside `with_ble` (`critical_section`) via single `HciBridge` instance.
        let q = unsafe { &mut *(&raw mut C2H_POOL) };
        if self.len >= C2H_CAP {
            // If full and an urgent HCI Event (`0x04`) arrives, overwrite the oldest queued ACL RX (`0x02`)
            // rather than ever dropping a Command Complete / Status / Disconnection Complete event.
            if h4_type == 0x04 {
                for off in 0..self.len {
                    let idx = (self.head + off) % C2H_CAP;
                    if q[idx].buf[0] == 0x02 {
                        let slot = &mut q[idx];
                        slot.buf[0] = h4_type;
                        slot.buf[1..1 + payload.len()].copy_from_slice(payload);
                        slot.len = (1 + payload.len()) as u16;
                        self.c2h_drops = self.c2h_drops.wrapping_add(1);
                        return;
                    }
                }
            }
            self.c2h_drops = self.c2h_drops.wrapping_add(1);
            return;
        }
        let idx = (self.head + self.len) % C2H_CAP;
        let slot = &mut q[idx];
        slot.buf[0] = h4_type;
        slot.buf[1..1 + payload.len()].copy_from_slice(payload);
        slot.len = (1 + payload.len()) as u16;
        self.len += 1;
        self.evts_tx = self.evts_tx.wrapping_add(1);
    }

    fn push_event(&mut self, event_code: u8, params: &[u8]) {
        let mut tmp = [0u8; 76];
        if 2 + params.len() > tmp.len() {
            self.c2h_drops = self.c2h_drops.wrapping_add(1);
            return;
        }
        tmp[0] = event_code;
        tmp[1] = params.len() as u8;
        tmp[2..2 + params.len()].copy_from_slice(params);
        self.push_c2h(0x04, &tmp[..2 + params.len()]);
    }

    fn push_cmd_complete(&mut self, opcode: u16, status: u8, extra: &[u8]) {
        let mut params = [0u8; 72];
        if 4 + extra.len() > params.len() {
            self.c2h_drops = self.c2h_drops.wrapping_add(1);
            return;
        }
        params[0] = 1; // Num_HCI_Command_Packets
        params[1..3].copy_from_slice(&opcode.to_le_bytes());
        params[3] = status;
        params[4..4 + extra.len()].copy_from_slice(extra);
        self.push_event(0x0E, &params[..4 + extra.len()]);
    }

    fn push_cmd_status(&mut self, opcode: u16, status: u8) {
        let mut params = [0u8; 4];
        params[0] = status;
        params[1] = 1; // Num_HCI_Command_Packets
        params[2..4].copy_from_slice(&opcode.to_le_bytes());
        self.push_event(0x0F, &params);
    }

    /// Drain Link Layer events and convert them into HCI Event / ACL packets, leaving 2 slots free for
    /// synchronous HCI command responses (`Command Complete` / `Command Status`).
    pub fn drain_ll_events(&mut self, ll: &mut BleLl) {
        if self.len + 2 <= C2H_CAP && ll.pending_completed_acl > 0 {
            let count = ll.take_completed_acl();
            let mut p = [0u8; 5];
            p[0] = 1; // Num_Handles
            p[1..3].copy_from_slice(&CONN_HANDLE.to_le_bytes());
            p[3..5].copy_from_slice(&count.to_le_bytes());
            self.push_event(0x13, &p);
        }

        while self.len + 2 <= C2H_CAP {
            let Some(ev) = ll.pop_event() else {
                break;
            };
            match ev {
                LlEvent::None => {}
                LlEvent::Connected {
                    handle,
                    local_addr,
                    peer_addr_type,
                    peer_addr,
                    interval,
                    latency,
                    timeout,
                } => {
                    // LE Enhanced Connection Complete (LE Meta 0x3E, subevent 0x0A, 31 bytes):
                    // supplies `Local_Resolvable_Private_Address = local_addr` so `trouble-host` uses the exact
                    // active per-slot (`BT1`/`BT2`/`BT3`) Static Random Address in LESC `f6` / legacy `c1` pairing!
                    let mut p = [0u8; 31];
                    p[0] = 0x0A; // Subevent = LE Enhanced Connection Complete
                    p[1] = 0x00; // Status = Success
                    p[2..4].copy_from_slice(&handle.to_le_bytes());
                    p[4] = 0x01; // Role = Peripheral
                    p[5] = peer_addr_type;
                    p[6..12].copy_from_slice(&peer_addr);
                    p[12..18].copy_from_slice(&local_addr);
                    // p[18..24] = [0; 6] (Peer RPA = none)
                    p[24..26].copy_from_slice(&interval.to_le_bytes());
                    p[26..28].copy_from_slice(&latency.to_le_bytes());
                    p[28..30].copy_from_slice(&timeout.to_le_bytes());
                    p[30] = 0x00; // Central Clock Accuracy
                    self.push_event(0x3E, &p);
                }
                LlEvent::Disconnected { handle, reason } => {
                    // Flush any reclaimed ACL credits ahead of Disconnection Complete so host credits stay exact.
                    if ll.pending_completed_acl > 0 && self.len + 2 <= C2H_CAP {
                        let count = ll.take_completed_acl();
                        let mut cp = [0u8; 5];
                        cp[0] = 1;
                        cp[1..3].copy_from_slice(&CONN_HANDLE.to_le_bytes());
                        cp[3..5].copy_from_slice(&count.to_le_bytes());
                        self.push_event(0x13, &cp);
                    }
                    let mut p = [0u8; 4];
                    p[0] = 0x00; // Status
                    p[1..3].copy_from_slice(&handle.to_le_bytes());
                    p[3] = reason;
                    self.push_event(0x05, &p);
                }
                LlEvent::LtkRequest { handle, rand, ediv } => {
                    // LE Long Term Key Request (LE Meta 0x3E, subevent 0x05, 13 bytes).
                    let mut p = [0u8; 13];
                    p[0] = 0x05;
                    p[1..3].copy_from_slice(&handle.to_le_bytes());
                    p[3..11].copy_from_slice(&rand);
                    p[11..13].copy_from_slice(&ediv.to_le_bytes());
                    self.push_event(0x3E, &p);
                }
                LlEvent::EncryptionChange { handle, status, enabled } => {
                    let mut p = [0u8; 4];
                    p[0] = status;
                    p[1..3].copy_from_slice(&handle.to_le_bytes());
                    p[3] = enabled;
                    self.push_event(0x08, &p);
                }
                LlEvent::AclRx { handle, llid, len, data } => {
                    // HCI ACL Data: handle(12b) | PB(2b) | BC(2b), length(16b), payload.
                    // PB: 2 = first auto-flushable packet (LLID 2), 1 = continuing fragment (LLID 1).
                    let pb: u16 = if llid == 1 { 1 } else { 2 };
                    let hdr = (handle & 0x0FFF) | (pb << 12);
                    let plen = len as usize;
                    let mut pkt = [0u8; 259];
                    pkt[0..2].copy_from_slice(&hdr.to_le_bytes());
                    pkt[2..4].copy_from_slice(&(len as u16).to_le_bytes());
                    pkt[4..4 + plen].copy_from_slice(&data[..plen]);
                    self.push_c2h(0x02, &pkt[..4 + plen]);
                }
            }
        }
    }

    /// Handle one Host→Controller H4 packet (`0x01` Command or `0x02` ACL Data).
    pub fn handle_h2c(&mut self, ll: &mut BleLl, h4: &[u8]) {
        if h4.is_empty() {
            return;
        }
        match h4[0] {
            0x01 if h4.len() >= 4 => {
                let opcode = u16::from_le_bytes([h4[1], h4[2]]);
                let plen = h4[3] as usize;
                let params = if 4 + plen <= h4.len() { &h4[4..4 + plen] } else { &h4[4..] };
                self.cmds_rx = self.cmds_rx.wrapping_add(1);
                self.handle_cmd(ll, opcode, params);
            }
            0x02 if h4.len() >= 5 => {
                let hdr = u16::from_le_bytes([h4[1], h4[2]]);
                let pb = ((hdr >> 12) & 0x03) as u8;
                let dlen = u16::from_le_bytes([h4[3], h4[4]]) as usize;
                if 5 + dlen <= h4.len() {
                    let _ = ll.queue_acl_tx(pb, &h4[5..5 + dlen]);
                }
            }
            _ => {}
        }
    }

    fn handle_cmd(&mut self, ll: &mut BleLl, opcode: u16, p: &[u8]) {
        match opcode {
            // Link Control
            0x0406 => {
                // Disconnect: if not connected, return Unknown Connection Identifier (`0x02`) so host never hangs
                // waiting for `Disconnection Complete`.
                let reason = p.get(2).copied().unwrap_or(0x13);
                if ll.disconnect(reason) {
                    self.push_cmd_status(opcode, 0x00);
                } else {
                    self.push_cmd_status(opcode, 0x02);
                }
            }
            0x041D => {
                // Read Remote Version Information -> Unsupported (`0x01`) via Command Status so async callers resolve cleanly.
                self.push_cmd_status(opcode, 0x01);
            }

            // Controller & Baseband
            0x0C01 | 0x0C63 => {
                // Set Event Mask / Page 2
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x0C03 => {
                // Reset: abort any active advertising or connection and clear queues cleanly.
                ll.hci_reset();
                self.push_cmd_complete(opcode, 0x00, &[]);
            }

            // Informational Parameters
            0x1001 => {
                // Read Local Version Information (HCI 5.0 = 0x09, LMP 5.0 = 0x09, CEVA 0x000E)
                self.push_cmd_complete(opcode, 0x00, &[0x09, 0x01, 0x00, 0x09, 0x0E, 0x00, 0x01, 0x00]);
            }
            0x1002 => {
                // Read Local Supported Commands (64 bytes, only commands implemented by `handle_cmd`!)
                // BLE Core Spec Vol 4 Part E §6.27:
                let mut cmds = [0u8; 64];
                cmds[0] = 0x20;  // bit 5: Disconnect (0x0406)
                cmds[5] = 0xC0;  // bit 6: Set Event Mask (0x0C01), bit 7: Reset (0x0C03)
                cmds[14] = 0xB8; // bits 3,4,5,7: 0x1001, 0x1002, 0x1003, 0x1005
                cmds[15] = 0x02; // bit 1: Read BD_ADDR (0x1009)
                cmds[22] = 0x04; // bit 2: Set Event Mask Page 2 (0x0C63)
                cmds[25] = 0xF7; // bits 0,1,2,4,5,6,7: 0x2001, 0x2002, 0x2003, 0x2005, 0x2006, 0x2007, 0x2008
                cmds[26] = 0xC3; // bits 0,1: 0x2009, 0x200A; bits 6,7: 0x200F, 0x2010
                cmds[27] = 0xC7; // bits 0,1,2: 0x2011..0x2013; bits 6,7: LE Encrypt (0x2017), LE Rand (0x2018)
                cmds[28] = 0x0E; // bits 1,2,3: LE LTK Reply (0x201A), Neg Reply (0x201B), Supported States (0x201C)
                cmds[33] = 0xF0; // bits 4,5,6,7: Data Length (0x2022..0x2024), Add Resolving (0x2027)
                cmds[34] = 0xE7; // bits 0,1,2,5,6,7: 0x2028..0x202A, 0x202D..0x202F (P-256 bits 3,4 = 0)
                cmds[35] = 0x04; // bit 2: LE Set PHY (0x2032)
                cmds[38] = 0x80; // bit 7: LE Read Transmit Power (0x204B)
                cmds[39] = 0x04; // bit 2: LE Set Privacy Mode (0x204E)
                self.push_cmd_complete(opcode, 0x00, &cmds);
            }
            0x1003 => {
                // Read Local Supported Features (bit 38 = LE Supported, bit 37 = BR/EDR Not Supported)
                self.push_cmd_complete(opcode, 0x00, &[0x00, 0x00, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00]);
            }
            0x1005 => {
                // Read Buffer Size (BR/EDR unused, return small nonzero)
                self.push_cmd_complete(opcode, 0x00, &[0xFB, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00]);
            }
            0x1009 => {
                // Read BD_ADDR
                let addr = if ll.addr == [0; 6] { hw::default_addr() } else { ll.addr };
                self.push_cmd_complete(opcode, 0x00, &addr);
            }

            // LE Controller Commands (OGF 0x08)
            0x2001 => {
                // LE Set Event Mask
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x2002 => {
                // LE Read Buffer Size: 251-byte packets, 3 slots
                self.push_cmd_complete(opcode, 0x00, &[251, 0, 3]);
            }
            0x2003 => {
                // LE Read Local Supported Features
                self.push_cmd_complete(opcode, 0x00, &LOCAL_LE_FEATURES);
            }
            0x2005 => {
                // LE Set Random Address: during initialization `trouble-host` passes the initial slot 0 address;
                // keep `ll.addr` if `set_ble_slot_addr` already selected a specific slot (`BT1`/`BT2`/`BT3`).
                if p.len() >= 6 {
                    if ll.addr == [0; 6] {
                        let mut addr = [0u8; 6];
                        addr.copy_from_slice(&p[..6]);
                        ll.set_random_addr(addr);
                    }
                    self.push_cmd_complete(opcode, 0x00, &[]);
                } else {
                    self.push_cmd_complete(opcode, 0x12, &[]);
                }
            }
            0x2006 => {
                // LE Set Advertising Parameters (`interval_min(2)`, `interval_max(2)`, `adv_type(1)`,
                // `own_addr_type(1)`, `peer_addr_type(1)`, `peer_addr(6)`, `channel_map(1)`, `filter_policy(1)`)
                // Byte layout: [0..2]=interval_min, [2..4]=interval_max, [4]=adv_type, [5]=own_addr_type,
                // [6]=peer_addr_type, [7..13]=peer_addr, [13]=channel_map, [14]=filter_policy.
                if p.len() >= 15 {
                    let interval_min = u16::from_le_bytes([p[0], p[1]]);
                    let own_random = (p[5] & 0x01) != 0;
                    let ch_map = p[13];
                    ll.set_adv_params(interval_min, own_random, ch_map);
                } else if p.len() >= 2 {
                    let interval_min = u16::from_le_bytes([p[0], p[1]]);
                    ll.set_adv_params(interval_min, true, 0x07);
                }
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x2007 => {
                // LE Read Advertising Physical Channel Tx Power (+9 dBm)
                self.push_cmd_complete(opcode, 0x00, &[9]);
            }
            0x2008 => {
                // LE Set Advertising Data
                if !p.is_empty() {
                    let n = (p[0] as usize).min(31).min(p.len() - 1);
                    ll.set_adv_data(&p[1..1 + n]);
                }
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x2009 => {
                // LE Set Scan Response Data
                if !p.is_empty() {
                    let n = (p[0] as usize).min(31).min(p.len() - 1);
                    ll.set_scan_rsp_data(&p[1..1 + n]);
                }
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x200A => {
                // LE Set Advertising Enable
                let en = p.first().copied().unwrap_or(0) != 0;
                ll.set_adv_enable(en);
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x200F => {
                // LE Read Filter Accept List Size (0 = host handles filtering)
                self.push_cmd_complete(opcode, 0x00, &[0]);
            }
            0x2010 | 0x2011 | 0x2012 => {
                // Filter Accept List Clear/Add/Remove
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x2013 => {
                // LE Connection Update (async command): Peripheral cannot directly send `LL_CONNECTION_UPDATE_IND`;
                // return Command Status `0x1A` (`Unsupported Remote Feature`) so `trouble-host` falls back cleanly
                // to L2CAP Connection Parameter Update Request!
                self.push_cmd_status(opcode, 0x1A);
            }
            0x2017 => {
                // LE Encrypt (16 B key + 16 B plaintext -> 16 B ciphertext via hardware AES)
                if p.len() >= 32 {
                    let mut key = [0u8; 16];
                    let mut pt = [0u8; 16];
                    key.copy_from_slice(&p[0..16]);
                    pt.copy_from_slice(&p[16..32]);
                    let ct = hw::aes128_encrypt(&key, &pt);
                    self.push_cmd_complete(opcode, 0x00, &ct);
                } else {
                    self.push_cmd_complete(opcode, 0x12, &[]);
                }
            }
            0x2018 => {
                // LE Rand (8 bytes from hardware AES-whitened CSPRNG pool)
                let rnd = hw::csprng_bytes16();
                self.push_cmd_complete(opcode, 0x00, &rnd[0..8]);
            }
            0x201A => {
                // LE Long Term Key Request Reply: handle(2) + LTK(16)
                if p.len() >= 18 {
                    let mut ltk = [0u8; 16];
                    ltk.copy_from_slice(&p[2..18]);
                    self.push_cmd_complete(opcode, 0x00, &CONN_HANDLE.to_le_bytes());
                    ll.ltk_reply(&ltk);
                } else {
                    self.push_cmd_complete(opcode, 0x12, &CONN_HANDLE.to_le_bytes());
                }
            }
            0x201B => {
                // LE Long Term Key Request Negative Reply: handle(2)
                self.push_cmd_complete(opcode, 0x00, &CONN_HANDLE.to_le_bytes());
                ll.ltk_negative_reply();
            }
            0x201C => {
                // LE Read Supported States (advertising + peripheral connection)
                self.push_cmd_complete(opcode, 0x00, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x03, 0x00, 0x00]);
            }
            0x2022 => {
                // LE Set Data Length
                self.push_cmd_complete(opcode, 0x00, &CONN_HANDLE.to_le_bytes());
            }
            0x2023 => {
                // LE Read Suggested Default Data Length (251 octets, 2120 us)
                self.push_cmd_complete(opcode, 0x00, &[251, 0, 0x48, 0x08]);
            }
            0x2024 => {
                // LE Write Suggested Default Data Length
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x202A => {
                // LE Read Resolving List Size (0 = host resolves RPAs)
                self.push_cmd_complete(opcode, 0x00, &[0]);
            }
            0x2027 | 0x2028 | 0x2029 | 0x202D | 0x202E | 0x204E => {
                // Resolving list / privacy commands
                self.push_cmd_complete(opcode, 0x00, &[]);
            }
            0x202F => {
                // LE Read Maximum Data Length (251, 2120, 251, 2120)
                self.push_cmd_complete(opcode, 0x00, &[251, 0, 0x48, 0x08, 251, 0, 0x48, 0x08]);
            }
            0x2032 => {
                // LE Set PHY -> Command Status OK + LE PHY Update Complete (1M/1M)
                self.push_cmd_status(opcode, 0x00);
                let mut ev = [0u8; 6];
                ev[0] = 0x0C; // Subevent = LE PHY Update Complete
                ev[1] = 0x00; // Status
                ev[2..4].copy_from_slice(&CONN_HANDLE.to_le_bytes());
                ev[4] = 0x01; // TX PHY = 1M
                ev[5] = 0x01; // RX PHY = 1M
                self.push_event(0x3E, &ev);
            }
            0x204B => {
                // LE Read Transmit Power (-25 .. +9 dBm)
                self.push_cmd_complete(opcode, 0x00, &[(-25i8) as u8, 9]);
            }
            _ => {
                // Unknown HCI command -> return error 0x01 cleanly so host never stalls.
                self.push_cmd_complete(opcode, 0x01, &[]);
            }
        }
    }
}
