//! RAM probe: a USB console that the mask ROM's loader runs from SRAM (`tools/xloader.py run`), for Sagitta boards
//! without a verified way back, such as the 2.4 GHz dongle. Nothing here touches the SPI flash, the PMU or any pin
//! other than the USB pads, and the console leaves out the commands that would (`App::KEYBOARD_IMAGE`). The eFuse is
//! only read. `radio` (0.2, 0.3) starts the radio in the vendor's SmartRF mode and receives (src/radio.rs).
//! A power loss (unplugging the bus-powered dongle) ends it and the firmware in flash boots again.
//!
//! Start-up: record the USB-related registers as the ROM left them (`info` shows them), soft-disconnect from the
//! host, then one full-speed USB session with the CDC console only. The clocks stay as the ROM set them.
//! `reboot` and `loader` reset the chip; the boot mode that brought the ROM into the loader (3) is still set, so both
//! lead back into the loader.

#![no_std]
#![no_main]

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::{USB_ENDPOINTS, outln, radio, rt, soc, usb};
use embassy_futures::block_on;
use embassy_futures::join::join4;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::{Builder, Config as UsbConfig};
use embassy_usb_synopsys_otg::StateStorage;

const VERSION: &str = "RAM probe 0.7";

static OTG_STATE: StateStorage<USB_ENDPOINTS> = StateStorage::new();

/// Registers read before the probe changes anything, with the values the ROM left.
const BEFORE: [(&str, usize); 12] = [
    ("boot mode b0700008", soc::BOOT_MODE),
    ("sys pad b0700010", soc::SYS_BASE + 0x10),
    ("clk usb b06000c4", soc::CLOCK_BASE + 0xC4),
    ("pinmux 22 b0910058", 0xB091_0058),
    ("pinmux 23 b091005c", 0xB091_005C),
    ("usb phy b220000c", 0xB220_000C),
    ("usb wrapper b2100004", 0xB210_0004),
    ("gahbcfg b2000008", soc::USB_OTG + 0x08),
    ("gusbcfg b200000c", soc::USB_OTG + 0x0C),
    ("gccfg b2000038", soc::USB_OTG + 0x38),
    ("dcfg b2000800", soc::USB_OTG + 0x800),
    ("dctl b2000804", soc::USB_OTG + 0x804),
];
static BEFORE_VALUES: [AtomicU32; BEFORE.len()] = [const { AtomicU32::new(0) }; BEFORE.len()];

struct Probe;

/// For the emulator (`tools/emu-firmware.py --poke`): writing 2 or 4 here runs the radio start (set-up, both
/// calibrations, the SmartRF engine) on channel 24 from the polling loop, without a host, as the vendor's dongle does:
/// 2 = its first start (2 Mbit/s, transmit direction), 4 = its start once paired (4 Mbit/s, receive direction);
/// `0x48` runs the start at 4 Mbit/s and then a one-second host session (`radio host`). The probe answers with 0x80.
#[unsafe(no_mangle)]
static RADIO_SELFTEST: AtomicU8 = AtomicU8::new(0);

static mut RADIO: radio::Radio = radio::Radio::new();
static mut RX_BUF: radio::RxBuf = radio::RxBuf::new();
static RADIO_EARLY_DONE: AtomicU8 = AtomicU8::new(0);

/// The radio state. Single-threaded: only the polling loop's tasks use it, never at the same time (no interrupts).
fn radio_state() -> &'static mut radio::Radio {
    // SAFETY: see above; callers do not keep the reference across an await of another radio user.
    unsafe { &mut *&raw mut RADIO }
}

fn radio_start(rate: u32, channel: u8, rx: bool) {
    // The vendor runs this step once at start-up, before its first PHY start.
    if RADIO_EARLY_DONE.swap(1, Ordering::Relaxed) == 0 {
        radio::early_setup(radio::Board::Dongle);
    }
    radio_state().start(rate, channel, rx, radio::Board::Dongle);
}

fn parse_hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()
}

