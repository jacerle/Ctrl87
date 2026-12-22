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
//! - **Connected:** the base address becomes the record's generator word; the first connection event is due 65 000 µs
//!   after the connect response (`0xA02000A4`, the time the engine latched at its start), plus the event delay
//!   (`Device::event_delay`, default `EVENT_DELAY_US`).
//!   Each event hops (BLE channel selection #1, `radio::Hop`, from the index the request carried) and sends one data
//!   packet, tried up to `EVENT_TRIES` times (or `EVENT_TRIES_REPORT` while a report is queued or in flight; fw 1.13
//!   uses 21, which is 6.6 ms). An answer counts if it is valid (status bits 2, 4, 6), on pipe 0, of type `0x12`
//!   and carries the PID sent or the one before it; then the PID counts up (0–3). The dongle answers with the PID it
//!   stored last and stores the received one only after its answer has gone out (dongle `0x3000A33C`–`0x3000A344`
//!   answer, `0x3000A3A8`–`0x3000A3C8` store), so the answer to a new packet carries the previous PID and only a
//!   retransmission is answered with its own. Both mean that the dongle has the packet (confirmed on the keyboard
//!   2026-11-15: the retransmission after an answer with the previous PID was always answered with the PID sent).
//!   8 failed events in a row lose the link: back to connect requests (negotiated via connect request byte 12).
//! - **Re-anchoring:** after an answered event the next one is due at the start of the answered try plus the interval,
//!   as in fw 1.13 (transport `0x3000AB08`: events 12, 13 and 14 set the compare to `0xA0200094` + 100 000, read after
//!   the transmit start and after the answer). The dongle re-anchors its own next event on every event packet it
//!   answers (header bit 6, or on 1.05 the first valid data packet after a host event; dongle transport `0x3000AD4E`
//!   event 13, 1.05 `0x3000B188` event 13), so both sides follow each other instead of two free-running grids.
//!   **Unlike fw 1.13**, a failed event keeps the grid (`event_due` + interval) when the next event is on another
//!   channel, so uplink losses do not put us behind the dongle's hops (seen with dongle 1.05 on 2026-11-23: 3 hops
//!   ahead, 43 % failed events). When the next event uses the **same** RF channel (e.g. `44 -> 44` in our map), it
//!   anchors on the last try (`last_tx` + interval + `event_delay`) instead, so even if the last try was heard by the
//!   dongle and its answer lost on the downlink, the dongle has hopped before the next event begins and cannot answer
//!   the new event on the old hop (`-1` hop desync). Each failed event on a different next channel also records its
//!   elapsed span (`fail_shift_us`) so the next event keeps trying at least `SHIFT_MARGIN_US` past it, reaching past a
//!   downlink-loss-shifted hop plus dongle 1.05's aborted flag even across polling-loop jitter.
//! - **One content per PID, as fw 1.13:** a data packet stays in flight, unchanged and under the same PID, until it is
//!   answered, at later events and between events too (`0x30009DB2`/`0x3000AF4E` resend the buffer as it was); only
//!   an accepted answer advances the PID and lets the next packet carry new content (`0x30009D6A`). The dongle drops
//!   a packet whose PID equals the last one it accepted but still answers it (dongle `0x3000A36A`), so new content
//!   under an old PID would be lost. A fresh event packet is the oldest queued report or the keep-alive `52`, both
//!   with header bit 6 (an event's packet).
//! - **Reports** (`Report`), as fw 1.13 sends them (`0x30007CB6`) and the dongle forwards them (dongle `0x1300BEDC`):
//!   `12 0B` + the 8-byte boot report (to its interface 0), `12 0E` + one consumer usage, little-endian (to its
//!   interface 2, report ID 4; 0 = released), `12 AA` + a vendor reply (from `AA` on, to its interface 1).
//! - **Vendor requests:** an answer `12 02 AA ...` carries the host's output report on the dongle's interface 1
//!   (`Device::take_vendor_request`); the application answers with `Report::Vendor`.
//! - **Closing** (`Device::close`, the keyboard leaving 2.4 GHz mode): the queued reports go out first, then the
//!   disconnect request `10 02 00 00 00` (fw 1.13 `0x13031532`), which the dongle answers with `10 03 00 00 00`
//!   (dongle `0x3000A402` → `0x13011962`); then `poll` reports `Event::Closed` and the device is off.
//! - **After each connect** the PID starts at 0, as in fw 1.13 (`0x3000A0A8`), and the first packet is a keep-alive:
//!   whatever PID the dongle kept from before, only a keep-alive can be dropped as a duplicate.
//! - **Between events** (`0x3000A4D6`): only after an answered event (`failed == 0`), a queued report (header `12`,
//!   without bit 6) goes at once on the last event's channel, where the dongle listens until its next event, retried
//!   until answered while the dongle's next hop (the next event less `event_delay`) is at least `BETWEEN_GUARD_US`
//!   away (the vendor's bound is 171 µs before its own event, `0x3000AE6E`). This is what makes typing fast. **Unlike
//!   fw 1.13**, nothing is sent between events after a failed event (`failed != 0`): retrying an unanswered event
//!   packet up to `BETWEEN_GUARD_US` before the next hop burns ~92 ms of active radio/CPU time on an interfered
//!   channel and risks a late-interval downlink loss pushing the dongle's hop ~98 ms late into a hop desync (2026-11-25).
//! - Events that passed while the polling loop was elsewhere are hopped over (and count as failed), so the device stays
//!   on the dongle's channel sequence.
//! - **Tuning ahead:** once the between-events window has closed (`BETWEEN_GUARD_US` before the dongle's hop), the
//!   synthesizer is set to the next event's channel, so it has settled when the event's first packet goes out. Set at
//!   the event itself (as up to `2d74ba4`), the first packet after a hop between RF channels 16 and 44 went unanswered
//!   in 80–100 % of events on the keyboard (2026-11-15; 68 → 44 0 %, 44 → 16 80 %, 16 → 44 100 %) at any event
//!   delay, and its retransmission 277 µs later was answered (hypothesis: our synthesizer settles slowly on those
//!   jumps). `Device::set_tune_ahead` turns it off for comparison.
//! - **The lead (0.40):** dongle 1.05 drops the first packet it hears after each of its events unanswered (its event
//!   stops the running reception and flags it as aborted, dongle `0x3000ACD4` sets `gp+0x18D`; the radio interrupt
//!   `0x3000ADB8` then zeroes the next reception's status; docs/hardware.md), so an event's first try was never
//!   answered and the retry (about 311 µs later, after the 200 µs receive window) carried every event. With a lead
//!   gap set (`Device::set_lead`, `LEAD_GAP_US` by default), an event's packet first goes out once with no receive
//!   window, and its first try follows the gap after that transmission's end. The lead is a copy of the packet in
//!   flight, same content and PID, so a dongle that does take it (`0x0102`, which has no such flag, or 1.05 when
//!   something else took the flag) has the packet: the try is then a duplicate, answered under its PID and not passed
//!   on, or lost under the dongle's own answer to the lead and retried. A header-only lead under the same PID would
//!   make a report at an event a duplicate and lose it; one under another PID could become 1.05's stored PID (nothing
//!   is stored after a connect) and leave the packet in flight unanswerable until the link is lost. The disconnect
//!   request gets no lead (a dongle that takes the lead ends the link before the try).
//!   A second lead (M3 0.41, removed again in 0.42) got the try answered in about 94 % of events instead of about
//!   57 %, but added about 100 µs to every event, so the time to the answered try did not improve
//!   (docs/analysis-log.md 2026-11-23 19:10–19:27).
//! - Diagnostics: an event log (`LogEntry`, the last `LOG_ENTRIES`, with the result of each event's first try), event
//!   counts per channel, and the result of every data packet's transmission (`TryStats`: answered, or why not).
//! - **Idle sleep:** `Device::next_deadline` tells the application how long the polling loop may sleep before `poll`
//!   has to run again (M3's `power`, firmware/README.md).
//!
//! Polled: `Device::poll` runs on every pass of the polling loop and does at most one exchange per call (a packet, then
//! at once the answer's window: about 0.3 ms of busy-waiting). All times are on the engine's µs timer
//! (`radio::timer`), which wraps after 71 minutes; comparisons are by signed distance.

#[cfg(not(test))]
use crate::flash;
#[cfg(not(test))]
use crate::radio::{self, Hop, Radio, RxBuf, RxInfo};
#[cfg(not(test))]
use crate::soc;

#[cfg(test)]
mod flash {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Error {
        OutOfBounds,
    }
    pub fn settings_sector() -> Option<u32> {
        None
    }
    pub fn read_raw(_offset: u32, _buf: &mut [u8]) -> Result<(), Error> {
        Err(Error::OutOfBounds)
    }
    pub fn program(_offset: u32, _data: &[u8]) -> Result<(), Error> {
        Err(Error::OutOfBounds)
    }
}

#[cfg(test)]
mod app {
    pub mod backlight {
        pub fn crc32(_data: &[u8]) -> u32 {
            0
        }
    }
}

