//! The SmartRF device role: the keyboard's side of the vendor's proprietary 2.4 GHz link, so our firmware can type
//! through the unmodified vendor dongle (`0x0102`, the host). Reconstructed from the keyboard's fw 1.13
//! (`srf_link_layer_device.c`) and checked against the dongle's host code; docs/hardware.md, "SmartRF link layer".
//! Addresses are fw 1.13 unless marked "dongle".
//!
//! - **Pairing record:** `PairInfo::from_kv` reads `/srf/pair_info` from the vendor's KV store in the keyboard's flash.
//!   Only read: pairing itself (pipe 6) is not implemented, so without the vendor's record the radio cannot connect.
//! - **Connecting:** a connect request (20 bytes) on RF channel 4 to the pairing base address `0xF5D7F4F2`, pipe 0 with
//!   the record's prefix, PID 0, flag (`0xA020018C` bit 0) 1; the answer has to come within the 200 µs receive window
//!   (`0xA0200074`). The next request goes 1000 µs after the previous attempt (1352 µs apart on air), for 20 s (the
//!   vendor's 20 000 OS ticks); then the device reports `ConnectFailed` and waits for `wake` (a key press).
//! - **Connected:** the base address becomes the record's generator word; the first connection event is 65 000 µs after
//!   the connect response (`0xA02000A4`, the time the engine latched at its start), then one every 100 000 µs on a
//!   strict grid of the engine's µs timer. Each event hops (BLE channel selection #1, `radio::Hop`, from the index the
//!   request carried) and sends one data packet: the oldest queued report (`12 0B` + the 8-byte boot report) or the
//!   keep-alive `52` (header bit 6 = an event's first packet), with up to 20 tries under the same PID. An answer counts
//!   if it is valid (status bits 2, 4, 6), on pipe 0, of type `0x12` and carries the PID sent (`0x30009D28`); then the
//!   PID counts up (0–3). 16 failed events in a row lose the link: back to connect requests.
//! - **Between events** (`0x3000A4D6`): a queued report goes at once, on the last event's channel, where the dongle
//!   listens until its next event, retried until answered while the next event is at least `BETWEEN_GUARD_US` away
//!   (the vendor's bound is 171 µs, `0x3000AE6E`). This is what makes typing fast; it does not count as an event.
//! - Events that passed while the polling loop was elsewhere are hopped over (and count as failed), so the device stays
//!   on the dongle's channel sequence.
//!
//! Polled: `Device::poll` runs on every pass of the polling loop and does at most one exchange per call (a packet, then
//! at once the answer's window: about 0.3 ms of busy-waiting). All times are on the engine's µs timer
//! (`radio::timer`), which wraps after 71 minutes; comparisons are by signed distance.

use crate::flash;
use crate::radio::{self, Hop, Radio, RxBuf, RxInfo};

/// The pairing base address (connect and pair requests).
const PAIR_BASE: u32 = 0xF5D7_F4F2;
/// RF channel of the connect requests (`0xA0200134` = `0x9F04` in the vendor's trace).
const CONNECT_CHANNEL: u8 = 4;
/// The keyboard's SmartRF configuration (`0x2000BEA4`): the connection interval, the delay from the connect response
/// to the first event (both µs), the 4-bit field of request byte 11, and the failed events that lose the link.
const INTERVAL_US: u32 = 100_000;
const FIRST_EVENT_US: u16 = 65_000;
const REQUEST_FIELD: u8 = 0x0F;
const LINK_LOST_EVENTS: u8 = 16;
/// The hop increment and channel map of the request (indices 6, 20 and 32).
const HOP_INCREMENT: u8 = 5;
const CHANNEL_MAP: [u8; 5] = [0x40, 0x00, 0x10, 0x00, 0x01];
/// Gap after an unanswered connect request, and the connect window (20 000 OS ticks of 1 ms, hypothesis).
const REQUEST_GAP_US: u32 = 1_000;
const CONNECT_WINDOW_US: u32 = 20_000_000;
/// Tries of an event's packet (`0x30009E6A`).
const EVENT_TRIES: u8 = 20;
/// A report goes between events only while the next event is at least this far away, and an event's retries stop that
/// close to the next one. The vendor uses 171 µs; we keep room for one whole exchange and the polling loop's jitter.
const BETWEEN_GUARD_US: u32 = 1_000;
/// Bounds of our busy-waits on the engine: it ends a reception by itself after the 200 µs receive window that
/// `Radio::start` sets for `Board::Keyboard` (status bit 18), and a transmission of at most 20 bytes takes well under
/// 100 µs at 4 Mbit/s.
const TX_LIMIT_US: u32 = 2_000;
const RX_LIMIT_US: u32 = 1_200;
/// Reports waiting to go out. When full, the newest is replaced, so the latest state still goes out.
const QUEUE: usize = 8;

