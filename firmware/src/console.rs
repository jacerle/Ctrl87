//! A text console on the CDC-ACM interface: a ring buffer that every part of the firmware can log into, and the
//! command interpreter. Commands that change state are spelled out in full (`reboot`, `loader`), so that a
//! modem prober sending `AT` commands cannot trigger them.

use core::cell::RefCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use critical_section::Mutex;
use embassy_futures::join::join;
#[cfg(feature = "rmk")]
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::CdcAcmClass;
use embassy_usb::driver::Driver;

#[cfg(not(feature = "rmk"))]
use crate::soc;
use crate::{kscan, matrix, rt};

/// What a firmware application adds to the console.
#[allow(async_fn_in_trait)]
pub trait App {
    /// False for the RAM probe, which runs from the ROM loader on any Sagitta board (the 2.4 GHz dongle too): `help`
    /// then leaves out the commands that touch the SPI flash controller or the key matrix (`keyboard_command`).
    const KEYBOARD_IMAGE: bool = true;

    /// Shown by `info` and at start-up.
    fn version(&self) -> &'static str;

    /// Extra lines for `info`.
    async fn info(&self) {}

    /// Handle an application command; returns false if `cmd` is not one.
    async fn command(&self, _cmd: &str, _arg: Option<&str>) -> bool {
        false
    }

    /// The commands that need a keyboard image (`flash`, `xip`, `scan`, `log`, `crash`); returns false if `cmd` is
    /// not one. The RAM probe overrides it with `false`: an `if A::KEYBOARD_IMAGE` around them would still link them,
    /// because the async state machine keeps a resume path for every await point.
    async fn keyboard_command(&self, cmd: &str, args: [Option<&str>; 3]) -> bool {
        keyboard_command(cmd, args).await
    }

    /// The same with all the words after the command; by default `command` with the first of them.
    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        self.command(cmd, args.split_ascii_whitespace().next()).await
    }

    /// Help lines for the application commands.
    fn help(&self) -> &'static [u8] {
        b""
    }

    /// Additional shared help lines printed after `help`.
    fn help_extra(&self) -> &'static [u8] {
        b""
    }
}

/// A formatted line on the stack; output beyond its capacity is cut off.
pub struct Line {
    buf: [u8; 512],
    len: usize,
}

impl Line {
    pub const fn new() -> Self {
        Self { buf: [0; 512], len: 0 }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn push_byte(&mut self, b: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = b;
            self.len += 1;
        }
    }
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Ring buffer size: about half of `.lowram` (8 KiB).
const RING_BYTES: usize = 0xF00;

struct Ring {
    buf: [u8; RING_BYTES],
    head: usize,
    len: usize,
    #[allow(dead_code)]
    dropped: u32,
}

// In the SRAM the bootloader leaves behind (link.x), so that it does not take space from the stack.
#[unsafe(link_section = ".lowram")]
static RING: Mutex<RefCell<Ring>> =
    Mutex::new(RefCell::new(Ring { buf: [0; RING_BYTES], head: 0, len: 0, dropped: 0 }));

/// Append to `RING`; when `overwrite` is true, evict the oldest bytes (through the next newline) to make room.
#[inline(never)]
fn push_ring(mut data: &[u8], overwrite: bool) -> usize {
    critical_section::with(|cs| {
        let mut r = RING.borrow_ref_mut(cs);
        let cap = r.buf.len();
        if overwrite {
            if data.len() > cap {
                data = &data[data.len() - cap..];
            }
            let space = cap - r.len;
            if data.len() > space {
                let mut drop_n = data.len() - space;
                r.head += drop_n;
                if r.head >= cap {
                    r.head -= cap;
                }
                r.len -= drop_n;
                while r.len > 0 {
                    let b = r.buf[r.head];
                    r.head += 1;
                    if r.head == cap {
                        r.head = 0;
                    }
                    r.len -= 1;
                    drop_n += 1;
                    if b == b'\n' {
                        break;
                    }
                }
                r.dropped = r.dropped.wrapping_add(drop_n as u32);
            }
        }
        let n = data.len().min(cap - r.len);
        let mut pos = r.head + r.len;
        if pos >= cap {
            pos -= cap;
        }
        for &b in &data[..n] {
            r.buf[pos] = b;
            pos += 1;
            if pos == cap {
                pos = 0;
            }
        }
        r.len += n;
        n
    })
}

/// Take up to `out.len()` bytes from the ring.
pub fn pop(out: &mut [u8]) -> usize {
    critical_section::with(|cs| {
        let mut r = RING.borrow_ref_mut(cs);
        let cap = r.buf.len();
        let n = out.len().min(r.len);
        for o in &mut out[..n] {
            *o = r.buf[r.head];
            r.head += 1;
            if r.head == cap {
                r.head = 0;
            }
            r.len -= 1;
        }
        n
    })
}

pub fn pending() -> usize {
    critical_section::with(|cs| RING.borrow_ref(cs).len)
}

/// Log without waiting: when full, the oldest bytes (up to the next newline) are overwritten.
#[cfg(feature = "diag-logs")]
pub fn log(data: &[u8]) {
    push_ring(data, true);
}

#[cfg(not(feature = "diag-logs"))]
#[inline]
pub fn log(_data: &[u8]) {}

#[cfg(feature = "diag-logs")]
pub fn log_line(line: &Line) {
    log(line.as_bytes());
    log(b"\r\n");
}

#[cfg(not(feature = "diag-logs"))]
#[inline]
pub fn log_line(_line: &Line) {}

/// Active compile-time `diag-*` features reported by `info`.
pub const fn diag_summary() -> &'static str {
    match (cfg!(feature = "diag-crash"), cfg!(feature = "diag-logs"), cfg!(feature = "diag-console")) {
        (true, true, true) => "crash,logs,console",
        (true, true, false) => "crash,logs",
        (true, false, true) => "crash,console",
        (false, true, true) => "logs,console",
        (true, false, false) => "crash",
        (false, true, false) => "logs",
        (false, false, true) => "console",
        (false, false, false) => "none",
    }
}