#[cfg(test)]
mod soc {
    pub fn efuse_read(_word: u32, _out: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
}

#[cfg(test)]
#[allow(dead_code)]
mod radio {
    use core::cell::Cell;
    use core::ops::Deref;
    std::thread_local! {
        static NOW: Cell<u32> = const { Cell::new(0) };
    }
    pub fn set_timer(t: u32) {
        NOW.with(|now| now.set(t));
    }
    pub fn timer() -> u32 {
        NOW.with(|now| now.get())
    }
    pub fn timer_start() {}
    pub fn timer_latch() -> u32 {
        timer()
    }
    pub fn rf_channel(index: u8, _rate: u8) -> u8 {
        4 + index * 2
    }
    #[derive(Clone, Copy, Debug)]
    pub struct Hop {
        pub map: [u8; 5],
        pub increment: u8,
        pub index: u8,
    }
    impl Hop {
        pub const fn new(map: [u8; 5], increment: u8) -> Self {
            Self { map, increment, index: 0 }
        }
        pub fn advance(&mut self) -> u8 {
            self.index = (self.index + self.increment) % 37;
            self.mapped()
        }
        pub fn mapped(&self) -> u8 {
            self.index
        }
    }
    #[repr(C, align(4))]
    pub struct RxBuf {
        pub data: [u8; 64],
    }
    impl RxBuf {
        pub const fn new() -> Self {
            Self { data: [0; 64] }
        }
    }
    impl Deref for RxBuf {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.data
        }
    }
    #[derive(Clone, Copy, Debug)]
    pub struct RxInfo {
        pub status: u32,
        pub len: usize,
        pub time: u32,
    }
    impl RxInfo {
        pub fn valid(&self) -> bool {
            self.status & 0x54 == 0x54
        }
        pub fn pipe(&self) -> u32 {
            (self.status >> 8) & 7
        }
        pub fn pid(&self) -> u32 {
            (self.status >> 12) & 3
        }
        pub fn len(&self) -> usize {
            self.len
        }
    }
    pub struct Radio {
        pub rate: u8,
    }
    impl Radio {
        pub const fn new() -> Self {
            Self { rate: 1 }
        }
        pub fn set_address(&self, _base: u32, _pipes: &[(u8, u8)]) {}
        pub fn set_device_address(&self, _base: u32, _prefix: u8) {}
        pub fn set_channel(&self, _ch: u8) {}
        pub fn tx_start(&self, _data: &[u8], _pipe: u8, _pid: u8, _no_ack: bool) -> u32 {
            timer()
        }
        pub fn done_poll(&self) -> Option<()> {
            Some(())
        }
        pub fn done_poll_keep(&self) -> Option<()> {
            Some(())
        }
        pub fn rx_start(&self, _buf: &mut RxBuf) {}
        pub fn rx_poll(&self, _buf: &mut RxBuf) -> Option<RxInfo> {
            Some(RxInfo { status: 0x20, len: 0, time: timer() })
        }
        pub fn abort(&self) {}
    }
}
#[cfg(test)]
use radio::{Hop, Radio, RxBuf, RxInfo};

/// The pairing base address (connect and pair requests).
const PAIR_BASE: u32 = 0xF5D7_F4F2;
/// Pipe 6 and its prefix (the low byte of the vendor's LCG second output, `0x81D7D4F4`) for pairing.
const PAIR_PIPE: u8 = 6;
const PAIR_PREFIX: u8 = 0xF4;
/// Gap between unanswered pair requests (20 ms) and the pairing window (60 s, fw 1.13 `0x2000BEA4`).
const PAIR_GAP_US: u32 = 20_000;
const PAIR_WINDOW_US: u32 = 60_000_000;
/// RF channel of the connect and pair requests (`0xA0200134` = `0x9F04` in the vendor's trace).
const CONNECT_CHANNEL: u8 = 4;
/// The keyboard's SmartRF configuration (`0x2000BEA4`): the connection interval, the delay from the connect response
/// to the first event (both µs), the 4-bit field of request byte 11, and the failed events that lose the link.
/// Shorter intervals (25 ms, 50 ms) suffered repeated link losses on dongle silicon (2026-12-21), so keep 100 ms.
const INTERVAL_US: u32 = 100_000;
const FIRST_EVENT_US: u16 = 65_000;
const REQUEST_FIELD: u8 = 0x0F;
const LINK_LOST_EVENTS: u8 = 8;
/// The hop increment and default channel map of the request (fw 1.13: indices 6, 20 and 32 -> RF 16, 44, 68).
const HOP_INCREMENT: u8 = 5;
pub const CHANNEL_MAP_VENDOR: [u8; 5] = [0x40, 0x00, 0x10, 0x00, 0x01];
/// All 35 non-connect channel indices `2..=36` -> all 18 4 MHz channels `8..=76` (each pair `2k, 2k+1` maps to one RF
/// channel, giving uniform sampling in BLE CSA #1 across 17 of the 18 channels).
pub const CHANNEL_MAP_WIDE: [u8; 5] = [0xFC, 0xFF, 0xFF, 0xFF, 0x1F];
const CHANNEL_MAP: [u8; 5] = CHANNEL_MAP_VENDOR;
/// Gap after an unanswered connect request, and the connect window (20 000 OS ticks of 1 ms, hypothesis).
const REQUEST_GAP_US: u32 = 1_000;
const CONNECT_WINDOW_US: u32 = 20_000_000;
/// Transmissions of an event's packet before giving up: fw 1.13 uses 21 (~6.6 ms), which cuts through ~5–10 ms fades
/// at 2.5 m (2026-11-25) and forces a 100 ms wait because between-events sends pause after a failed event. 48 tries
/// (~15–29 ms) for keep-alives and 60 (~18.8–37 ms) when a report is queued or in flight bridge those fades while
/// `MAX_EVENT_SPAN_US` (50 ms) caps `fail_shift_us` so consecutive failures cannot ratchet into `BETWEEN_GUARD_US`.
const EVENT_TRIES: u8 = 48;
const EVENT_TRIES_REPORT: u8 = 60;
const MAX_EVENT_SPAN_US: i32 = (INTERVAL_US / 2) as i32;
/// Extra time (µs) the next event keeps trying past the previous failed event's span (`fail_shift_us`), so if the last
/// try of a failed event was heard by dongle 1.05 and its answer lost on the downlink (shifting the dongle's next hop
/// late by that event's duration), the next event still reaches past the dongle's hop and its aborted flag (~5 tries).
const SHIFT_MARGIN_US: u32 = 1_500;
/// The default event delay (`Device::event_delay`): the next event is due this long after its anchor plus the interval.
/// The dongle hops at its own event time, about 80 µs after our anchor plus the interval (it re-anchors on its answer
/// to our event packet; the answer's `0xA02000A4` comes 79–82 µs after our transmit start), and only then starts
/// receiving on the new channel; being later costs nothing, it listens there until its next event.
/// With 150 µs (M3 0.8) the first try was never answered (2026-11-15, `radio log`, 126 events on channels 16, 44 and
/// 68): first tries 96–435 µs after the dongle's event time all failed, second tries 227–556 µs after it failed in most
/// events on channels 44 and 68; every try later than that (51 third tries there, 591–835 µs) was answered.
/// 850 µs puts the first try (the polling loop adds 26–50 µs) 796–820 µs after the dongle's event, inside that range
/// and 240 µs after the last unanswered try seen.
pub const EVENT_DELAY_US: u32 = 850;
/// The largest event delay `Device::set_event_delay` accepts. The between-events window closes `BETWEEN_GUARD_US`
/// before the dongle's hop, so a larger delay only shortens the window.
pub const EVENT_DELAY_MAX_US: u32 = 20_000;
/// The default lead gap (`Device::set_lead`): µs from the end of the lead's transmission to the start of the event's
/// first try, so that dongle 1.05 is receiving again after dropping the lead. Its own path from that reception to the
/// next is short: its answers to our packets start about 10 µs after their end (the answer's sync word 79–82 µs after
/// our transmit start, a 1-byte transmission done after about 44 µs, its sync 26 µs after its transmit enable). 0 µs
/// (since 0.42) answered as many first tries as 30 µs on the keyboard (2026-11-23: 57.6 % against 63.3 %, within
/// the spread of the other gaps) and saves 27 µs per event.
pub const LEAD_GAP_US: u16 = 0;
/// The largest lead gap `Device::set_lead` accepts: beyond the receive window a plain retry costs no more.
pub const LEAD_GAP_MAX_US: u16 = 200;
/// A report goes between events only while the dongle's next hop (the next event less `event_delay`) is at least this
/// far away, and an event's retries stop this close to the next event. The vendor uses 171 µs; we keep room for one
/// whole exchange and the polling loop's jitter.
const BETWEEN_GUARD_US: u32 = 1_000;
/// How long before the time it has to act at (the between-events window closing, the next connect request) the device
/// asks to be polled again (`Device::next_deadline`): room for the wake-up from an idle sleep and a pass of the
/// polling loop (about 35 µs at 160 MHz), several times over.
const WAKE_EARLY_US: u32 = 300;
/// Entries of the event log (`Device::log`).
pub const LOG_ENTRIES: usize = 64;
/// Channel indices of the hop state (the 40-bit map), for the counts per channel.
pub const CHANNEL_INDICES: usize = 40;
/// Bounds of our busy-waits on the engine: it ends a reception by itself after the 200 µs receive window that
/// `Radio::start` sets for `Board::Keyboard` (status bit 18), and a transmission of at most 20 bytes takes well under
/// 100 µs at 4 Mbit/s.
const TX_LIMIT_US: u32 = 2_000;
const RX_LIMIT_US: u32 = 1_200;
/// Status bits of a finished reception (`0xA0200010`, docs/hardware.md): bit 1 CRC bad (bit 2 is CRC good), bit 18 the
/// receive window ended with nothing received.
const STATUS_CRC_BAD: u32 = 1 << 1;
const STATUS_RX_TIMEOUT: u32 = 1 << 18;
/// Reports waiting to go out. When full, the newest of the same kind is replaced, so the latest state still goes out;
/// the newest keyboard and the newest consumer report are never dropped for other traffic (`Device::queue`).
const QUEUE: usize = 8;
/// How long `Device::close` waits for the queued reports and the disconnect request to be answered.
const CLOSE_LIMIT_US: u32 = 300_000;