/// Link-layer header (payload byte 0): bits 4:0 the type, bit 6 an event's first packet.
const TYPE_MASK: u8 = 0x1F;
const TYPE_CONTROL: u8 = 0x10;
const TYPE_DATA: u8 = 0x12;
const EVENT_START: u8 = 0x40;
/// Byte 1 of a key report: the boot keyboard report follows (as on air, 2026-11-14).
const KEY_REPORT: u8 = 0x0B;
/// Opcodes of control packets (bytes 1–4).
const OP_CONNECT_REQUEST: u32 = 0;
const OP_CONNECT_RESPONSE: u32 = 1;

/// The KV store of the vendor firmware (EasyFlash, "KV40" records): two 4 KiB sectors at the end of the vendor's
/// settings area. A sector starts with a 16-byte header ("EF40" at +4); records follow it unaligned, each with a
/// 24-byte header: status (+0: `0xBF` written, `0xEF` deleted, `0xFF` unused = end of the sector), "KV40" (+4), the
/// record's total length (+8), a CRC (+12), the name length (+16, one byte), the value length (+20); then the name and
/// the value.
const KV_START: u32 = 0xEE000;
const KV_SECTORS: u32 = 2;
const KV_SECTOR_BYTES: u32 = 0x1000;
const KV_SECTOR_HEADER: u32 = 16;
const KV_RECORD_HEADER: u32 = 24;
const KV_WRITTEN: u8 = 0xBF;
const KV_UNUSED: u8 = 0xFF;
const PAIR_NAME: &[u8; 14] = b"/srf/pair_info";

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Signed distance from now to `t` on the engine's wrapping µs timer.
fn until(t: u32) -> i32 {
    t.wrapping_sub(radio::timer()) as i32
}

/// The pairing record the dongle sent in its pair response (`pair_info`, five little-endian words), as the vendor
/// stores it: magic, the keyboard's address, the dongle's address, the generator's first output (the connection's
/// base address), and the XOR of the three, whose low byte is pipe 0's prefix.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PairInfo {
    pub device: u32,
    pub host: u32,
    pub generator: u32,
    pub check: u32,
}

/// Why `PairInfo::from_kv` found no record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KvError {
    /// The flash could not be read.
    Flash,
    /// No written `/srf/pair_info` record (the keyboard was never paired, or the store is not the vendor's).
    NotFound,
    /// A record exists, but not with 20 bytes, the magic and a correct XOR.
    Invalid,
}

impl PairInfo {
    pub const MAGIC: u32 = 0xF180_D485;

    /// The 20-byte record, if it has the magic and a correct XOR (the checks of the vendor's `0x1303174C`, apart from
    /// comparing the device address with our eFuse).
    pub fn parse(b: &[u8]) -> Option<Self> {
        if b.len() != 20 || le32(b) != Self::MAGIC {
            return None;
        }
        let p =
            PairInfo { device: le32(&b[4..]), host: le32(&b[8..]), generator: le32(&b[12..]), check: le32(&b[16..]) };
        (p.device ^ p.host ^ p.generator == p.check).then_some(p)
    }