/// Active compile-time `feat-*` user features reported by `info`.
/// Computed at compile time so only the single active string literal is emitted in `.xip.rodata`.
#[cfg(feature = "rmk")]
const FEAT_SUMMARY: &str = {
    const BUF: ([u8; 40], usize) = {
        let mut b = [0u8; 40];
        let mut n = 0;
        let parts: &[(&str, bool)] = &[
            ("ble", cfg!(feature = "feat-ble")),
            ("radio", cfg!(feature = "feat-radio")),
            ("display", cfg!(feature = "feat-display")),
            ("backlight", cfg!(feature = "feat-backlight")),
            ("spectrum", cfg!(feature = "feat-spectrum")),
        ];
        let mut i = 0;
        while i < parts.len() {
            if parts[i].1 {
                if n > 0 {
                    b[n] = b',';
                    n += 1;
                }
                let s = parts[i].0.as_bytes();
                let mut j = 0;
                while j < s.len() {
                    b[n] = s[j];
                    n += 1;
                    j += 1;
                }
            }
            i += 1;
        }
        if n == 0 {
            b[0] = b'n';
            b[1] = b'o';
            b[2] = b'n';
            b[3] = b'e';
            n = 4;
        }
        (b, n)
    };
    match core::str::from_utf8(BUF.0.split_at(BUF.1).0) {
        Ok(s) => s,
        Err(_) => unreachable!(),
    }
};

/// `AA C0` console tunnel over the 2.4 GHz dongle's interface-1 vendor channel (32-byte HID reports).
///
/// Frame layout: `[0xAA, 0xC0, seq, flags_len, payload[0..28]]`
/// - `flags_len & 0x1F`: payload length (`0..=28`)
/// - `0x20` (`RF_FLAG_END`): last chunk of command (Host→Kbd) or response (Kbd→Host)
/// - `0x40` (`RF_FLAG_RESET`): Host→Kbd first chunk of a new command (clears RX/TX buffers)
/// - `0x80` (`RF_FLAG_ACK`): Kbd→Host ACK of non-final command chunk `seq`; Host→Kbd pull response chunk `seq`
#[cfg(feature = "rmk")]
pub const RF_CMD_TUNNEL: u8 = 0xC0;
#[cfg(feature = "rmk")]
const RF_PAYLOAD_MAX: usize = 28;
#[cfg(feature = "rmk")]
const RF_LEN_MASK: u8 = 0x1F;
#[cfg(feature = "rmk")]
const RF_FLAG_END: u8 = 0x20;
#[cfg(feature = "rmk")]
const RF_FLAG_RESET: u8 = 0x40;
#[cfg(feature = "rmk")]
const RF_FLAG_ACK: u8 = 0x80;
#[cfg(feature = "rmk")]
const RF_CMD_CAP: usize = 128;
#[cfg(feature = "rmk")]
const RF_TX_CAP: usize = 1024;

#[cfg(feature = "rmk")]
struct RfTunnel {
    cmd_buf: [u8; RF_CMD_CAP],
    cmd_len: usize,
    cmd_ready: bool,
    rx_open: bool,
    last_rx_seq: u8,
    has_rx_seq: bool,
    capturing: bool,
    tx_buf: [u8; RF_TX_CAP],
    tx_len: usize,
    reply: Option<[u8; 32]>,
}

#[cfg(feature = "rmk")]
static RF_TUNNEL: Mutex<RefCell<RfTunnel>> = Mutex::new(RefCell::new(RfTunnel {
    cmd_buf: [0; RF_CMD_CAP],
    cmd_len: 0,
    cmd_ready: false,
    rx_open: false,
    last_rx_seq: 0,
    has_rx_seq: false,
    capturing: false,
    tx_buf: [0; RF_TX_CAP],
    tx_len: 0,
    reply: None,
}));