/// Link-layer header (payload byte 0): bits 4:0 the type, bit 6 an event's first packet.
const TYPE_MASK: u8 = 0x1F;
const TYPE_CONTROL: u8 = 0x10;
const TYPE_PAIR: u8 = 0x11;
const TYPE_DATA: u8 = 0x12;
const EVENT_START: u8 = 0x40;
/// Opcodes of pairing packets (bytes 1–4).
const OP_PAIR_REQUEST: u32 = 0;
const OP_PAIR_RESPONSE: u32 = 1;
/// Byte 1 of a data packet with a report (fw 1.13 `0x30007CB6`, dongle `0x1300BEDC`): the boot keyboard report (as on
/// air, 2026-11-14), one consumer usage, or a reply on the vendor channel (the dongle puts the packet from this byte on
/// its interface 1, `0x1300BDD8`).
const REPORT_KEYBOARD: u8 = 0x0B;
const REPORT_CONSUMER: u8 = 0x0E;
const REPORT_VENDOR: u8 = 0xAA;
/// Byte 1 of an answer that carries the host's output report on the dongle's interface 1 (byte 2 on); fw 1.13's
/// callback `0x30008E46` copies it to its vendor command buffer `0x2001B322` (docs/hardware.md, "Battery status to
/// the host").
const HOST_VENDOR: u8 = 2;
/// Byte 1 of an answer that carries the host's keyboard LED state in byte 2 (bit 0 Num Lock, bit 1 Caps Lock, as in a
/// HID LED report; fw 1.13's callback `0x30008E46` stores it at `0x2001AD02`; `00 01` seen with Num Lock on).
const HOST_LEDS: u8 = 0;
/// Full 32-byte vendor HID report on the dongle's interface 1 (`0xFF60`/`0x61`), starting with `0xAA`.
pub const VENDOR_LEN: usize = 32;
/// Opcodes of control packets (bytes 1–4).
const OP_CONNECT_REQUEST: u32 = 0;
const OP_CONNECT_RESPONSE: u32 = 1;
const OP_DISCONNECT_REQUEST: u32 = 2;
const OP_DISCONNECT_RESPONSE: u32 = 3;

/// A report for the dongle to forward to its host.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Report {
    /// The boot keyboard report: modifiers, reserved, six keys.
    Keyboard([u8; 8]),
    /// One consumer-control usage (page `0x0C`), 0 when none is held.
    Consumer(u16),
    /// A reply on the vendor channel (`AA`, the command, ...), which the dongle sends on its interface 1.
    Vendor([u8; VENDOR_LEN]),
}

impl Report {
    fn same_kind(&self, other: &Report) -> bool {
        core::mem::discriminant(self) == core::mem::discriminant(other)
    }
}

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
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

/// Our own pairing store in the unused tail of `flash::settings_sector()` (`0x6FF20..0x70000`, 7 slots of 32 bytes;
/// disjoint from backlight's 8 slots `0x6F000..0x6FF17`). Never touches the vendor's EasyFlash KV store (`0xEE000`).
const PAIR_STORE_OFFSET: u32 = 0xF20;
const PAIR_STORE_SLOT: u32 = 32;
const PAIR_STORE_SLOTS: u32 = 7;
const PAIR_STORE_MAGIC: [u8; 4] = *b"C87P";

impl PairInfo {
    pub const MAGIC: u32 = 0xF180_D485;

    /// This keyboard's SmartRF device address: FNV-1a (32-bit, sign-extended bytes) over eFuse bytes 5–12, after
    /// checking that byte 1 is `0x83` (fw 1.13 `0x130315C4` / dongle `0x13011DBC`).
    pub fn device_addr() -> Option<u32> {
        let mut ef = [0u8; 13];
        soc::efuse_read(0, &mut ef).ok()?;
        if ef[1] != 0x83 {
            return None;
        }
        let mut h: u32 = 0x811c_9dc5;
        for &b in &ef[5..13] {
            h = (h ^ (b as i8 as i32 as u32)).wrapping_mul(0x0100_0193);
        }
        Some(h)
    }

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

    /// Encode as a 32-byte `C87P` flash record (magic, 20-byte vendor `pair_info`, 4 zero bytes, CRC-32).
    fn encode_record(&self) -> [u8; PAIR_STORE_SLOT as usize] {
        let mut r = [0u8; PAIR_STORE_SLOT as usize];
        r[..4].copy_from_slice(&PAIR_STORE_MAGIC);
        r[4..8].copy_from_slice(&Self::MAGIC.to_le_bytes());
        r[8..12].copy_from_slice(&self.device.to_le_bytes());
        r[12..16].copy_from_slice(&self.host.to_le_bytes());
        r[16..20].copy_from_slice(&self.generator.to_le_bytes());
        r[20..24].copy_from_slice(&self.check.to_le_bytes());
        let crc = crate::app::backlight::crc32(&r[..28]);
        r[28..32].copy_from_slice(&crc.to_le_bytes());
        r
    }

    fn decode_record(r: &[u8; PAIR_STORE_SLOT as usize]) -> Option<Self> {
        if r[..4] != PAIR_STORE_MAGIC || crate::app::backlight::crc32(&r[..28]) != le32(&r[28..32]) {
            return None;
        }
        Self::parse(&r[4..24])
    }

    /// The last valid pairing record in our own settings-sector tail (`0x6FF20..0x70000`), if any.
    pub fn from_store() -> Option<Self> {
        let sector = flash::settings_sector()?;
        let mut buf = [0u8; PAIR_STORE_SLOT as usize];
        let mut found = None;
        for slot in 0..PAIR_STORE_SLOTS {
            let at = sector + PAIR_STORE_OFFSET + slot * PAIR_STORE_SLOT;
            if flash::read_raw(at, &mut buf).is_err() || buf[..4] == [0xFF; 4] {
                break;
            }
            found = Self::decode_record(&buf).or(found);
        }
        found
    }

    /// Load the pairing record: our own flash store first, falling back to the vendor's KV store (`0xEE000`).
    pub fn load() -> Result<Self, KvError> {
        if let Some(p) = Self::from_store() {
            return Ok(p);
        }
        Self::from_kv()
    }

    /// Program this record at slot 0 of a freshly erased `sector` (used by `backlight` when wrapping the sector).
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn write_at_slot0(&self, sector: u32) -> Result<(), flash::Error> {
        flash::program(sector + PAIR_STORE_OFFSET, &self.encode_record())
    }

    /// Append this record to the next erased slot in `settings_sector()`. Returns `Ok(true)` if already stored or
    /// written, `Ok(false)` if all 7 slots are full (caller should ask `backlight` to re-erase the sector).
    pub fn save_append(&self) -> Result<bool, flash::Error> {
        if Self::from_store() == Some(*self) {
            return Ok(true);
        }
        let Some(sector) = flash::settings_sector() else {
            return Err(flash::Error::OutOfBounds);
        };
        let mut buf = [0u8; PAIR_STORE_SLOT as usize];
        for slot in 0..PAIR_STORE_SLOTS {
            let at = sector + PAIR_STORE_OFFSET + slot * PAIR_STORE_SLOT;
            flash::read_raw(at, &mut buf)?;
            if buf.iter().all(|&b| b == 0xFF) {
                flash::program(at, &self.encode_record())?;
                return Ok(true);
            }
        }
        Ok(false)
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
    /// Sending pair requests on pipe 6 until the 60 s window ends or the dongle answers.
    Pairing,
    /// Sending connect requests until the window ends.
    Connecting,
    Connected,
    /// The connect or pair window ended without an answer; `wake` starts connecting again (if paired).
    Failed,
}

/// What `poll` reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// Pair response received and accepted; the device has already moved to `Connecting` with the new record.
    Paired(PairInfo),
    /// The 60 s pairing window ended without a response.
    PairFailed,
    Connected,
    /// 8 failed events in a row; connecting again.
    LinkLost,
    /// The connect window is over.
    ConnectFailed,
    /// `close` is done and the device is off: the disconnect request was answered, or not (the link was not up, or
    /// `CLOSE_LIMIT_US` passed).
    Closed { answered: bool },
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
    /// Reports replaced, removed or dropped in a full queue (`Device::queue`).
    pub reports_replaced: u32,
    /// Data packets without an accepted answer (at and between events).
    pub retries: u32,
    /// Leads sent (the event's packet without a receive window before its first try, `Device::set_lead`).
    pub leads: u32,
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
            leads: 0,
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

/// One entry of the event log: an event that ended, an event's packet answered between events (after a failed event),
/// or an event that passed while the polling loop was elsewhere. 16 bytes.
#[derive(Clone, Copy)]
pub struct LogEntry {
    /// `b'E'` event answered, `b'F'` event failed, `b'B'` an event's packet answered between events (re-anchored),
    /// `b'S'` event skipped.
    pub kind: u8,
    /// The RF channel.
    pub channel: u8,
    /// Bits 5:0 the transmissions of the packet (saturated), bits 7:6 the PID they carried.
    pub tries: u8,
    /// µs from `anchor` to the answer's `0xA02000A4` (1–255, saturated), 0 without an answer.
    pub answer: u8,
    /// When the event was due; for `B` the start of the answered transmission.
    pub due: u32,
    /// The transmit start the next event is anchored on (0 for `S`).
    pub anchor: u32,
    /// µs from `due` to the event's first transmit start (saturated).
    pub late: u16,
    /// `0xA0200094` after the exchange minus `anchor` (saturated to ±127): which moment the engine latched there.
    pub latch: i8,
    /// The event's first transmission (for `B` the failed event's): bits 3:0 its `Try`, bits 5:4 the PID received.
    pub first: u8,
}

impl LogEntry {
    const EMPTY: LogEntry =
        LogEntry { kind: 0, channel: 0, tries: 0, answer: 0, due: 0, anchor: 0, late: 0, latch: 0, first: 0 };