/// Measure `mtime` against the USB (micro)frame counter (DWC2 `DSTS.SOFFN`, bits 21:8; 1 ms frames at full speed,
/// 125 µs microframes at high speed) over 100 frames, and use the result. The ROM loader leaves the dongle's clock
/// faster than the 24 MHz the probe assumes (2026-11-14). Returns the rate, or `None` without SOFs (suspended, emulator).
fn calibrate_mtime_sof() -> Option<u32> {
    const DSTS: usize = 0xB200_0808;
    const FRAMES: u32 = 100;
    let frame = || soc::read(DSTS) >> 8 & 0x3FFF;
    let frame_ns: u64 = if soc::read(DSTS) >> 1 & 3 == 0 { 125_000 } else { 1_000_000 };
    // Each wait is bounded by about 50 ms at the assumed rate, so it also ends if the clock is several times faster.
    let next_edge = |from: u32| {
        let limit = rt::mtime() + rt::mtime_hz() as u64 / 20;
        loop {
            let f = frame();
            if f != from {
                return Some((f, rt::mtime()));
            }
            if rt::mtime() > limit {
                return None;
            }
        }
    };
    let (f0, t0) = next_edge(frame())?;
    let mut f = f0;
    let mut t = t0;
    for _ in 0..FRAMES {
        (f, t) = next_edge(f)?;
    }
    let frames = f.wrapping_sub(f0) & 0x3FFF;
    let hz = ((t - t0) * 1_000_000_000 / (frames as u64 * frame_ns)) as u32;
    rt::set_mtime_hz(hz);
    Some(hz)
}