#[cfg(feature = "rmk")]
fn rf_make_tx_chunk(t: &RfTunnel, seq: u8) -> [u8; 32] {
    let mut pkt = [0u8; 32];
    pkt[0] = 0xAA;
    pkt[1] = RF_CMD_TUNNEL;
    pkt[2] = seq;
    let offset = (seq as usize) * RF_PAYLOAD_MAX;
    if offset >= t.tx_len {
        pkt[3] = RF_FLAG_END;
    } else {
        let rem = t.tx_len - offset;
        let n = rem.min(RF_PAYLOAD_MAX);
        let end = if offset + n >= t.tx_len { RF_FLAG_END } else { 0 };
        pkt[3] = (n as u8) | end;
        pkt[4..4 + n].copy_from_slice(&t.tx_buf[offset..offset + n]);
    }
    pkt
}

/// Handle an incoming `AA C0` vendor report from the 2.4 GHz dongle. Returns an immediate reply packet when one is
/// ready (ACK for a non-final command chunk, or the requested response chunk on `RF_FLAG_ACK`).
#[cfg(feature = "rmk")]
pub fn on_rf_vendor_request(req: [u8; 32]) -> Option<[u8; 32]> {
    let seq = req[2];
    let fl = req[3];
    critical_section::with(|cs| {
        let mut t = RF_TUNNEL.borrow_ref_mut(cs);
        if t.capturing {
            return None;
        }
        if fl & RF_FLAG_ACK != 0 {
            return if t.cmd_ready { None } else { Some(rf_make_tx_chunk(&t, seq)) };
        }
        if fl & RF_FLAG_RESET != 0 {
            t.cmd_len = 0;
            t.cmd_ready = false;
            t.rx_open = true;
            t.has_rx_seq = false;
            t.tx_len = 0;
            t.reply = None;
        }
        let n = ((fl & RF_LEN_MASK) as usize).min(RF_PAYLOAD_MAX);
        let dup = t.has_rx_seq && t.last_rx_seq == seq;
        if !dup {
            if !t.rx_open || t.cmd_ready || (t.has_rx_seq && seq != t.last_rx_seq.wrapping_add(1)) {
                return None;
            }
            let space = RF_CMD_CAP - t.cmd_len;
            let copy = n.min(space);
            let start = t.cmd_len;
            t.cmd_buf[start..start + copy].copy_from_slice(&req[4..4 + copy]);
            t.cmd_len += copy;
            t.last_rx_seq = seq;
            t.has_rx_seq = true;
            if fl & RF_FLAG_END != 0 {
                t.rx_open = false;
                t.cmd_ready = true;
                return None;
            }
        } else if fl & RF_FLAG_END != 0 {
            // Duplicate final chunk: if response is already built, re-send chunk 0.
            return if !t.cmd_ready { Some(rf_make_tx_chunk(&t, 0)) } else { None };
        }
        let mut ack = [0u8; 32];
        ack[0] = 0xAA;
        ack[1] = RF_CMD_TUNNEL;
        ack[2] = seq;
        ack[3] = RF_FLAG_ACK;
        Some(ack)
    })
}

/// Take the next queued `AA C0` reply packet (chunk 0 after a tunneled command finishes).
#[cfg(feature = "rmk")]
pub fn take_rf_reply() -> Option<[u8; 32]> {
    critical_section::with(|cs| RF_TUNNEL.borrow_ref_mut(cs).reply.take())
}

/// Clear buffered `AA C0` tunnel state on 2.4 GHz radio stop/start so stale replies are never sent across sessions.
#[cfg(feature = "rmk")]
pub fn reset_rf_tunnel() {
    critical_section::with(|cs| {
        let mut t = RF_TUNNEL.borrow_ref_mut(cs);
        t.cmd_len = 0;
        t.cmd_ready = false;
        t.rx_open = false;
        t.has_rx_seq = false;
        t.tx_len = 0;
        t.reply = None;
    });
}

#[cfg(feature = "rmk")]
fn rf_finish_capture() {
    critical_section::with(|cs| {
        let mut t = RF_TUNNEL.borrow_ref_mut(cs);
        if t.capturing {
            t.capturing = false;
            t.cmd_ready = false;
            t.reply = Some(rf_make_tx_chunk(&t, 0));
        }
    });
}

#[cfg(feature = "rmk")]
async fn wait_rf_cmd(out: &mut [u8; RF_CMD_CAP]) -> usize {
    loop {
        let len = critical_section::with(|cs| {
            let mut t = RF_TUNNEL.borrow_ref_mut(cs);
            if !t.cmd_ready {
                return None;
            }
            let n = t.cmd_len;
            out[..n].copy_from_slice(&t.cmd_buf[..n]);
            t.cmd_len = 0;
            t.tx_len = 0;
            t.capturing = true;
            Some(n)
        });
        if let Some(n) = len {
            return n;
        }
        yield_now().await;
    }
}