    pub fn transmissions(&self) -> u8 {
        self.tries & 0x3F
    }

    pub fn pid(&self) -> u8 {
        self.tries >> 6
    }

    /// The result of the event's first transmission (not for `S`).
    pub fn first_try(&self) -> Try {
        Try::ALL.get((self.first & 0xF) as usize).copied().unwrap_or(Try::Ok)
    }

    /// The PID the first transmission received (for `Try::Pid`).
    pub fn first_pid(&self) -> u8 {
        self.first >> 4 & 3
    }
}

/// What became of one transmission of a data packet: answered and accepted, or why not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Try {
    Ok,
    /// The engine did not finish the transmission within `TX_LIMIT_US`.
    TxTimeout,
    /// The receive window ended with nothing received (status bit 18).
    RxTimeout,
    /// The engine did not end the reception within `RX_LIMIT_US`.
    RxEngineTimeout,
    /// Received with a bad CRC (status bit 1).
    Crc,
    /// Received, not valid otherwise (status bits 2, 4 or 6 missing; `TryStats::invalid_status`).
    Invalid,
    /// Valid, on another pipe than 0.
    Pipe,
    /// Empty, or not of type `0x12`.
    Type,
    /// Of type `0x12` with another PID than the one sent or the one before it.
    Pid,
    /// Accepted: of type `0x12` with the PID before the one sent (the dongle's answer to a packet new to it).
    OkPrevious,
}

/// The results of `Try`, in its order.
pub const TRY_RESULTS: usize = 10;

impl Try {
    pub const ALL: [Try; TRY_RESULTS] = [
        Try::Ok,
        Try::TxTimeout,
        Try::RxTimeout,
        Try::RxEngineTimeout,
        Try::Crc,
        Try::Invalid,
        Try::Pipe,
        Try::Type,
        Try::Pid,
        Try::OkPrevious,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Try::Ok => "ok",
            Try::TxTimeout => "tx-timeout",
            Try::RxTimeout => "rx-timeout",
            Try::RxEngineTimeout => "rx-engine-timeout",
            Try::Crc => "crc",
            Try::Invalid => "invalid",
            Try::Pipe => "pipe",
            Try::Type => "type",
            Try::Pid => "pid",
            Try::OkPrevious => "ok-previous-pid",
        }
    }
}

/// Transmissions of data packets by result since `start` (index `Try as usize`). Kept apart from `Stats`, which the
/// polling loop copies on every pass.
#[derive(Clone, Copy)]
pub struct TryStats {
    /// All transmissions, at and between events.
    pub all: [u32; TRY_RESULTS],
    /// Only the first transmission of each event.
    pub first: [u32; TRY_RESULTS],
    /// `Try::Pid` by the received PID minus the one sent (index 1–3; 0 stays 0), all and first transmissions.
    pub pid_all: [u32; 4],
    pub pid_first: [u32; 4],
    /// The status (`0xA0200010`) of the last reception that was not valid for another reason than a CRC error or the
    /// end of the window (`Try::Invalid`; connect requests included).
    pub invalid_status: u32,
}

impl TryStats {
    const fn new() -> Self {
        TryStats {
            all: [0; TRY_RESULTS],
            first: [0; TRY_RESULTS],
            pid_all: [0; 4],
            pid_first: [0; 4],
            invalid_status: 0,
        }
    }
}

/// Events per channel index since `start`.
#[derive(Clone, Copy)]
pub struct ChannelCount {
    pub ok: u32,
    /// Failed and skipped events.
    pub failed: u32,
}

/// Outcome of the most recently finished connection event, for AFH.
#[derive(Clone, Copy, Debug)]
pub struct EventOutcome {
    pub channel: u8,
    pub ok: bool,
    pub tries: u8,
}

#[derive(Clone, Copy)]
struct Queued {
    report: Report,
    /// Engine time of `queue`, for the latency.
    at: u32,
}

/// What the data packet in flight carries (`None = 0` so `Device::zeroed` is all-zero for `.bss`).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Packet {
    None = 0,
    KeepAlive = 1,
    /// The queue's head, removed when answered.
    Report = 2,
    /// The disconnect request of `close`.
    Disconnect = 3,
}

/// The packet in `Device::tx` that waits for its answer (`kind == Packet::None` when idle).
#[derive(Clone, Copy)]
struct Inflight {
    len: u8,
    kind: Packet,
}

impl Inflight {
    const NONE: Self = Self { len: 0, kind: Packet::None };

    fn is_some(self) -> bool {
        self.kind != Packet::None
    }

    fn is_none(self) -> bool {
        self.kind == Packet::None
    }

    fn is(self, kind: Packet) -> bool {
        self.kind == kind
    }
}

/// The device's link layer. One instance, used by the polling loop only.
pub struct Device {
    state: State,
    pair: PairInfo,
    /// The unmapped channel index of the next event.
    hop: Hop,
    /// RF channel and mapped channel index of the current or last event.
    channel: u8,
    channel_index: u8,
    pid: u8,
    /// The PID of the last data packet sent.
    pid_sent: u8,
    /// Connecting: the end of the window and the time of the next request.
    deadline: u32,
    next_try: u32,
    /// Connected: the time of the connect response.
    connected_at: u32,
    /// When the next event is due: its anchor plus the interval and `event_delay`; after a failed event, the failed
    /// one's due time plus the interval. During an event, from the event's first transmit start, as fw 1.13 sets its
    /// compare after it (transport event 12, `0x3000AB62`).
    next_event: u32,
    /// µs added to each event's due time after its anchor plus the interval (`EVENT_DELAY_US` by default).
    event_delay: u32,
    /// The lead gap in µs, or `None` for no lead (see the module doc; `LEAD_GAP_US` by default).
    lead: Option<u16>,
    /// Tune to the next event's channel when the between-events window closes (see the module doc), and the channel
    /// so tuned (0: none since the last event).
    tune_ahead: bool,
    tuned: u8,
    in_event: bool,
    /// The current event's due time and first transmit start.
    event_due: u32,
    event_first: u32,
    /// Transmissions of the packet in flight since the current or last event began.
    tries: u8,
    /// Failed events in a row.
    failed: u8,
    /// Span (`last_tx - event_due`, µs) of the previous failed event when the next channel differed, else 0.
    fail_shift_us: u32,
    /// An event has ended since the connection: there is a last event's channel to send on.
    had_event: bool,
    /// No data packet has been answered since the connection: the next fresh packet is a keep-alive.
    fresh: bool,
    inflight: Inflight,
    /// `close` was called: its deadline. No more reports are queued; after the queue the disconnect request goes out.
    closing: Option<u32>,
    /// The disconnect request was answered.
    closed: bool,
    /// Engine times of the last data exchange: its transmit start (the anchor), `0xA0200094` after it, and the
    /// accepted answer's `0xA02000A4`.
    last_tx: u32,
    last_latch: u32,
    last_answer: u32,
    queue: [Queued; QUEUE],
    head: usize,
    len: usize,
    tx: [u8; 33],
    rx: RxBuf,
    pub stats: Stats,
    try_stats: TryStats,
    /// The current or last event's first transmission: bits 3:0 its `Try`, bits 5:4 the PID it received.
    first_try: u8,
    log: [LogEntry; LOG_ENTRIES],
    /// Log entries written since `start`; the next goes to `logged % LOG_ENTRIES`.
    logged: u32,
    channels: [ChannelCount; CHANNEL_INDICES],
    /// The last vendor request from the host (`AA` ...) not yet taken (`take_vendor_request`).
    vendor_request: Option<[u8; VENDOR_LEN]>,
    /// The host's keyboard LED state from the last answer that carried it (`HOST_LEDS`).
    host_leds: Option<u8>,
    /// Most recent finished connection event (consumed by `take_outcome`; flat bool avoids `Option<bool>` niche).
    last_outcome: EventOutcome,
    has_outcome: bool,
    /// Next channel map to apply via a polite disconnect and reconnect without stopping the PHY or clearing stats/queue.
    pending_map: Option<[u8; 5]>,
}

impl Device {
    pub const fn new() -> Self {
        Device {
            state: State::Off,
            pair: PairInfo { device: 0, host: 0, generator: 0, check: 0 },
            hop: Hop { index: 0, increment: HOP_INCREMENT, map: CHANNEL_MAP },
            channel: CONNECT_CHANNEL,
            channel_index: 0,
            pid: 0,
            pid_sent: 0,
            deadline: 0,
            next_try: 0,
            connected_at: 0,
            next_event: 0,
            event_delay: EVENT_DELAY_US,
            lead: Some(LEAD_GAP_US),
            tune_ahead: true,
            tuned: 0,
            in_event: false,
            event_due: 0,
            event_first: 0,
            tries: 0,
            failed: 0,
            fail_shift_us: 0,
            had_event: false,
            fresh: true,
            inflight: Inflight::NONE,
            closing: None,
            closed: false,
            last_tx: 0,
            last_latch: 0,
            last_answer: 0,
            queue: [Queued { report: Report::Consumer(0), at: 0 }; QUEUE],
            head: 0,
            len: 0,
            tx: [0; 33],
            rx: RxBuf::new(),
            stats: Stats::new(),
            try_stats: TryStats::new(),
            first_try: 0,
            log: [LogEntry::EMPTY; LOG_ENTRIES],
            logged: 0,
            channels: [ChannelCount { ok: 0, failed: 0 }; CHANNEL_INDICES],
            vendor_request: None,
            host_leds: None,
            last_outcome: EventOutcome { channel: 0, ok: false, tries: 0 },
            has_outcome: false,
            pending_map: None,
        }
    }