async fn radio_command(args: &str) {
    let mut words = args.split_ascii_whitespace();
    match words.next() {
        Some("cal") => {
            let rate = match words.next() {
                None | Some("4") => 4,
                Some("2") => 2,
                _ => return outln!("usage: radio cal [4|2] [rx|tx]"),
            };
            let rx = words.next() != Some("tx");
            match calibrate_mtime_sof() {
                Some(hz) => outln!("mtime {hz} Hz (measured against USB frames)"),
                None => outln!("mtime {} Hz (assumed; no USB frames to measure against)", rt::mtime_hz()),
            }
            let t0 = rt::mtime();
            radio_start(rate, 24, rx);
            let us = (rt::mtime() - t0) / (rt::mtime_hz() as u64 / 1_000_000).max(1);
            let r = radio_state();
            outln!(
                "radio: started at {rate} Mbit/s, {} direction, on channel 24 in {us} us; synthesizer: {} timeouts, {} repeats, {} given up; I/Q: {} timeouts",
                if rx { "receive" } else { "transmit" },
                r.synth.timeouts,
                r.synth.repeats,
                r.synth.given_up,
                r.iq_timeouts
            );
            for (i, row) in r.synth.table.chunks(16).enumerate() {
                let mut l = Line::new();
                let _ = write!(l, "  synth ch {:2}:", i * 16);
                for v in row {
                    let _ = write!(l, " {v:3}");
                }
                console::out_line(&l).await;
            }
            for (i, row) in r.iq.chunks(16).enumerate() {
                let mut l = Line::new();
                let _ = write!(l, "  iq {i}:");
                for v in row {
                    let _ = write!(l, " {v:04x}");
                }
                console::out_line(&l).await;
            }
        }
        Some("rx") => {
            // radio rx CHANNEL BASE PIPE:PREFIX... [SECONDS]
            let Some(ch) = words.next().and_then(|w| w.parse::<u8>().ok()) else {
                return outln!("usage: radio rx CHANNEL BASE PIPE:PREFIX... [SECONDS] (after radio cal; hex BASE, PREFIX)");
            };
            let Some(base) = words.next().and_then(parse_hex) else { return outln!("radio rx: BASE missing") };
            let mut pipes = [(0u8, 0u8); 8];
            let mut n = 0;
            let mut seconds = 10u64;
            for w in words {
                if let Some((p, x)) = w.split_once(':') {
                    if let (Ok(p), Some(x)) = (p.parse::<u8>(), parse_hex(x)) {
                        if n < 8 {
                            pipes[n] = (p, x as u8);
                            n += 1;
                        }
                    }
                } else if let Ok(s) = w.parse::<u64>() {
                    seconds = s.min(600);
                }
            }
            if radio_state().rate == 0 {
                return outln!("radio rx: run radio cal first");
            }
            radio_rx(ch, base, &pipes[..n], seconds).await;
        }
        Some("host") => {
            // radio host [SECONDS] [DELAY_US] [prev]
            let mut cfg = HostConfig { seconds: 20, delay_us: 20, prefix: 0x5D, pid_prev: false };
            let mut numbers = 0;
            for w in words {
                if w == "prev" {
                    cfg.pid_prev = true;
                } else if let Ok(v) = w.parse::<u32>() {
                    match numbers {
                        0 => cfg.seconds = v.clamp(1, 120),
                        _ => cfg.delay_us = v.min(1000),
                    }
                    numbers += 1;
                }
            }
            if radio_state().rate != 4 {
                return outln!("radio host: run radio cal (4 Mbit/s) first");
            }
            outln!(
                "radio host: {} s, answer delay {} us, PID {}; USB is not served until the end",
                cfg.seconds,
                cfg.delay_us,
                if cfg.pid_prev { "of the previous packet" } else { "as received" }
            );
            // Let the line go out before the session blocks the polling loop.
            let t = rt::mtime() + rt::mtime_hz() as u64 / 20;
            while rt::mtime() < t {
                yield_now().await;
            }
            let n = host_session(&cfg);
            print_host_log(n).await;
        }
        Some("off") => {
            radio_state().stop();
            outln!("radio stopped, clock off (b06000c0 = 0xff, b0600104 = 0)");
        }
        Some("regs") => {
            outln!(
                "clk b06000c0 {:#010x} b0600104 {:#010x}; aon b07100cc {:#010x}",
                soc::read(0xB060_00C0),
                soc::read(0xB060_0104),
                soc::read(0xB071_00CC)
            );
            for (base, len) in [(0xA020_0000, 0x1A0), (0xA020_8000, 0x20), (0xB403_0000, 0x140), (0xB404_0000, 0x2A0),
                (0xB406_0000, 0x60)]
            {
                outln!("-- {base:#010x}");
                console::hexdump(base, len).await;
            }
        }
        _ => outln!(
            "usage: radio cal [4|2] [rx|tx] | rx CHANNEL BASE PIPE:PREFIX... [SECONDS] | host [SECONDS] [DELAY_US] [prev] | off | regs"
        ),
    }
}

/// The SmartRF host role (the dongle's `srf_link_layer_host.c`, docs/hardware.md "SmartRF link layer"): answer the
/// paired keyboard's connect request on the pairing address, then follow the connection's hops, listen on each
/// event's channel until shortly before the next event, and answer every data packet with an empty data packet.
struct HostConfig {
    seconds: u32,
    /// µs between a reception and the start of our answer.
    delay_us: u32,
    /// Pipe 0's prefix: the low byte of the fourth `pair_info` word.
    prefix: u8,
    /// Answer data with the PID of the previous data packet, as the dongle's code reads; else with the received PID.
    pid_prev: bool,
}

const PAIR_BASE: u32 = 0xF5D7_F4F2;
const PAIR_PREFIX: u8 = 0xF4;
const CONN_BASE: u32 = 0xAFA0_CFA9;
/// How long after the expected time of a connection event we wait before counting it as missed.
const EVENT_MARGIN_US: u32 = 10_000;
/// How long before the expected time of the next event we stop listening on the last event's channel and hop. The
/// keyboard's event packets came 60–320 µs late on air, so the next one can come up to about 260 µs before the
/// expected time; the keyboard itself sends nothing between events within 171 µs of its next one.
const HOP_GUARD_US: u32 = 1_000;
/// Missed events after which the keyboard gives up the link (its connect request carries 16).
const MISSES_LOST: u32 = 16;