    /// Pipe 0's prefix byte.
    pub fn prefix(&self) -> u8 {
        self.check as u8
    }

    /// The first written `/srf/pair_info` record of the vendor's KV store that passes `parse`. Only reads the flash.
    pub fn from_kv() -> Result<Self, KvError> {
        let read = |offset: u32, buf: &mut [u8]| flash::read_raw(offset, buf).map_err(|_| KvError::Flash);
        let mut invalid = false;
        for sector in (0..KV_SECTORS).map(|s| KV_START + s * KV_SECTOR_BYTES) {
            let end = sector + KV_SECTOR_BYTES;
            let mut header = [0u8; 8];
            read(sector, &mut header)?;
            if &header[4..8] != b"EF40" {
                continue;
            }
            let mut at = sector + KV_SECTOR_HEADER;
            while at + KV_RECORD_HEADER <= end {
                let mut h = [0u8; KV_RECORD_HEADER as usize];
                read(at, &mut h)?;
                let total = le32(&h[8..]);
                if h[0] == KV_UNUSED || &h[4..8] != b"KV40" || total < KV_RECORD_HEADER || total > end - at {
                    break;
                }
                let (name_len, value_len) = (h[16] as u32, le32(&h[20..]));
                if h[0] == KV_WRITTEN
                    && name_len == PAIR_NAME.len() as u32
                    && value_len <= total - KV_RECORD_HEADER - name_len
                {
                    let mut name = [0u8; PAIR_NAME.len()];
                    read(at + KV_RECORD_HEADER, &mut name)?;
                    if &name == PAIR_NAME {
                        let mut value = [0u8; 20];
                        if value_len == 20 {
                            read(at + KV_RECORD_HEADER + name_len, &mut value)?;
                            if let Some(p) = PairInfo::parse(&value) {
                                return Ok(p);
                            }
                        }
                        invalid = true;
                    }
                }
                at += total;
            }
        }
        Err(if invalid { KvError::Invalid } else { KvError::NotFound })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Off,
    /// Sending connect requests until the window ends.
    Connecting,
    Connected,
    /// The connect window ended without an answer (the vendor's `SRF_EVENT_CONNECTE_FAILED`); `wake` starts again.
    Failed,
}

/// What `poll` reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    Connected,
    /// 16 failed events in a row; connecting again.
    LinkLost,
    /// The connect window is over.
    ConnectFailed,
}

/// Counters since `start`, for the console.
#[derive(Clone, Copy)]
pub struct Stats {
    pub requests: u32,
    pub connects: u32,
    pub events_ok: u32,
    /// Events without an accepted answer, including the skipped ones.
    pub events_failed: u32,
    /// Events whose time passed while the polling loop was elsewhere.
    pub events_skipped: u32,
    pub reports_at_events: u32,
    pub reports_between: u32,
    /// Reports replaced in a full queue.
    pub reports_replaced: u32,
    /// Data packets without an accepted answer (at and between events).
    pub retries: u32,
    pub link_losses: u32,
    /// Connect windows that ended without an answer.
    pub windows_over: u32,
    /// Transmissions or receptions the engine did not finish within our bounds.
    pub engine_timeouts: u32,
    /// µs from `queue` to the accepted answer, over all reports sent.
    pub latency_sum_us: u64,
    pub latency_max_us: u32,
    /// Answers that carried host data after the header, and the last such data (byte 0: 0 = probably the LED state in
    /// byte 1, 1 = the host asks to disconnect, 2 = other data; keyboard callback `0x30008E46` event `0xF`).
    pub host_data: u32,
    pub host_last: [u8; 16],
    pub host_last_len: u8,
}