/// Write everything, waiting for the CDC writer to make room.
pub async fn out(data: &[u8]) {
    #[cfg(feature = "rmk")]
    {
        let captured = critical_section::with(|cs| {
            let mut t = RF_TUNNEL.borrow_ref_mut(cs);
            if !t.capturing {
                return false;
            }
            let space = RF_TX_CAP - t.tx_len;
            let n = data.len().min(space);
            let start = t.tx_len;
            t.tx_buf[start..start + n].copy_from_slice(&data[..n]);
            t.tx_len += n;
            if n < data.len() {
                t.tx_buf[RF_TX_CAP - 5..RF_TX_CAP].copy_from_slice(b"...\r\n");
            }
            true
        });
        if captured {
            return;
        }
    }
    let mut rest = data;
    while !rest.is_empty() {
        let n = push_ring(rest, false);
        rest = &rest[n..];
        if !rest.is_empty() {
            yield_now().await;
        }
    }
}

pub async fn out_line(line: &Line) {
    out(line.as_bytes()).await;
    out(b"\r\n").await;
}

/// Format a line and send it on the console, waiting for room.
#[macro_export]
macro_rules! outln {
    ($($arg:tt)*) => {{
        use core::fmt::Write as _;
        let mut l = $crate::console::Line::new();
        let _ = core::write!(l, $($arg)*);
        $crate::console::out_line(&l).await;
    }};
}

/// What the main loop should do after the current USB session.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Request {
    None = 0,
    /// Not from the console: the host enumerated a high-speed session at full speed.
    FullSpeed = 1,
    Reboot = 2,
    Loader = 3,
    /// `ctrl87-rmk` only: `AON +0x00 = 2` deep power-down (`deepsleep`, or `app::power`'s auto deep sleep).
    #[cfg(feature = "rmk")]
    DeepSleep = 4,
}

static REQUEST: AtomicU8 = AtomicU8::new(Request::None as u8);
/// Requested duration (s) for `Request::DeepSleep` (AON timer wake safety test).
#[cfg(feature = "rmk")]
pub static DEEP_SLEEP_S: AtomicU32 = AtomicU32::new(10);
/// Key event log. Off by default: anyone who can open the console could read what is typed.
pub static LOG_KEYS: AtomicBool = AtomicBool::new(false);
/// Passes through the polling loop; the applications' scan tasks count them (every pass polls every task once).
pub static LOOPS: AtomicU32 = AtomicU32::new(0);

pub fn request() -> Request {
    match REQUEST.load(Ordering::SeqCst) {
        2 => Request::Reboot,
        3 => Request::Loader,
        #[cfg(feature = "rmk")]
        4 => Request::DeepSleep,
        _ => Request::None,
    }
}

pub fn clear_request() {
    REQUEST.store(Request::None as u8, Ordering::SeqCst);
}

/// Request `Request::DeepSleep` without the AON timer from the polling loop (`app::power`'s long-idle auto deep sleep),
/// unless another request is pending (both are set from the polling loop, never from an interrupt).
#[cfg(feature = "rmk")]
pub fn request_deep_sleep() {
    if REQUEST.load(Ordering::SeqCst) == Request::None as u8 {
        DEEP_SLEEP_S.store(0, Ordering::Relaxed);
        REQUEST.store(Request::DeepSleep as u8, Ordering::SeqCst);
    }
}

/// Wait until the console requests a reboot, or until a high-speed session finds itself on a full-speed link.
pub async fn wait_request() -> Request {
    core::future::poll_fn(|cx| match request() {
        Request::None if crate::usb::FULL_SPEED_LINK.load(Ordering::Relaxed) => core::task::Poll::Ready(Request::FullSpeed),
        Request::None => {
            cx.waker().wake_by_ref();
            core::task::Poll::Pending
        }
        r => core::task::Poll::Ready(r),
    })
    .await
}

/// Let the CDC writer send what is queued (up to about 1 s).
async fn drain() {
    let start = rt::mcycle();
    while pending() > 0 && rt::mcycle().wrapping_sub(start) < rt::sysclk_hz() {
        yield_now().await;
    }
}

/// Let the CDC writer send what is queued (up to about 1 s), then ask the main loop to end the session.
pub async fn finish_and_request(r: Request) {
    #[cfg(feature = "rmk")]
    rf_finish_capture();
    drain().await;
    let start = rt::mcycle();
    while rt::mcycle().wrapping_sub(start) < rt::sysclk_hz() / 20 {
        yield_now().await;
    }
    REQUEST.store(r as u8, Ordering::SeqCst);
}

#[cfg(not(feature = "rmk"))]
fn parse_num(s: &str) -> Option<usize> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        usize::from_str_radix(h, 16).ok()
    } else {
        usize::from_str_radix(s, 16).ok()
    }
}

#[cfg(not(feature = "rmk"))]
pub async fn hexdump(addr: usize, len: usize) {
    let mut a = addr & !3;
    let end = addr.saturating_add(len);
    while a < end {
        let mut l = Line::new();
        let _ = write!(l, "{a:08x}:");
        for i in 0..8 {
            match rt::probe_read(a + 4 * i) {
                Some(v) => {
                    let _ = write!(l, " {v:08x}");
                }
                None => {
                    let _ = write!(l, " --------");
                }
            }
        }
        out_line(&l).await;
        a += 32;
    }
}