/// One entry of the session log, printed after the session: printing during it would delay the answers.
#[derive(Clone, Copy)]
struct HostEvent {
    /// The engine's timer (µs) at the reception, relative to the session start.
    time: u32,
    /// `C` connect request answered, `D` an event's first data packet answered, `r` a further data packet answered
    /// before the next event (a retransmission, or a report sent between events), `M` event missed, `L` link given
    /// up, `X` an unexpected or bad reception, `T` our transmission did not finish.
    kind: u8,
    ch: u8,
    len: u8,
    pid: u8,
    status: u32,
    /// µs from the reception time (`0xA02000A4`) to our transmit start, and from there to its end.
    latency: u16,
    tx_us: u16,
    data: [u8; 20],
}

const HOST_LOG: usize = 700;
static mut HOST_EVENTS: [HostEvent; HOST_LOG] =
    [HostEvent { time: 0, kind: 0, ch: 0, len: 0, pid: 0, status: 0, latency: 0, tx_us: 0, data: [0; 20] }; HOST_LOG];
static mut TX_BUF: [u8; 64] = [0; 64];

struct Connection {
    hop: radio::Hop,
    interval: u32,
    /// The expected time of the next event (engine timer, absolute).
    next: u32,
    misses: u32,
    last_pid: u8,
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Signed distance from now to `t` on the engine's wrapping µs timer.
fn until(t: u32) -> i32 {
    t.wrapping_sub(radio::timer()) as i32
}

/// One reception with a timeout; `None` if the engine did not finish within the timeout and a margin (then stopped).
fn rx_once(r: &radio::Radio, buf: &mut radio::RxBuf, timeout_us: u16) -> Option<radio::RxInfo> {
    r.set_rx_timeout(timeout_us);
    buf[0] = 0;
    r.rx_start(buf);
    let limit = radio::timer().wrapping_add(timeout_us as u32 + 5_000);
    loop {
        if let Some(i) = r.rx_poll(buf) {
            return Some(i);
        }
        if until(limit) < 0 {
            soc::write(0xA020_0008, 0xC);
            soc::write(0xA020_8004, 0);
            return None;
        }
    }
}

/// Transmit `data` (in SRAM) after waiting until `at`; returns (start, end) on the engine timer.
fn tx_once(r: &radio::Radio, data: &[u8], pipe: u8, pid: u8, flag: bool, at: u32) -> Option<(u32, u32)> {
    while until(at) > 0 {}
    let start = radio::timer();
    r.tx_start(data, pipe, pid, flag);
    loop {
        if r.done_poll().is_some() {
            return Some((start, radio::timer()));
        }
        if radio::timer().wrapping_sub(start) > 5_000 {
            soc::write(0xA020_0008, 0xC);
            soc::write(0xA020_8004, 0);
            return None;
        }
    }
}

/// Run the host role for `cfg.seconds`, blocking the polling loop; returns the number of log entries (they may exceed
/// the log's size; the rest are counted only).
fn host_session(cfg: &HostConfig) -> usize {
    let r = radio_state();
    // SAFETY: the log and the buffers are only used by this session and the printing after it.
    let (events, buf, tx) = unsafe { (&mut *&raw mut HOST_EVENTS, &mut *&raw mut RX_BUF, &mut *&raw mut TX_BUF) };
    let mut n = 0usize;
    radio::timer_start();
    let t0 = radio::timer();
    let end = cfg.seconds * 1_000_000;
    let mut log = |e: HostEvent| {
        if n < HOST_LOG {
            events[n] = HostEvent { time: e.time.wrapping_sub(t0), ..e };
        }
        n += 1;
    };
    let event = |kind, i: &radio::RxInfo, buf: &[u8; 256], ch, data_from: usize| {
        let mut data = [0u8; 20];
        let len = i.len().min(255);
        for (k, d) in data.iter_mut().enumerate() {
            *d = if data_from + k < len { buf[data_from + k] } else { 0 };
        }
        let time = if i.time != 0 { i.time } else { radio::timer() };
        HostEvent { time, kind, ch, len: len as u8, pid: i.pid() as u8, status: i.status, latency: 0, tx_us: 0, data }
    };
    let mark = |ch| HostEvent {
        time: radio::timer(),
        kind: 0,
        ch,
        len: 0,
        pid: 0,
        status: 0,
        latency: 0,
        tx_us: 0,
        data: [0; 20],
    };
    let mut conn: Option<Connection> = None;
    while radio::timer().wrapping_sub(t0) < end {
        let Some(c) = conn.as_mut() else {
            r.set_address(PAIR_BASE, &[(0, cfg.prefix), (6, PAIR_PREFIX)]);
            r.set_channel(4);
            tx[0] = 0x10;
            tx[1..20].fill(0);
            tx[1] = 1;
            let Some(i) = rx_once(r, buf, 0xFFFF) else { continue };
            if i.status & 0x4_0000 != 0 {
                continue; // an empty reception
            }
            let request = i.valid() && i.pipe() == 0 && i.len() == 20 && buf[0] & 0x1F == 0x10 && le32(&buf[1..5]) == 0;
            if !request {
                log(event(b'X', &i, buf, 4, 0));
                continue;
            }
            let rx_time = if i.time != 0 { i.time } else { radio::timer() };
            let Some((start, done)) = tx_once(r, &tx[..20], 0, 0, false, rx_time.wrapping_add(cfg.delay_us)) else {
                log(event(b'T', &i, buf, 4, 0));
                continue;
            };
            log(HostEvent {
                latency: start.wrapping_sub(rx_time) as u16,
                tx_us: done.wrapping_sub(start) as u16,
                ..event(b'C', &i, buf, 4, 0)
            });
            conn = Some(Connection {
                hop: radio::Hop { index: buf[13] % 37, increment: buf[14], map: [buf[15], buf[16], buf[17], buf[18], buf[19]] },
                interval: le32(&buf[5..9]),
                next: done.wrapping_add(u16::from_le_bytes([buf[9], buf[10]]) as u32),
                misses: 0,
                last_pid: 0,
            });
            r.set_address(CONN_BASE, &[(0, cfg.prefix)]);
            continue;
        };
        let ch = radio::rf_channel(c.hop.mapped(), r.rate);
        r.set_channel(ch);
        // First wait for the event's packet; once it is answered, stay on the channel until shortly before the next
        // event and answer whatever comes: the keyboard sends a queued report at once, between events, on the
        // channel of its last event (fw 1.13, docs/hardware.md "SmartRF link layer"), as the dongle listens there.
        let mut deadline = c.next.wrapping_add(EVENT_MARGIN_US);
        let mut got = false;
        while until(deadline) > 0 {
            let left = until(deadline).clamp(100, 0xFFFF) as u16;
            let Some(info) = rx_once(r, buf, left) else { continue };
            if info.status & 0x4_0000 != 0 {
                continue;
            }
            if !(info.valid() && info.pipe() == 0 && info.len() >= 1 && buf[0] & 0x1F == 0x12) {
                log(event(b'X', &info, buf, ch, 0));
                continue;
            }
            let pid = if cfg.pid_prev { c.last_pid } else { info.pid() as u8 };
            tx[0] = 0x12 | buf[0] & 0x80;
            let rx_time = if info.time != 0 { info.time } else { radio::timer() };
            let sent = tx_once(r, &tx[..1], 0, pid, true, rx_time.wrapping_add(cfg.delay_us));
            let e = event(if got { b'r' } else { b'D' }, &info, buf, ch, 0);
            match sent {
                Some((start, done)) => log(HostEvent {
                    latency: start.wrapping_sub(rx_time) as u16,
                    tx_us: done.wrapping_sub(start) as u16,
                    pid: e.pid | pid << 4,
                    ..e
                }),
                None => log(HostEvent { kind: b'T', ..e }),
            }
            c.last_pid = info.pid() as u8;
            if !got {
                c.next = rx_time.wrapping_add(c.interval);
                deadline = c.next.wrapping_sub(HOP_GUARD_US);
                got = true;
            }
        }
        c.hop.advance();
        if got {
            c.misses = 0;
        } else {
            log(HostEvent { kind: b'M', ..mark(ch) });
            c.next = c.next.wrapping_add(c.interval);
            c.misses += 1;
            if c.misses >= MISSES_LOST {
                log(HostEvent { kind: b'L', ..mark(ch) });
                conn = None;
            }
        }
    }
    r.set_rx_timeout(0xFFFF);
    n
}

async fn print_host_log(n: usize) {
    // SAFETY: the session has ended.
    let events = unsafe { &*&raw const HOST_EVENTS };
    let mut counts = [0u32; 7];
    for e in &events[..n.min(HOST_LOG)] {
        let mut l = Line::new();
        let _ = write!(l, "{} {:>9} us ch {:2}", e.kind as char, e.time, e.ch);
        match e.kind {
            b'C' => {
                let d = &e.data;
                let _ = write!(
                    l,
                    " lat {} tx {}: request interval {} first {} index {} hop {} map {:02x} {:02x} {:02x} {:02x} {:02x}",
                    e.latency,
                    e.tx_us,
                    le32(&d[5..9]),
                    u16::from_le_bytes([d[9], d[10]]),
                    d[13],
                    d[14],
                    d[15],
                    d[16],
                    d[17],
                    d[18],
                    d[19]
                );
            }
            b'D' | b'r' | b'T' | b'X' => {
                let _ = write!(
                    l,
                    " len {:2} pid {} ans {} status {:#x} lat {} tx {}:",
                    e.len,
                    e.pid & 3,
                    e.pid >> 4,
                    e.status,
                    e.latency,
                    e.tx_us
                );
                for b in &e.data[..(e.len as usize).clamp(1, 20)] {
                    let _ = write!(l, " {b:02x}");
                }
            }
            _ => {}
        }
        console::out_line(&l).await;
        if let Some(k) = b"CDrMLXT".iter().position(|&k| k == e.kind) {
            counts[k] += 1;
        }
    }
    outln!(
        "radio host: {n} log entries ({} shown): C {} D {} r {} M {} L {} X {} T {}",
        n.min(HOST_LOG),
        counts[0],
        counts[1],
        counts[2],
        counts[3],
        counts[4],
        counts[5],
        counts[6]
    );
}

/// Receive on one channel for a while and print every reception the engine reports: the time (mtime in µs and the
/// engine's timer), the decoded engine fields and the payload.
async fn radio_rx(ch: u8, base: u32, pipes: &[(u8, u8)], seconds: u64) {
    let r = radio_state();
    r.set_address(base, pipes);
    r.set_channel(ch);
    radio::timer_start();
    let hz = rt::mtime_hz() as u64;
    let t0 = rt::mtime();
    let e0 = radio::timer();
    outln!("radio rx: channel {ch}, base {base:#010x}, {} pipes, {seconds} s; timer {e0:#010x}", pipes.len());
    let end = t0 + seconds * hz;
    // SAFETY: the DMA buffer is only used here, one reception at a time.
    let buf = unsafe { &mut *&raw mut RX_BUF };
    let mut count = 0u32;
    let mut valid = 0u32;
    while rt::mtime() < end {
        buf.fill(0);
        r.rx_start(buf);
        let info = loop {
            if let Some(i) = r.rx_poll(buf) {
                break Some(i);
            }
            if rt::mtime() >= end {
                break None;
            }
            yield_now().await;
        };
        let Some(i) = info else { break };
        let us = (rt::mtime() - t0) * 1_000_000 / hz;
        count += 1;
        valid += i.valid() as u32;
        let mut l = Line::new();
        let _ = write!(
            l,
            "rx {count}: {us} us timer {:#010x} status {:#x}{} len {} pipe {} pid {} flag {} crc {:#08x}:",
            i.time,
            i.status,
            if i.valid() { "" } else { " (invalid)" },
            i.len(),
            i.pipe(),
            i.pid(),
            i.pid_crc & 1,
            i.crc
        );
        for b in &buf[..i.len().clamp(1, 64)] {
            let _ = write!(l, " {b:02x}");
        }
        console::out_line(&l).await;
    }
    let us = (rt::mtime() - t0) * 1_000_000 / hz;
    let e1 = radio::timer();
    outln!("radio rx: {count} receptions, {valid} valid; timer {e1:#010x}, {} ticks in {us} us", e1.wrapping_sub(e0));
}

impl App for Probe {
    const KEYBOARD_IMAGE: bool = false;

    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        outln!("probe: started by the ROM loader's stage 1; registers as the ROM left them:");
        for ((name, _), value) in BEFORE.iter().zip(&BEFORE_VALUES) {
            outln!("  {name}: {:#010x}", value.load(Ordering::Relaxed));
        }
    }