impl Stats {
    const fn new() -> Self {
        Stats {
            requests: 0,
            connects: 0,
            events_ok: 0,
            events_failed: 0,
            events_skipped: 0,
            reports_at_events: 0,
            reports_between: 0,
            reports_replaced: 0,
            retries: 0,
            link_losses: 0,
            windows_over: 0,
            engine_timeouts: 0,
            latency_sum_us: 0,
            latency_max_us: 0,
            host_data: 0,
            host_last: [0; 16],
            host_last_len: 0,
        }
    }

    pub fn reports(&self) -> u32 {
        self.reports_at_events + self.reports_between
    }
}

#[derive(Clone, Copy)]
struct Queued {
    report: [u8; 8],
    /// Engine time of `queue`, for the latency.
    at: u32,
}

/// The device's link layer. One instance, used by the polling loop only.
pub struct Device {
    state: State,
    pair: PairInfo,
    /// The unmapped channel index of the next event.
    hop: Hop,
    /// RF channel of the current or last event.
    channel: u8,
    pid: u8,
    /// Connecting: the end of the window and the time of the next request.
    deadline: u32,
    next_try: u32,
    /// Connected: the time of the connect response, and of the next event (once an event has started, the one after).
    connected_at: u32,
    next_event: u32,
    in_event: bool,
    tries: u8,
    /// Failed events in a row.
    failed: u8,
    /// An event has ended since the connection: there is a last event's channel to send on.
    had_event: bool,
    queue: [Queued; QUEUE],
    head: usize,
    len: usize,
    tx: [u8; 20],
    rx: RxBuf,
    pub stats: Stats,
}