async fn cmd_info(app: &impl App) {
    #[cfg(feature = "rmk")]
    {
        let (unused, stack) = rt::stack_unused();
        outln!("{}; stack {unused}/{stack} free", app.version());
        outln!("diag: {}\r\nfeat: {FEAT_SUMMARY}", diag_summary());
        app.info().await;
    }
    #[cfg(not(feature = "rmk"))]
    {
        use soc::{AON_BASE, CLOCK_BASE, SYS_BASE, USB_OTG, read};
        let (dt, dc, measured_hz) = rt::measure_mtime();
        outln!(
            "{}; sysclk {} Hz; mtime {dt} per {dc} cycles -> {measured_hz} Hz (boot {} Hz); {} OUT packets",
            app.version(),
            rt::sysclk_hz(),
            rt::mtime_hz(),
            crate::usb::RX_PACKETS.load(Ordering::Relaxed)
        );
        let (unused, stack) = rt::stack_unused();
        outln!("stack: {unused} of {stack} bytes never used");
        // Passes through the polling loop in 100 ms, while this task waits in it.
        let (l0, t0) = (LOOPS.load(Ordering::Relaxed), rt::mtime());
        while rt::mtime().wrapping_sub(t0) < rt::mtime_hz() as u64 / 10 {
            yield_now().await;
        }
        let loops = LOOPS.load(Ordering::Relaxed).wrapping_sub(l0);
        outln!("polling loop: {} passes/s, {} cycles per pass", loops * 10, rt::sysclk_hz() / 10 / loops.max(1));
        let dsts = read(USB_OTG + 0x808);
        let speed = match dsts >> 1 & 3 {
            0 => "high",
            1 | 3 => "full",
            _ => "low",
        };
        outln!(
            "usb: {speed} speed (dsts {dsts:#x}), gsnpsid {:#x}, ghwcfg1-4 {:#x} {:#x} {:#x} {:#x}",
            read(USB_OTG + 0x40),
            read(USB_OTG + 0x44),
            read(USB_OTG + 0x48),
            read(USB_OTG + 0x4C),
            read(USB_OTG + 0x50)
        );
        app.info().await;
        outln!("boot: b0700004 {:#010x} b0700008 {:#010x}", read(SYS_BASE + 4), read(SYS_BASE + 8));
        outln!(
            "sys: +14 {:#010x} +18 {:#010x} +20 {:#010x} +24 {:#010x}",
            read(SYS_BASE + 0x14),
            read(SYS_BASE + 0x18),
            read(SYS_BASE + 0x20),
            read(SYS_BASE + 0x24)
        );
        outln!(
            "aon: +04 {:#x} +08 {:#x} +0c {:#x} +2c {:#x} +78 {:#x} +88 {:#x} +b8 {:#x}",
            read(AON_BASE + 0x04),
            read(AON_BASE + 0x08),
            read(AON_BASE + 0x0C),
            read(AON_BASE + 0x2C),
            read(AON_BASE + 0x78),
            read(AON_BASE + 0x88),
            read(AON_BASE + 0xB8)
        );
        let mut l = Line::new();
        let _ = write!(l, "clk:");
        for off in [0x08, 0x0C, 0x10, 0x14, 0x1C, 0x80, 0x84, 0xA8, 0xAC, 0xC4, 0xCC] {
            let _ = write!(l, " +{off:02x} {:#x}", read(CLOCK_BASE + off));
        }
        out_line(&l).await;
        let mut l = Line::new();
        let _ = write!(l, "csr 0x7e1 ");
        let v: u32;
        // SAFETY: reading a T-Head extension CSR.
        unsafe { core::arch::asm!("csrr {}, 0x7e1", out(reg) v) };
        let _ = write!(l, "{v:#x}; mtvec {:#x}", {
            let t: u32;
            unsafe { core::arch::asm!("csrr {}, mtvec", out(reg) t) };
            t
        });
        out_line(&l).await;
    }
}

async fn cmd_xip() {
    let (start, end) = crate::xip::range();
    outln!(
        "xip: code {start:#x}..{end:#x} ({} bytes); window shows our image: {}",
        end - start,
        crate::xip::image_in_window()
    );
    let b = crate::xip::bench();
    outln!(
        "1 KiB of code (32 lines), cycles cold/warm: xip {}/{}, sram {}/{}",
        b.xip_cold,
        b.xip_warm,
        b.sram_cold,
        b.sram_warm
    );
    outln!("4 KiB read through the xip window, cycles cold/warm: {}/{}", b.read_cold, b.read_warm);
    match rt::probe_read(0xF020_0000) {
        Some(v) => outln!("remap unit f0200000 (enable mask): {v:#x}"),
        None => outln!("remap unit f0200000: fault"),
    }
}