    /// All-zero state for `.bss` placement; call [`Self::init_defaults`] before use.
    pub const fn zeroed() -> Self {
        Device {
            state: State::Off,
            pair: PairInfo { device: 0, host: 0, generator: 0, check: 0 },
            hop: Hop { index: 0, increment: 0, map: [0; 5] },
            channel: 0,
            channel_index: 0,
            pid: 0,
            pid_sent: 0,
            deadline: 0,
            next_try: 0,
            connected_at: 0,
            next_event: 0,
            event_delay: 0,
            lead: None,
            tune_ahead: false,
            tuned: 0,
            in_event: false,
            event_due: 0,
            event_first: 0,
            tries: 0,
            failed: 0,
            fail_shift_us: 0,
            had_event: false,
            fresh: false,
            inflight: Inflight::NONE,
            closing: None,
            closed: false,
            last_tx: 0,
            last_latch: 0,
            last_answer: 0,
            queue: [Queued { report: Report::Keyboard([0; 8]), at: 0 }; QUEUE],
            head: 0,
            len: 0,
            tx: [0; 33],
            rx: RxBuf::new(),
            stats: Stats::new(),
            try_stats: TryStats::new(),
            first_try: 0,
            log: [LogEntry::EMPTY; LOG_ENTRIES],
            logged: 0,
            channels: [ChannelCount { ok: 0, failed: 0 }; CHANNEL_INDICES],
            vendor_request: None,
            host_leds: None,
            last_outcome: EventOutcome { channel: 0, ok: false, tries: 0 },
            has_outcome: false,
            pending_map: None,
        }
    }