impl Device {
    pub const fn new() -> Self {
        Device {
            state: State::Off,
            pair: PairInfo { device: 0, host: 0, generator: 0, check: 0 },
            hop: Hop { index: 0, increment: HOP_INCREMENT, map: CHANNEL_MAP },
            channel: CONNECT_CHANNEL,
            pid: 0,
            deadline: 0,
            next_try: 0,
            connected_at: 0,
            next_event: 0,
            in_event: false,
            tries: 0,
            failed: 0,
            had_event: false,
            queue: [Queued { report: [0; 8], at: 0 }; QUEUE],
            head: 0,
            len: 0,
            tx: [0; 20],
            rx: RxBuf::new(),
            stats: Stats::new(),
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn pair(&self) -> PairInfo {
        self.pair
    }

    /// Engine time of the last connect response.
    pub fn connected_at(&self) -> u32 {
        self.connected_at
    }

    /// Reports waiting.
    pub fn queued(&self) -> usize {
        self.len
    }

    /// The RF channel of the current or last event (4 while connecting).
    pub fn channel(&self) -> u8 {
        self.channel
    }

    /// Start connecting with `pair`. The radio must have run the keyboard's start (`Radio::start` with
    /// `Board::Keyboard`, which sets the 200 µs receive window). Starts the engine's timer as the vendor's link-layer
    /// init does (`0x13032824`, `0x130319A2`) and clears the counters and the queue.
    pub fn start(&mut self, r: &Radio, pair: PairInfo) {
        radio::timer_start();
        self.pair = pair;
        self.stats = Stats::new();
        self.len = 0;
        self.connect(r);
    }

    /// Stop; the caller stops the radio.
    pub fn stop(&mut self) {
        self.state = State::Off;
        self.len = 0;
    }

    /// After `ConnectFailed`: connect again with a new window (the application's answer to a key press).
    pub fn wake(&mut self, r: &Radio) {
        if self.state == State::Failed {
            self.connect(r);
        }
    }

    /// Queue a boot keyboard report (modifiers, reserved, six keys). Dropped while off.
    pub fn queue(&mut self, report: [u8; 8]) {
        if self.state == State::Off {
            return;
        }
        let entry = Queued { report, at: radio::timer() };
        if self.len == QUEUE {
            self.queue[(self.head + QUEUE - 1) % QUEUE] = entry;
            self.stats.reports_replaced += 1;
        } else {
            self.queue[(self.head + self.len) % QUEUE] = entry;
            self.len += 1;
        }
    }

    /// Run the link layer: at most one exchange (about 0.3 ms). Call on every pass of the polling loop.
    pub fn poll(&mut self, r: &Radio) -> Option<Event> {
        match self.state {
            State::Off | State::Failed => None,
            State::Connecting => self.poll_connecting(r),
            State::Connected => self.poll_connected(r),
        }
    }

    /// Connect requests from now on: pairing address, channel 4, a new window.
    fn connect(&mut self, r: &Radio) {
        r.set_device_address(PAIR_BASE, self.pair.prefix());
        r.set_channel(CONNECT_CHANNEL);
        self.channel = CONNECT_CHANNEL;
        let now = radio::timer();
        self.deadline = now.wrapping_add(CONNECT_WINDOW_US);
        self.next_try = now;
        self.in_event = false;
        self.state = State::Connecting;
    }

    fn poll_connecting(&mut self, r: &Radio) -> Option<Event> {
        if until(self.deadline) <= 0 {
            self.state = State::Failed;
            self.stats.windows_over += 1;
            return Some(Event::ConnectFailed);
        }
        if until(self.next_try) > 0 {
            return None;
        }
        // 10 | opcode 0 | interval | first-event delay | field, failed events | channel index, hop, map.
        self.tx[0] = TYPE_CONTROL;
        self.tx[1..5].copy_from_slice(&OP_CONNECT_REQUEST.to_le_bytes());
        self.tx[5..9].copy_from_slice(&INTERVAL_US.to_le_bytes());
        self.tx[9..11].copy_from_slice(&FIRST_EVENT_US.to_le_bytes());
        self.tx[11] = REQUEST_FIELD;
        self.tx[12] = LINK_LOST_EVENTS;
        self.tx[13] = self.hop.index;
        self.tx[14] = self.hop.increment;
        self.tx[15..20].copy_from_slice(&self.hop.map);
        self.stats.requests += 1;
        let answer = self.exchange(r, 20, 0);
        let accepted = answer.as_ref().is_some_and(|i| {
            i.len() >= 5 && self.rx[0] & TYPE_MASK == TYPE_CONTROL && le32(&self.rx[1..5]) == OP_CONNECT_RESPONSE
        });
        let Some(info) = answer.filter(|_| accepted) else {
            self.next_try = radio::timer().wrapping_add(REQUEST_GAP_US);
            return None;
        };
        let t = if info.time != 0 { info.time } else { radio::timer() };
        r.set_device_address(self.pair.generator, self.pair.prefix());
        self.connected_at = t;
        self.next_event = t.wrapping_add(FIRST_EVENT_US as u32);
        self.pid = 0;
        self.in_event = false;
        self.failed = 0;
        self.had_event = false;
        self.state = State::Connected;
        self.stats.connects += 1;
        Some(Event::Connected)
    }

    fn poll_connected(&mut self, r: &Radio) -> Option<Event> {
        if self.in_event {
            if self.tries >= EVENT_TRIES || until(self.next_event) < BETWEEN_GUARD_US as i32 {
                return self.end_event(r, false);
            }
            return self.event_try(r);
        }
        if until(self.next_event) <= 0 {
            // Hop over events that passed while we were elsewhere: the dongle has moved on to the next channel.
            while until(self.next_event.wrapping_add(INTERVAL_US - BETWEEN_GUARD_US)) <= 0 {
                self.hop.advance();
                self.next_event = self.next_event.wrapping_add(INTERVAL_US);
                self.stats.events_skipped += 1;
                if let Some(e) = self.event_failed(r) {
                    return Some(e);
                }
            }
            self.channel = radio::rf_channel(self.hop.mapped(), r.rate);
            self.hop.advance();
            self.next_event = self.next_event.wrapping_add(INTERVAL_US);
            r.set_channel(self.channel);
            self.in_event = true;
            self.tries = 0;
            return self.event_try(r);
        }
        if self.had_event && self.len > 0 && until(self.next_event) >= BETWEEN_GUARD_US as i32 {
            self.load_report();
            if self.answered(r, 10) {
                self.pop_report();
                self.stats.reports_between += 1;
            } else {
                self.stats.retries += 1;
            }
        }
        None
    }

    /// One try of the event's packet: the oldest report, else the keep-alive.
    fn event_try(&mut self, r: &Radio) -> Option<Event> {
        self.tries += 1;
        let report = self.len > 0;
        let len = if report {
            self.load_report();
            10
        } else {
            self.tx[0] = TYPE_DATA | EVENT_START;
            1
        };
        if !self.answered(r, len) {
            self.stats.retries += 1;
            return None;
        }
        if report {
            self.pop_report();
            self.stats.reports_at_events += 1;
        }
        self.end_event(r, true)
    }

    fn end_event(&mut self, r: &Radio, ok: bool) -> Option<Event> {
        self.in_event = false;
        self.had_event = true;
        if ok {
            self.failed = 0;
            self.stats.events_ok += 1;
            return None;
        }
        self.event_failed(r)
    }

    fn event_failed(&mut self, r: &Radio) -> Option<Event> {
        self.stats.events_failed += 1;
        self.failed += 1;
        if self.failed < LINK_LOST_EVENTS {
            return None;
        }
        self.stats.link_losses += 1;
        self.connect(r);
        Some(Event::LinkLost)
    }

    fn load_report(&mut self) {
        self.tx[0] = TYPE_DATA;
        self.tx[1] = KEY_REPORT;
        self.tx[2..10].copy_from_slice(&self.queue[self.head].report);
    }

    fn pop_report(&mut self) {
        let latency = radio::timer().wrapping_sub(self.queue[self.head].at);
        self.stats.latency_sum_us += latency as u64;
        self.stats.latency_max_us = self.stats.latency_max_us.max(latency);
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
    }

    /// Send the first `len` bytes of `tx` as a data packet with the current PID; true if the answer is accepted (type
    /// `0x12` with our PID), which moves the PID on. Host data in the answer is recorded.
    fn answered(&mut self, r: &Radio, len: usize) -> bool {
        let Some(info) = self.exchange(r, len, self.pid) else { return false };
        if info.len() < 1 || self.rx[0] & TYPE_MASK != TYPE_DATA || info.pid() != self.pid as u32 {
            return false;
        }
        self.pid = (self.pid + 1) & 3;
        if info.len() > 1 {
            let n = (info.len() - 1).min(self.stats.host_last.len());
            self.stats.host_last[..n].copy_from_slice(&self.rx[1..1 + n]);
            self.stats.host_last_len = n as u8;
            self.stats.host_data += 1;
        }
        true
    }

    /// One exchange as the keyboard does it: transmit the first `len` bytes of `tx` on pipe 0 with `pid` and the flag
    /// set, then receive at once (the 200 µs window). The reception, if valid and on pipe 0.
    fn exchange(&mut self, r: &Radio, len: usize, pid: u8) -> Option<RxInfo> {
        r.tx_start(&self.tx[..len], 0, pid, true);
        let start = radio::timer();
        while r.done_poll().is_none() {
            if radio::timer().wrapping_sub(start) > TX_LIMIT_US {
                r.abort();
                self.stats.engine_timeouts += 1;
                return None;
            }
        }
        r.rx_start(&mut self.rx);
        let start = radio::timer();
        loop {
            if let Some(info) = r.rx_poll(&mut self.rx) {
                return (info.valid() && info.pipe() == 0).then_some(info);
            }
            if radio::timer().wrapping_sub(start) > RX_LIMIT_US {
                r.abort();
                self.stats.engine_timeouts += 1;
                return None;
            }
        }
    }
}