#[cfg(not(feature = "rmk"))]
async fn cmd_efuse() {
    let mut e = [0u8; 32];
    match soc::efuse_read(0, &mut e) {
        Ok(()) => {
            let mut l = Line::new();
            let _ = write!(l, "efuse:");
            for b in e {
                let _ = write!(l, " {b:02x}");
            }
            out_line(&l).await;
        }
        Err(()) => outln!("efuse read failed"),
    }
}

/// `scan [gpio|hw [vendor|up|none] [SECONDS]]`: the scan mode (RAM only; after a reset M3 asks for hw, RMK stays on
/// GPIO), its counters and the keys down.
async fn cmd_scan(args: [Option<&str>; 3]) {
    const USAGE: &str = "usage: scan [gpio|hw [vendor|up|none] [SECONDS (1-3600): then back to gpio]]";
    match args[0] {
        None => {}
        Some("gpio") if args[1].is_none() => matrix::request_mode(None, None),
        Some("hw") => {
            let (mut pads, mut seconds) = (kscan::Pads::Vendor, None);
            for w in args[1..].iter().flatten() {
                match *w {
                    "vendor" => pads = kscan::Pads::Vendor,
                    "up" => pads = kscan::Pads::Up,
                    "none" => pads = kscan::Pads::None,
                    n => match n.parse::<u32>() {
                        Ok(s @ 1..=3600) => seconds = Some(s),
                        _ => return outln!("{USAGE}"),
                    },
                }
            }
            matrix::request_mode(Some(pads), seconds);
        }
        _ => return outln!("{USAGE}"),
    }
    let (idle, scans, quick, presses, state, hw, fixes, until, drops) = critical_section::with(|cs| {
        let m = matrix::MATRIX.borrow_ref(cs);
        (m.idle_rows, m.scans, m.quick, m.presses, m.state, m.hw, m.resync_fixes, m.hw_until, m.lockout_drops)
    });
    let pads = match kscan::pads() {
        kscan::Pads::Vendor => "vendor",
        kscan::Pads::Up => "up",
        kscan::Pads::None => "none",
    };
    outln!(
        "mode {}{}",
        if hw { "hw (kscan), pads " } else { "gpio" },
        if hw { pads } else { "" }
    );
    if let Some(t) = until {
        outln!("a test: back to gpio in {} s", t.saturating_sub(matrix::now_us()) / 1_000_000);
    }
    if matrix::mode_pending() {
        outln!("a mode change is waiting until no key is down");
    }
    outln!(
        "gpio: rows idle {idle:#04x}; {scans} scans, {quick} of them quick (no key closed with all columns driven: one \
         settle instead of 16); {presses} presses in both modes"
    );
    let k = kscan::stats();
    if k.events != 0 || k.rows != 0 || hw {
        outln!(
            "kscan: {} events ({} bad bytes, {} dropped by the 10 ms lock-out), DMA reports {} full {} partial, \
             row-word reports {} ({} keys corrected), other status {} (bits {:#x}); rows {:08x} {:08x} {:08x} {:08x} \
             {:08x} {:08x} {:08x}",
            k.events,
            k.bad,
            drops,
            k.full,
            k.partial,
            k.rows,
            fixes,
            k.other,
            k.other_bits,
            k.last_rows[0],
            k.last_rows[1],
            k.last_rows[2],
            k.last_rows[3],
            k.last_rows[4],
            k.last_rows[5],
            k.last_rows[6]
        );
    }
    let mut l = Line::new();
    let _ = write!(l, "down:");
    for (r, bits) in state.iter().enumerate() {
        for c in 0..16 {
            if bits >> c & 1 != 0 {
                let _ = write!(l, " ({r},{c})");
            }
        }
    }
    out_line(&l).await;
}

/// The help text stays in XIP `.rodata` by default (`link.x`).
async fn cmd_help<A: App>(app: &A) {
    #[cfg(not(feature = "rmk"))]
    {
        out(b"commands:\r\n\
  info             clocks, PMU, boot-mode and USB registers, stack watermark, loop rate; measures mtime\r\n\
  efuse            the 32 eFuse bytes (read only)\r\n")
        .await;
        if A::KEYBOARD_IMAGE {
            out(b"\
  flash            SPI flash ID, status registers, controller set-up, storage partition\r\n\
  xip              code in the flash XIP window; cache-miss cost of code and data in XIP and SRAM\r\n")
            .await;
        }
        out(b"\
  peek ADDR [LEN]  hex dump of memory below 0x40000000 (faults show as --------)\r\n\
  reg ADDR         read one 32-bit register at any address\r\n\
  rom              peek 0 10000 (the mask ROM)\r\n")
        .await;
        if A::KEYBOARD_IMAGE {
            out(b"\
  scan [gpio|hw [vendor|up|none] [S]] the scan mode, RAM only: hw = the kscan block (pad pulls as the vendor's or all\r\n\
                   up/none; starts once no key is down; with S, back to gpio after S seconds), gpio = back at once;\r\n\
                   after a reset the keyboard firmware asks for hw; matrix statistics and keys down\r\n\
  log on|off       key event log (default off)\r\n")
            .await;
        }
    }
    #[cfg(feature = "rmk")]
    {
        out(app.help_extra()).await;
    }
    #[cfg(not(feature = "rmk"))]
    {
        out(app.help()).await;
        out(app.help_extra()).await;
        if A::KEYBOARD_IMAGE {
            out(b"\
  crash [clear]    the crash record and watchdog state\r\n")
            .await;
        }
        out(b"\
  reboot           soft reset\r\n\
  loader           enter ROM USB loader\r\n")
        .await;
    }
}