    /// None: the probe must not touch the SPI flash controller or the key matrix (and so does not link them).
    async fn keyboard_command(&self, _cmd: &str, _args: [Option<&str>; 3]) -> bool {
        false
    }

    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        if cmd != "radio" {
            return false;
        }
        radio_command(args).await;
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  radio cal [4|2] [rx|tx]  radio start (default 4 Mbit/s, receive): RF set-up, calibrations, SmartRF engine\r\n\
  radio rx CH BASE P:X.. [S]  receive on channel CH, base address BASE, pipe P with prefix X (hex), for S s\r\n\
  radio off        stop the engine, radio clock off\r\n\
  radio regs       radio clock and register blocks (read only)\r\n"
    }
}

fn run_session() -> Request {
    let mut ep_out_buffer = [0u8; 256];
    // Full speed: high speed needs the AHB clock at 30 MHz or more, and the probe keeps the ROM's clocks.
    let driver = usb::Driver::new(&OTG_STATE, &mut ep_out_buffer, false);
    let mut config = UsbConfig::new(0x1209, 0x0001);
    config.manufacturer = Some("ctrl87 open firmware");
    config.product = Some("Sagitta RAM probe (test)");
    config.serial_number = Some("probe");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 64];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut cdc_state = cdc_acm::State::new();
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    let cdc = CdcAcmClass::new(&mut builder, &mut cdc_state, 64);
    let mut device = builder.build();

    let count_loops = async {
        loop {
            console::LOOPS.fetch_add(1, Ordering::Relaxed);
            let rate = RADIO_SELFTEST.load(Ordering::Relaxed);
            if rate == 0x48 {
                // The host role against tools/emu-vendor.py --srf-device.
                radio_start(4, 24, true);
                let n = host_session(&HostConfig { seconds: 1, delay_us: 0, prefix: 0x5D, pid_prev: false });
                let mut l = Line::new();
                let _ = write!(l, "radio host selftest: {n} log entries");
                console::log_line(&l);
                RADIO_SELFTEST.store(0x80, Ordering::Relaxed);
            }
            if rate == 2 || rate == 4 {
                radio_start(rate as u32, 24, rate == 4);
                let r = radio_state();
                let mut l = Line::new();
                let _ = write!(l, "radio selftest: synthesizer {} timeouts, {} repeats, {} given up; I/Q {} timeouts",
                    r.synth.timeouts, r.synth.repeats, r.synth.given_up, r.iq_timeouts);
                console::log_line(&l);
                RADIO_SELFTEST.store(0x80, Ordering::Relaxed);
            }
            yield_now().await;
        }
    };
    let session = join4(device.run(), console::serve(cdc, &Probe), usb::poll_interrupts(&OTG_STATE), count_loops);
    match block_on(select(session, console::wait_request())) {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    for ((_, addr), value) in BEFORE.iter().zip(&BEFORE_VALUES) {
        value.store(soc::read(*addr), Ordering::Relaxed);
    }
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: started from the ROM loader");
    console::log_line(&l);

    // The ROM's loader is still attached to the host as a700:0002: let the host see it leave.
    soc::usb_disconnect();
    loop {
        let request = run_session();
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            Request::FullSpeed | Request::None => {}
        }
    }
}