    pub fn init_defaults(&mut self) {
        self.hop.increment = HOP_INCREMENT;
        self.hop.map = CHANNEL_MAP;
        self.channel = CONNECT_CHANNEL;
        self.event_delay = EVENT_DELAY_US;
        self.lead = Some(LEAD_GAP_US);
        self.tune_ahead = true;
        self.fresh = true;
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn reset_stats(&mut self) {
        self.stats = Stats::new();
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

    /// µs after its anchor plus the interval at which the next event is due.
    pub fn event_delay(&self) -> u32 {
        self.event_delay
    }

    /// Set the event delay (0 to `EVENT_DELAY_MAX_US`, else false and unchanged); it applies from the next anchor on.
    pub fn set_event_delay(&mut self, us: u32) -> bool {
        if us > EVENT_DELAY_MAX_US {
            return false;
        }
        self.event_delay = us;
        true
    }

    /// Whether the synthesizer is set to the next event's channel ahead of the event (see the module doc).
    pub fn tune_ahead(&self) -> bool {
        self.tune_ahead
    }

    pub fn set_tune_ahead(&mut self, on: bool) {
        self.tune_ahead = on;
    }

    /// The lead gap in µs, or `None` without a lead (see the module doc).
    pub fn lead(&self) -> Option<u16> {
        self.lead
    }

    /// Set the lead gap (0 to `LEAD_GAP_MAX_US`, else false and unchanged) or turn the lead off (`None`); it applies
    /// from the next event on.
    pub fn set_lead(&mut self, gap: Option<u16>) -> bool {
        if gap.is_some_and(|us| us > LEAD_GAP_MAX_US) {
            return false;
        }
        self.lead = gap;
        true
    }

    /// The 5-byte BLE channel map sent in `OP_CONNECT_REQUEST`.
    pub fn channel_map(&self) -> [u8; 5] {
        self.hop.map
    }

    /// Set the 5-byte channel map for the next connection (at least 2 bits in `0..37`, as dongle 1.05 requires at
    /// `0x30009F5C`; resets the unmapped hop index to 0).
    pub fn set_channel_map(&mut self, map: [u8; 5]) -> bool {
        let used = (0..37).filter(|&i| map[i / 8] >> (i % 8) & 1 != 0).count();
        if used < 2 {
            return false;
        }
        self.hop.map = map;
        self.hop.index = 0;
        true
    }

    /// Take the most recent finished connection event outcome, if any.
    pub fn take_outcome(&mut self) -> Option<EventOutcome> {
        if self.has_outcome {
            self.has_outcome = false;
            Some(self.last_outcome)
        } else {
            None
        }
    }

    /// Whether a soft channel-map switch (`switch_channel_map`) is in progress.
    pub fn switching(&self) -> bool {
        self.pending_map.is_some()
    }

    /// Switch to `map` (at least 2 bits in `0..37`). When connected, politely disconnects and reconnects without
    /// stopping the PHY or clearing stats or queued reports.
    pub fn switch_channel_map(&mut self, _r: &Radio, map: [u8; 5]) -> bool {
        let used = (0..37).filter(|&i| map[i / 8] >> (i % 8) & 1 != 0).count();
        if used < 2 {
            return false;
        }
        if self.state == State::Connected {
            self.pending_map = Some(map);
            if self.closing.is_none() {
                self.closing = Some(radio::timer().wrapping_add(CLOSE_LIMIT_US));
            }
            true
        } else {
            self.hop.map = map;
            self.hop.index = 0;
            self.pending_map = None;
            true
        }
    }

    /// The event log: the entries written since `start` and the ring (entry n at n % `LOG_ENTRIES`).
    pub fn log(&self) -> (u32, &[LogEntry; LOG_ENTRIES]) {
        (self.logged, &self.log)
    }

    /// Events per mapped channel index since `start` (`radio::rf_channel` gives the RF channel).
    pub fn channel_counts(&self) -> &[ChannelCount; CHANNEL_INDICES] {
        &self.channels
    }

    /// Data packet transmissions by result since `start`.
    pub fn try_stats(&self) -> &TryStats {
        &self.try_stats
    }

    /// The host's last vendor request on the dongle's interface 1 (`AA`, the command, ...), once.
    pub fn take_vendor_request(&mut self) -> Option<[u8; VENDOR_LEN]> {
        self.vendor_request.take()
    }

    /// The host's keyboard LED state (bit 1 = Caps Lock), once an answer has carried it.
    pub fn host_leds(&self) -> Option<u8> {
        self.host_leds
    }

    /// Start connecting with `pair`. The radio must have run the keyboard's start (`Radio::start` with
    /// `Board::Keyboard`, which sets the 200 µs receive window). Starts the engine's timer as the vendor's link-layer
    /// init does (`0x13032824`, `0x130319A2`) and clears the counters, the log and the queue.
    pub fn start(&mut self, r: &Radio, pair: PairInfo) {
        radio::timer_start();
        self.pair = pair;
        self.stats = Stats::new();
        self.try_stats = TryStats::new();
        self.logged = 0;
        self.channels = [ChannelCount { ok: 0, failed: 0 }; CHANNEL_INDICES];
        self.len = 0;
        self.has_outcome = false;
        self.pending_map = None;
        self.connect(r);
    }

    /// Start pairing on channel 4, pipe 6 (`PAIR_BASE` / `PAIR_PREFIX`) with this keyboard's eFuse address.
    /// The radio must have run the keyboard's start (`Radio::start` with `Board::Keyboard`).
    pub fn start_pairing(&mut self, r: &Radio, device_addr: u32) {
        radio::timer_start();
        self.pair = PairInfo { device: device_addr, host: 0, generator: 0, check: 0 };
        self.stats = Stats::new();
        self.try_stats = TryStats::new();
        self.logged = 0;
        self.channels = [ChannelCount { ok: 0, failed: 0 }; CHANNEL_INDICES];
        self.len = 0;
        self.inflight = Inflight::NONE;
        self.closing = None;
        self.closed = false;
        self.has_outcome = false;
        self.pending_map = None;
        r.set_address(PAIR_BASE, &[(PAIR_PIPE, PAIR_PREFIX)]);
        r.set_channel(CONNECT_CHANNEL);
        self.channel = CONNECT_CHANNEL;
        self.tuned = 0;
        let now = radio::timer();
        self.deadline = now.wrapping_add(PAIR_WINDOW_US);
        self.next_try = now;
        self.in_event = false;
        self.state = State::Pairing;
    }

    /// Stop at once; the caller stops the radio.
    pub fn stop(&mut self) {
        self.state = State::Off;
        self.len = 0;
        self.inflight = Inflight::NONE;
        self.fail_shift_us = 0;
        self.closing = None;
        self.closed = false;
        self.has_outcome = false;
        self.pending_map = None;
    }

    /// Leave the link politely (the keyboard switches to USB): no more reports are queued; the queued ones (the caller
    /// queues the releases first) and then the disconnect request go out, and `poll` reports `Event::Closed` when it is
    /// answered, at once if the link is not up, or after `CLOSE_LIMIT_US`. Then the device is off.
    pub fn close(&mut self) {
        self.pending_map = None;
        if self.state != State::Off && self.closing.is_none() {
            self.closing = Some(radio::timer().wrapping_add(CLOSE_LIMIT_US));
        }
    }

    /// `close` was called and `Event::Closed` is still to come.
    pub fn closing(&self) -> bool {
        self.closing.is_some()
    }

    /// The engine time by which `poll` has to run again, for an idle sleep of the polling loop: `None` while nothing
    /// is timed (off, or the connect window over: only `wake` or `close` start something); a time at or before now
    /// while the device is busy (an event in progress, a packet in flight, reports queued, closing), so the loop keeps
    /// polling. Otherwise `WAKE_EARLY_US` before the next connect request, before the between-events window closes
    /// (`window_closes`), when tuning ahead is still to do, or, once the window has closed
    /// (and tuning ahead is done), before the event itself, so tuning ahead and the event's first packet stay on time.
    pub fn next_deadline(&self) -> Option<u32> {
        let now = radio::timer();
        if self.closing.is_some() {
            return Some(now);
        }
        match self.state {
            State::Off | State::Failed => None,
            State::Pairing | State::Connecting => Some(self.next_try.wrapping_sub(WAKE_EARLY_US)),
            State::Connected if self.in_event => Some(now),
            State::Connected if self.failed == 0 && (self.inflight.is_some() || self.len > 0) => Some(now),
            State::Connected if until(self.window_closes()) >= 0 => {
                Some(self.window_closes().wrapping_sub(WAKE_EARLY_US))
            }
            State::Connected if self.tune_ahead && self.tuned == 0 => Some(now),
            State::Connected => Some(self.next_event.wrapping_sub(WAKE_EARLY_US)),
        }
    }

    /// When the between-events window closes: `BETWEEN_GUARD_US` before the dongle's next hop, which comes about
    /// `event_delay` before our next event (module doc).
    fn window_closes(&self) -> u32 {
        self.next_event.wrapping_sub(self.event_delay + BETWEEN_GUARD_US)
    }

    /// After `ConnectFailed`: connect again with a new window (the application's answer to a key press).
    pub fn wake(&mut self, r: &Radio) {
        if self.state == State::Failed && self.closing.is_none() && self.pair.host != 0 {
            self.connect(r);
        }
    }

    /// Queue a report. Dropped while off or closing (unless only softly switching channel maps). A report leaves the
    /// queue only when the dongle has answered it (`send`), so the newest keyboard and consumer reports, which are
    /// whole states, stay queued until delivered. When the queue is full, the entry behind the head (which may be in
    /// flight and is never touched) that is the newest of the same kind is replaced, which keeps each kind's newest
    /// state last. Without one: a vendor reply is dropped, and a keyboard or consumer report removes the oldest vendor
    /// reply behind the head, else the entry right behind the head, which then has the other state kind and a newer
    /// one of its kind behind it (the queue behind the head holds only that kind), so no kind's newest state is lost.
    pub fn queue(&mut self, report: Report) {
        if self.state == State::Off || (self.closing.is_some() && self.pending_map.is_none()) {
            return;
        }
        if self.closing.is_some()
            && self.pending_map.is_some()
            && matches!(report, Report::Keyboard(_) | Report::Consumer(_))
            && !self.inflight.is(Packet::Disconnect)
        {
            self.closing = None;
            self.pending_map = None;
        }
        let entry = Queued { report, at: radio::timer() };
        if self.len < QUEUE {
            self.queue[(self.head + self.len) % QUEUE] = entry;
            self.len += 1;
            return;
        }
        self.stats.reports_replaced += 1;
        let head = self.head;
        let slot = |k: usize| (head + k) % QUEUE;
        if let Some(i) = (1..QUEUE).rev().map(slot).find(|&i| self.queue[i].report.same_kind(&report)) {
            self.queue[i] = entry;
            return;
        }
        if matches!(report, Report::Vendor(_)) {
            return;
        }
        let victim = (1..QUEUE).find(|&k| matches!(self.queue[slot(k)].report, Report::Vendor(_))).unwrap_or(1);
        for k in victim..QUEUE - 1 {
            self.queue[slot(k)] = self.queue[slot(k + 1)];
        }
        self.queue[slot(QUEUE - 1)] = entry;
    }

    /// Run the link layer: at most one exchange (about 0.3 ms). Call on every pass of the polling loop.
    pub fn poll(&mut self, r: &Radio) -> Option<Event> {
        if let Some(deadline) = self.closing {
            if self.closed || self.state != State::Connected || until(deadline) <= 0 {
                if self.pending_map.is_some() {
                    if self.closed || self.state != State::Connected {
                        let map = self.pending_map.take().unwrap();
                        self.closing = None;
                        self.closed = false;
                        self.inflight = Inflight::NONE;
                        self.fail_shift_us = 0;
                        self.in_event = false;
                        self.hop.map = map;
                        self.hop.index = 0;
                        self.connect(r);
                        return None;
                    }
                    // `CLOSE_LIMIT_US` elapsed without `OP_DISCONNECT_RESPONSE`: wait for any active event exchange to
                    // finish, then cancel the map switch and stay connected instead of unilaterally jumping to ch 4
                    // while the dongle is still connected (`LINK_LOST_EVENTS` = 0.8 s blackout).
                    if !self.in_event {
                        self.pending_map = None;
                        self.closing = None;
                        if self.inflight.is(Packet::Disconnect) {
                            self.inflight = Inflight::NONE;
                        }
                    }
                } else {
                    let answered = self.closed;
                    self.stop();
                    return Some(Event::Closed { answered });
                }
            }
        }
        match self.state {
            State::Off | State::Failed => None,
            State::Pairing => self.poll_pairing(r),
            State::Connecting => self.poll_connecting(r),
            State::Connected => self.poll_connected(r),
        }
    }

    fn poll_pairing(&mut self, r: &Radio) -> Option<Event> {
        if until(self.deadline) <= 0 {
            self.state = State::Failed;
            self.stats.windows_over += 1;
            return Some(Event::PairFailed);
        }
        if until(self.next_try) > 0 {
            return None;
        }
        // 11 | opcode 0 (LE32) | device_addr (LE32) | 16 zero bytes (fw 1.13 `0x130316BC`).
        self.tx.fill(0);
        self.tx[0] = TYPE_PAIR;
        self.tx[1..5].copy_from_slice(&OP_PAIR_REQUEST.to_le_bytes());
        self.tx[5..9].copy_from_slice(&self.pair.device.to_le_bytes());
        self.stats.requests += 1;
        let answer = self.exchange_pipe(r, 25, PAIR_PIPE, 0).ok();
        let paired = answer.and_then(|i| {
            if i.len() < 25 || self.rx[0] & TYPE_MASK != TYPE_PAIR || le32(&self.rx[1..5]) != OP_PAIR_RESPONSE {
                return None;
            }
            PairInfo::parse(&self.rx[5..25]).filter(|p| p.device == self.pair.device)
        });
        let Some(p) = paired else {
            self.next_try = radio::timer().wrapping_add(PAIR_GAP_US);
            return None;
        };
        self.pair = p;
        self.connect(r);
        Some(Event::Paired(p))
    }

    /// Connect requests from now on: pairing address, channel 4, a new window.
    fn connect(&mut self, r: &Radio) {
        r.set_device_address(PAIR_BASE, self.pair.prefix());
        r.set_channel(CONNECT_CHANNEL);
        self.channel = CONNECT_CHANNEL;
        self.tuned = 0;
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
        let answer = self.exchange(r, 20, 0).ok();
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
        // The first event: the response's reception time plus 65 000 µs (transport event 7, `0x3000ABE8`).
        self.next_event = t.wrapping_add(FIRST_EVENT_US as u32 + self.event_delay);
        // fw 1.13 clears the PID and the packet in flight at a connect and keeps the queue (`0x3000A0A8`: flags &=
        // 0xFF1000FF). The dongle only stores the PID of each packet it accepts (dongle `0x3000A3B0`), so it may still
        // hold any PID: the first packet is a keep-alive, which is harmless if it is dropped as a duplicate.
        self.pid = 0;
        self.inflight = Inflight::NONE;
        self.fresh = true;
        self.in_event = false;
        self.failed = 0;
        self.fail_shift_us = 0;
        self.had_event = false;
        self.state = State::Connected;
        self.stats.connects += 1;
        Some(Event::Connected)
    }

    fn poll_connected(&mut self, r: &Radio) -> Option<Event> {
        if self.in_event {
            let base = if self.len > 0 || self.inflight.is(Packet::Report) {
                EVENT_TRIES_REPORT
            } else {
                EVENT_TRIES
            };
            let elapsed = self.last_tx.wrapping_sub(self.event_due) as i32;
            let past_shift = self.fail_shift_us == 0
                || elapsed >= self.fail_shift_us.saturating_add(SHIFT_MARGIN_US) as i32;
            let over_span = elapsed >= MAX_EVENT_SPAN_US;
            if ((self.tries >= base || over_span) && past_shift)
                || until(self.next_event) < BETWEEN_GUARD_US as i32
            {
                return self.end_event(r, false);
            }
            return self.event_try(r);
        }
        if until(self.next_event) <= 0 {
            // Hop over events that passed while we were elsewhere: the dongle has moved on to the next channel.
            while until(self.next_event.wrapping_add(INTERVAL_US - BETWEEN_GUARD_US)) <= 0 {
                let index = self.hop.mapped();
                self.hop.advance();
                self.stats.events_skipped += 1;
                self.count(index, false);
                self.push_log(LogEntry {
                    kind: b'S',
                    channel: radio::rf_channel(index, r.rate),
                    tries: self.pid << 6,
                    due: self.next_event,
                    ..LogEntry::EMPTY
                });
                self.next_event = self.next_event.wrapping_add(INTERVAL_US);
                if let Some(e) = self.event_failed(r) {
                    return Some(e);
                }
            }
            self.channel_index = self.hop.mapped();
            self.channel = radio::rf_channel(self.channel_index, r.rate);
            self.hop.advance();
            if self.tuned != self.channel {
                r.set_channel(self.channel);
            }
            self.tuned = 0;
            self.event_due = self.next_event;
            self.in_event = true;
            self.tries = 0;
            if self.inflight.is_none() {
                // `0x30009DB2(…, 2)` → `0x3000AF4E`: the queue's head, else the keep-alive, with header bit 6. Closing
                // with an empty queue: the disconnect request (fw 1.13 queues it like a report, `0x13031532`).
                if self.len == 0 && self.closing.is_some() {
                    self.load_disconnect(EVENT_START);
                } else if self.fresh || self.len == 0 {
                    self.tx[0] = TYPE_DATA | EVENT_START;
                    self.inflight = Inflight { len: 1, kind: Packet::KeepAlive };
                } else {
                    self.load_report(EVENT_START);
                }
            }
            return self.event_try(r);
        }
        if until(self.window_closes()) < 0 {
            // The between-events window has closed: tune to the next event's channel now (module doc).
            if self.tune_ahead && self.tuned == 0 {
                self.tuned = radio::rf_channel(self.hop.mapped(), r.rate);
                r.set_channel(self.tuned);
            }
            return None;
        }
        if !self.had_event || self.failed != 0 {
            return None;
        }
        // Between events (only after an answered event): an unanswered between-events packet, else the oldest report.
        if self.inflight.is_none() {
            if self.len == 0 && self.closing.is_some() {
                self.load_disconnect(0);
            } else if self.len == 0 || self.fresh {
                return None;
            } else {
                self.load_report(0);
            }
        }
        let report = self.inflight.is(Packet::Report);
        self.tries = self.tries.saturating_add(1);
        if !self.send(r) {
            self.stats.retries += 1;
            return None;
        }
        if report {
            self.stats.reports_between += 1;
        }
        None
    }

    /// One transmission of the event's packet; before the first, the lead.
    fn event_try(&mut self, r: &Radio) -> Option<Event> {
        if self.tries == 0 {
            self.send_lead(r);
        }
        self.tries = self.tries.saturating_add(1);
        let report = self.inflight.is(Packet::Report);
        let answered = self.send(r);
        if self.tries == 1 {
            self.event_first = self.last_tx;
            self.next_event = self.last_tx.wrapping_add(INTERVAL_US + self.event_delay);
        }
        if !answered {
            self.stats.retries += 1;
            return None;
        }
        if report {
            self.stats.reports_at_events += 1;
        }
        self.end_event(r, true)
    }

    /// The lead (module doc): the packet in flight once, unchanged and under its PID, with no receive window, then the
    /// gap. Not for the disconnect request, and not when the lead is off.
    fn send_lead(&mut self, r: &Radio) {
        let Some(gap) = self.lead else { return };
        if self.inflight.is_none() {
            return;
        }
        let p = self.inflight;
        if p.kind == Packet::Disconnect || self.transmit(r, p.len as usize, self.pid).is_err() {
            return;
        }
        self.stats.leads += 1;
        let done = radio::timer();
        while radio::timer().wrapping_sub(done) < gap as u32 {}
    }

    /// The event is over: the next one is due at the start of the answered transmission plus the interval, as fw 1.13
    /// sets it (transport events 13 and 14, `0x3000AD0C`), or, when none was answered, at the failed event's due time
    /// plus the interval when the next event is on another channel, and at the last try plus the interval and
    /// `event_delay` when the next event uses the same RF channel (so the dongle has hopped even if it heard the last
    /// try and its answer was lost; see the module doc). An unanswered packet stays in flight.
    fn end_event(&mut self, r: &Radio, ok: bool) -> Option<Event> {
        self.in_event = false;
        self.had_event = true;
        let same_next = radio::rf_channel(self.hop.mapped(), r.rate) == self.channel;
        self.next_event = if ok || same_next {
            self.fail_shift_us = 0;
            self.last_tx.wrapping_add(INTERVAL_US + self.event_delay)
        } else {
            self.fail_shift_us =
                (self.last_tx.wrapping_sub(self.event_due) as i32).clamp(0, MAX_EVENT_SPAN_US) as u32;
            self.event_due.wrapping_add(INTERVAL_US)
        };
        self.log_exchange(if ok { b'E' } else { b'F' }, self.event_due, self.event_first);
        self.count(self.channel_index, ok);
        if !self.closed {
            self.last_outcome = EventOutcome { channel: self.channel, ok, tries: self.tries };
            self.has_outcome = true;
        }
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

    fn count(&mut self, index: u8, ok: bool) {
        if let Some(c) = self.channels.get_mut(index as usize) {
            if ok {
                c.ok += 1;
            } else {
                c.failed += 1;
            }
        }
    }

    fn push_log(&mut self, e: LogEntry) {
        self.log[self.logged as usize % LOG_ENTRIES] = e;
        self.logged = self.logged.wrapping_add(1);
    }

    /// Log the last exchange (`E`, `F`, `B`), anchored on its transmit start.
    fn log_exchange(&mut self, kind: u8, due: u32, first: u32) {
        let anchor = self.last_tx;
        let answer = if kind == b'F' { 0 } else { self.last_answer.wrapping_sub(anchor).clamp(1, 255) as u8 };
        let latch = (self.last_latch.wrapping_sub(anchor) as i32).clamp(i8::MIN as i32, i8::MAX as i32) as i8;
        self.push_log(LogEntry {
            kind,
            channel: self.channel,
            tries: self.tries.min(0x3F) | self.pid_sent << 6,
            answer,
            due,
            anchor,
            late: (first.wrapping_sub(due) as i32).clamp(0, u16::MAX as i32) as u16,
            latch,
            first: self.first_try,
        });
    }

    /// Make the queue's head the packet in flight: `12 0B` + the boot report, `12 0E` + the consumer usage, or `12 AA`
    /// + the rest of a vendor reply, with header `flags`.
    fn load_report(&mut self, flags: u8) {
        self.tx[0] = TYPE_DATA | flags;
        let len = match self.queue[self.head].report {
            Report::Keyboard(r) => {
                self.tx[1] = REPORT_KEYBOARD;
                self.tx[2..10].copy_from_slice(&r);
                10
            }
            Report::Consumer(u) => {
                self.tx[1] = REPORT_CONSUMER;
                self.tx[2..4].copy_from_slice(&u.to_le_bytes());
                4
            }
            Report::Vendor(r) => {
                self.tx[1..1 + VENDOR_LEN].copy_from_slice(&r);
                self.tx[1] = REPORT_VENDOR;
                1 + VENDOR_LEN as u8
            }
        };
        self.inflight = Inflight { len, kind: Packet::Report };
    }

    /// Make the disconnect request the packet in flight: `10 02 00 00 00`, with header `flags` (fw 1.13 `0x13031532`
    /// queues the opcode word with type `0x10`; `0x3000AF4E` adds bit 6 at an event).
    fn load_disconnect(&mut self, flags: u8) {
        self.tx[0] = TYPE_CONTROL | flags;
        self.tx[1..5].copy_from_slice(&OP_DISCONNECT_REQUEST.to_le_bytes());
        self.inflight = Inflight { len: 5, kind: Packet::Disconnect };
    }

    fn pop_report(&mut self) {
        let latency = radio::timer().wrapping_sub(self.queue[self.head].at);
        self.stats.latency_sum_us += latency as u64;
        self.stats.latency_max_us = self.stats.latency_max_us.max(latency);
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
    }

    /// Send the packet in flight, unchanged, with the current PID; true if the answer is accepted (type `0x12` with
    /// our PID or the one before it, see the module doc). Then the PID moves on, a report leaves the queue, and the
    /// next packet may carry new content. Host data in the answer is recorded. The disconnect request is accepted with
    /// the disconnect response (`10 03 00 00 00`, dongle `0x13011962`; its PID is not checked), which ends `close`. The
    /// result is counted in `try_stats`.
    fn send(&mut self, r: &Radio) -> bool {
        if self.inflight.is_none() {
            return false;
        }
        let p = self.inflight;
        self.pid_sent = self.pid;
        let answer = self.exchange(r, p.len as usize, self.pid);
        self.last_latch = radio::timer_latch();
        let disconnect = p.kind == Packet::Disconnect;
        let previous = (self.pid + 3) & 3;
        let (result, got) = match answer {
            Err(miss) => (Err(miss), 0),
            Ok(info) if disconnect => {
                let response = info.len() >= 5
                    && self.rx[0] & TYPE_MASK == TYPE_CONTROL
                    && le32(&self.rx[1..5]) == OP_DISCONNECT_RESPONSE;
                if response { (Ok((info, Try::Ok)), self.pid) } else { (Err(Try::Type), 0) }
            }
            Ok(info) if info.len() < 1 || self.rx[0] & TYPE_MASK != TYPE_DATA => (Err(Try::Type), 0),
            Ok(info) if info.pid() == self.pid as u32 => (Ok((info, Try::Ok)), self.pid),
            Ok(info) if info.pid() == previous as u32 => (Ok((info, Try::OkPrevious)), previous),
            Ok(info) => (Err(Try::Pid), info.pid() as u8),
        };
        let t = match result {
            Ok((_, t)) | Err(t) => t,
        };
        self.count_try(t, got);
        let Ok((info, _)) = result else { return false };
        self.last_answer = if info.time != 0 { info.time } else { radio::timer() };
        self.inflight = Inflight::NONE;
        if disconnect {
            self.closed = true;
            return true;
        }
        self.pid = (self.pid + 1) & 3;
        self.fresh = false;
        if p.kind == Packet::Report {
            self.pop_report();
        }
        if info.len() > 1 {
            let n = (info.len() - 1).min(self.stats.host_last.len());
            self.stats.host_last[..n].copy_from_slice(&self.rx[1..1 + n]);
            self.stats.host_last_len = n as u8;
            self.stats.host_data += 1;
            if info.len() > 2 && self.rx[1] == HOST_VENDOR && self.rx[2] == REPORT_VENDOR {
                let mut request = [0; VENDOR_LEN];
                let n = (info.len() - 2).min(VENDOR_LEN);
                request[..n].copy_from_slice(&self.rx[2..2 + n]);
                self.vendor_request = Some(request);
            }
            if info.len() > 2 && self.rx[1] == HOST_LEDS {
                self.host_leds = Some(self.rx[2]);
            }
        }
        true
    }

    /// Count one transmission's result; `got` is the PID received. An event's first transmission (`tries` is 1 during
    /// an event) is also counted apart and kept for the event's log entry.
    fn count_try(&mut self, t: Try, got: u8) {
        let first = self.in_event && self.tries == 1;
        let s = &mut self.try_stats;
        s.all[t as usize] += 1;
        if first {
            s.first[t as usize] += 1;
            self.first_try = t as u8 | (got & 3) << 4;
        }
        if t == Try::Pid {
            let d = (got.wrapping_sub(self.pid_sent) & 3) as usize;
            s.pid_all[d] += 1;
            if first {
                s.pid_first[d] += 1;
            }
        }
    }

    /// Transmit the first `len` bytes of `tx` on `pipe` with `pid` and the flag set, and wait until the engine is done.
    /// Returns the engine timer captured right before TX start (after any `synth_settle_us` wait).
    fn transmit_pipe(&mut self, r: &Radio, len: usize, pipe: u8, pid: u8, keep_on: bool) -> Result<u32, Try> {
        let tx_at = r.tx_start(&self.tx[..len], pipe, pid, true);
        while (if keep_on { r.done_poll_keep() } else { r.done_poll() }).is_none() {
            if radio::timer().wrapping_sub(tx_at) > TX_LIMIT_US {
                r.abort();
                self.stats.engine_timeouts += 1;
                return Err(Try::TxTimeout);
            }
        }
        Ok(tx_at)
    }

    fn transmit(&mut self, r: &Radio, len: usize, pid: u8) -> Result<(), Try> {
        self.transmit_pipe(r, len, 0, pid, true).map(|_| ())
    }

    /// One exchange on `pipe` as the keyboard does it: transmit, then receive at once (the 200 µs window).
    fn exchange_pipe(&mut self, r: &Radio, len: usize, pipe: u8, pid: u8) -> Result<RxInfo, Try> {
        self.last_tx = self.transmit_pipe(r, len, pipe, pid, true)?;
        r.rx_start(&mut self.rx);
        let start = radio::timer();
        loop {
            if let Some(info) = r.rx_poll(&mut self.rx) {
                return match info.status {
                    _ if info.valid() && info.pipe() == pipe as u32 => Ok(info),
                    _ if info.valid() => Err(Try::Pipe),
                    s if s & STATUS_RX_TIMEOUT != 0 => Err(Try::RxTimeout),
                    s if s & STATUS_CRC_BAD != 0 => Err(Try::Crc),
                    s => {
                        self.try_stats.invalid_status = s;
                        Err(Try::Invalid)
                    }
                };
            }
            if radio::timer().wrapping_sub(start) > RX_LIMIT_US {
                r.abort();
                self.stats.engine_timeouts += 1;
                return Err(Try::RxEngineTimeout);
            }
        }
    }

    /// One exchange on pipe 0 (connect/data).
    fn exchange(&mut self, r: &Radio, len: usize, pid: u8) -> Result<RxInfo, Try> {
        self.exchange_pipe(r, len, 0, pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected_device() -> (Device, Radio) {
        radio::set_timer(1_000_000);
        let mut dev = Device::new();
        dev.state = State::Connected;
        dev.next_event = 2_000_000; // far in the future so poll_connected is idle
        (dev, Radio::new())
    }

    #[test]
    fn switch_map_aborts_on_timeout_without_disconnecting() {
        let (mut dev, r) = connected_device();
        let orig_map = dev.hop.map;
        assert!(dev.switch_channel_map(&r, CHANNEL_MAP_WIDE));
        assert!(dev.switching());
        dev.inflight = Inflight { kind: Packet::Disconnect, len: 5 };
        radio::set_timer(1_000_000 + CLOSE_LIMIT_US + 1);
        assert!(dev.poll(&r).is_none());
        assert_eq!(dev.state, State::Connected, "must stay connected on switch timeout");
        assert!(!dev.switching());
        assert!(dev.closing.is_none());
        assert!(dev.inflight.is_none(), "in-flight Disconnect must be cleared on abort");
        assert_eq!(dev.hop.map, orig_map);
    }

    #[test]
    fn switch_map_waits_for_active_event_before_aborting() {
        let (mut dev, r) = connected_device();
        assert!(dev.switch_channel_map(&r, CHANNEL_MAP_WIDE));
        dev.in_event = true;
        dev.tries = 1;
        radio::set_timer(1_000_000 + CLOSE_LIMIT_US + 1);
        // While in_event is true, abort waits instead of tearing down mid-event.
        assert!(dev.poll(&r).is_none());
        assert_eq!(dev.state, State::Connected);
        assert!(dev.switching());
        dev.in_event = false;
        assert!(dev.poll(&r).is_none());
        assert_eq!(dev.state, State::Connected);
        assert!(!dev.switching());
    }

    #[test]
    fn switch_map_aborts_when_key_queued_before_disconnect_inflight() {
        let (mut dev, r) = connected_device();
        assert!(dev.switch_channel_map(&r, CHANNEL_MAP_WIDE));
        assert!(dev.switching());
        dev.queue(Report::Keyboard([0, 0, 0x04, 0, 0, 0, 0, 0]));
        assert!(!dev.switching(), "typing must cancel pending map switch before disconnect is in flight");
        assert!(dev.closing.is_none());
        assert_eq!(dev.queued(), 1);
    }

    #[test]
    fn switch_map_completes_when_disconnect_answered() {
        let (mut dev, r) = connected_device();
        assert!(dev.switch_channel_map(&r, CHANNEL_MAP_WIDE));
        dev.closed = true;
        assert!(dev.poll(&r).is_none());
        assert_eq!(dev.state, State::Connecting);
        assert!(!dev.switching());
        assert_eq!(dev.hop.map, CHANNEL_MAP_WIDE);
        assert_eq!(dev.hop.index, 0);
    }

    #[test]
    fn close_for_usb_still_stops_on_timeout() {
        let (mut dev, r) = connected_device();
        dev.close();
        radio::set_timer(1_000_000 + CLOSE_LIMIT_US + 1);
        assert_eq!(dev.poll(&r), Some(Event::Closed { answered: false }));
        assert_eq!(dev.state, State::Off);
    }

    #[test]
    fn consecutive_failed_events_cap_fail_shift_without_ratcheting() {
        let (mut dev, r) = connected_device();
        dev.next_event = 1_000_000;
        for ev in 0..6u32 {
            let due = dev.next_event;
            let mut t = due;
            radio::set_timer(t);
            assert!(dev.poll(&r).is_none());
            assert!(dev.in_event, "event {ev} must start at due time");
            while dev.in_event {
                t = t.wrapping_add(1_000); // ~1 ms/try silicon cadence
                radio::set_timer(t);
                assert!(dev.poll(&r).is_none());
            }
            let span = t.wrapping_sub(due);
            assert!(
                dev.fail_shift_us <= MAX_EVENT_SPAN_US as u32,
                "event {ev}: fail_shift_us={} exceeded MAX_EVENT_SPAN_US={}",
                dev.fail_shift_us,
                MAX_EVENT_SPAN_US
            );
            assert!(
                span < INTERVAL_US - BETWEEN_GUARD_US,
                "event {ev}: span={span} us ratcheted into BETWEEN_GUARD_US"
            );
        }
        assert_eq!(dev.stats.events_failed, 6);
        assert_eq!(dev.stats.events_skipped, 0);
    }

    #[test]
    fn link_lost_fires_at_configured_event_limit() {
        let (mut dev, r) = connected_device();
        dev.next_event = 1_000_000;
        for ev in 0..LINK_LOST_EVENTS {
            let mut t = dev.next_event;
            radio::set_timer(t);
            let mut got = dev.poll(&r);
            while dev.in_event && got.is_none() {
                t = t.wrapping_add(1_000);
                radio::set_timer(t);
                got = dev.poll(&r);
            }
            if ev + 1 < LINK_LOST_EVENTS {
                assert!(got.is_none(), "unexpected event on failed event {}", ev + 1);
                assert_eq!(dev.state, State::Connected);
            } else {
                assert_eq!(got, Some(Event::LinkLost));
                assert_eq!(dev.state, State::Connecting);
                assert_eq!(dev.stats.link_losses, 1);
            }
        }
        assert_eq!(dev.stats.events_failed, LINK_LOST_EVENTS as u32);
    }
}