/// `crash [clear | test trap|panic|hang]`: the crash record (`crash.rs`) and the watchdog (`wdt.rs`).
#[cfg(any(not(feature = "rmk"), feature = "diag-crash"))]
async fn cmd_crash(a1: Option<&str>, a2: Option<&str>) {
    use crate::crash;
    #[cfg(not(feature = "rmk"))]
    use crate::wdt;
    match (a1, a2) {
        (None, None) => {}
        (Some("clear"), None) => {
            let n = crash::dismiss();
            outln!("crash alert dismissed ({n} automatic restart(s))");
        }
        #[cfg(not(feature = "rmk"))]
        (Some("test"), Some(kind @ ("trap" | "panic" | "hang"))) => {
            if kind == "hang" && !wdt::running() {
                return outln!("crash test hang: the watchdog is not running, so only a power-off would end it; refused");
            }
            outln!("crash test {kind}: the keyboard restarts now");
            drain().await;
            match kind {
                "trap" => crash::test_trap(),
                "panic" => crash::test_panic(),
                _ => crash::test_hang(),
            }
        }
        _ => return outln!("usage: crash [clear]"),
    }
    let i = crash::info();
    outln!("crash: start {}{} crashes={} alert={}", i.boot, if i.fresh { " (por)" } else { "" }, i.crashes, i.alert);
    let mut l = Line::new();
    let _ = l.write_str("latest: ");
    crash::describe(&mut l, &i.last);
    crash::write_wakes(&mut l);
    out_line(&l).await;
    #[cfg(not(feature = "rmk"))]
    {
        let a = crash::aon_at_start();
        outln!("this start: AON +04 {:#x} +78 {:#x} +88 {:#x}; up {} ms", a[0], a[1], a[2], crash::uptime_ms());
        let w = wdt::status();
        let [cr, torr, _, _] = w.regs;
        if w.rate_hz != 0 {
            outln!("wdt: on {} ms ({} feeds) CR={cr:#x} TORR={torr:#x}", w.timeout_ms, w.feeds);
        } else {
            outln!("wdt: off CR={cr:#x}");
        }
    }
}

/// `crash [clear | test trap|panic|hang]`: the crash record (`crash.rs`) and the watchdog (`wdt.rs`).
#[cfg(any(not(feature = "rmk"), feature = "diag-crash"))]
pub async fn crash_command(a1: Option<&str>, a2: Option<&str>) {
    cmd_crash(a1, a2).await;
}

/// The default `App::keyboard_command`.
pub async fn keyboard_command(cmd: &str, [a1, a2, a3]: [Option<&str>; 3]) -> bool {
    match cmd {
        "flash" => crate::flash::report().await,
        "xip" => cmd_xip().await,
        "scan" => crate::xip::cold(cmd_scan([a1, a2, a3])).await,
        "log" => {
            match a1 {
                Some("on") => LOG_KEYS.store(true, Ordering::SeqCst),
                Some("off") => LOG_KEYS.store(false, Ordering::SeqCst),
                _ => {}
            }
            outln!("log {}", if LOG_KEYS.load(Ordering::SeqCst) { "on" } else { "off" });
        }
        #[cfg(any(not(feature = "rmk"), feature = "diag-crash"))]
        "crash" => crate::xip::cold(cmd_crash(a1, a2)).await,
        _ => return false,
    }
    true
}

pub async fn run_command<A: App>(line: &str, app: &A) {
    let mut words = line.split_ascii_whitespace();
    let Some(cmd) = words.next() else { return };
    let a1 = words.next();
    let a2 = words.next();
    match cmd {
        "help" | "?" => cmd_help(app).await,
        "info" => cmd_info(app).await,
        #[cfg(not(feature = "rmk"))]
        "efuse" => cmd_efuse().await,
        "flash" | "xip" | "scan" | "log" | "crash" => {
            if !crate::xip::cold(app.keyboard_command(cmd, [a1, a2, words.next()])).await {
                outln!("{cmd}: not available");
            }
        }
        #[cfg(not(feature = "rmk"))]
        "rom" => hexdump(0, 0x10000).await,
        #[cfg(not(feature = "rmk"))]
        "peek" => match (a1.and_then(parse_num), a2.map(parse_num).unwrap_or(Some(0x40))) {
            (Some(a), Some(n)) if a < 0x4000_0000 && n <= 0x10_0000 => hexdump(a, n).await,
            _ => outln!("usage: peek ADDR [LEN] (hex, ADDR below 40000000)"),
        },
        #[cfg(not(feature = "rmk"))]
        "reg" => match a1.and_then(parse_num) {
            Some(a) if a & 3 == 0 => match rt::probe_read(a) {
                Some(v) => outln!("{a:08x}: {v:08x}"),
                None => outln!("{a:08x}: fault"),
            },
            _ => outln!("usage: reg ADDR (hex, word aligned)"),
        },
        "reboot" | "loader" => {
            let req = if cmd == "loader" {
                outln!("boot mode 3, rebooting");
                Request::Loader
            } else {
                outln!("rebooting");
                Request::Reboot
            };
            finish_and_request(req).await;
        }
        #[cfg(feature = "rmk")]
        "deepsleep" => {
            let s = a1.and_then(|w| w.parse::<u32>().ok()).unwrap_or(10).clamp(1, 60);
            DEEP_SLEEP_S.store(s, Ordering::Relaxed);
            outln!("deep sleep {s}s");
            finish_and_request(Request::DeepSleep).await;
        }
        _ => {
            let args = line.trim_start()[cmd.len()..].trim();
            if !app.command_args(cmd, args).await {
                outln!("unknown command (try help)");
            }
        }
    }
}

/// Serve the console on a CDC-ACM interface: output from the log ring, input as command lines with echo.
pub async fn serve<'d, D: Driver<'d>>(class: CdcAcmClass<'d, D>, app: &impl App) {
    let (mut tx, mut rx) = class.split();

    let output = async {
        let mut pkt = [0u8; 64];
        // The host ends a bulk transfer only on a short packet: after a full one, send a zero-length packet once idle.
        let mut need_zlp = false;
        // Output waits until the port has been open (DTR) for 100 ms: right after opening, the host's tty may still
        // echo what it receives, which would come back to us as input.
        let mut dtr_since: Option<u64> = None;
        loop {
            tx.wait_connection().await;
            dtr_since = match (tx.dtr(), dtr_since) {
                (false, _) => None,
                (true, None) => Some(rt::mtime()),
                (true, t) => t,
            };
            let settled = dtr_since.is_some_and(|t| rt::mtime().wrapping_sub(t) > rt::mtime_hz() as u64 / 10);
            let n = if settled { pop(&mut pkt) } else { 0 };
            if n == 0 {
                if need_zlp {
                    need_zlp = false;
                    let _ = tx.write_packet(&[]).await;
                }
                yield_now().await;
                continue;
            }
            need_zlp = n == tx.max_packet_size() as usize;
            let _ = tx.write_packet(&pkt[..n]).await;
        }
    };

    let input = async {
        let mut pkt = [0u8; 512];
        let mut line = [0u8; 80];
        let mut len = 0;
        #[cfg(feature = "rmk")]
        let mut rf_cmd = [0u8; RF_CMD_CAP];
        let mut pending_usb_start = 0usize;
        let mut pending_usb_len = 0usize;
        loop {
            let mut rf_len: Option<usize> = None;
            if pending_usb_start >= pending_usb_len {
                pending_usb_start = 0;
                pending_usb_len = 0;
                #[cfg(feature = "rmk")]
                match select(
                    async {
                        rx.wait_connection().await;
                        rx.read_packet(&mut pkt).await
                    },
                    wait_rf_cmd(&mut rf_cmd),
                )
                .await
                {
                    Either::First(Ok(n)) => pending_usb_len = n,
                    Either::First(Err(_)) => continue,
                    Either::Second(n) => rf_len = Some(n),
                }
                #[cfg(not(feature = "rmk"))]
                {
                    rx.wait_connection().await;
                    let Ok(n) = rx.read_packet(&mut pkt).await else { continue };
                    pending_usb_len = n;
                }
            }
            let mut exec_usb = false;
            if rf_len.is_none() {
                while pending_usb_start < pending_usb_len {
                    let b = pkt[pending_usb_start];
                    pending_usb_start += 1;
                    match b {
                        b'\r' | b'\n' => {
                            out(b"\r\n").await;
                            exec_usb = true;
                            break;
                        }
                        0x08 | 0x7F if len > 0 => {
                            len -= 1;
                            out(b"\x08 \x08").await;
                        }
                        0x20..=0x7E if len < line.len() => {
                            line[len] = b;
                            len += 1;
                            out(&[b]).await;
                        }
                        _ => {}
                    }
                }
            }
            let cmd_bytes: Option<&[u8]> = if let Some(n) = rf_len {
                #[cfg(feature = "rmk")]
                {
                    Some(&rf_cmd[..n])
                }
                #[cfg(not(feature = "rmk"))]
                {
                    let _ = n;
                    None
                }
            } else if exec_usb {
                Some(&line[..len])
            } else {
                None
            };
            if let Some(bytes) = cmd_bytes {
                if let Ok(s) = core::str::from_utf8(bytes) {
                    crate::xip::cold(run_command(s, app)).await;
                }
                if rf_len.is_some() {
                    #[cfg(feature = "rmk")]
                    rf_finish_capture();
                } else {
                    len = 0;
                }
            }
        }
    };

    join(output, input).await;
}
