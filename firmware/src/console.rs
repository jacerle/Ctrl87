//! A text console on the CDC-ACM interface: a ring buffer that every part of the firmware can log into, and the
//! command interpreter. Commands that change state are spelled out in full (`reboot`, `loader`), so that a
//! modem prober sending `AT` commands cannot trigger them.

use core::cell::RefCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use critical_section::Mutex;
use embassy_futures::join::join;
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::CdcAcmClass;
use embassy_usb::driver::Driver;

use crate::{kscan, matrix, rt, soc};

/// What a firmware application adds to the console.
#[allow(async_fn_in_trait)]
pub trait App {
    /// False for the RAM probe, which runs from the ROM loader on any Sagitta board (the 2.4 GHz dongle too): the
    /// console then leaves out the commands that touch the SPI flash controller or the key matrix.
    const KEYBOARD_IMAGE: bool = true;

    /// Shown by `info` and at start-up.
    fn version(&self) -> &'static str;

    /// Extra lines for `info`.
    async fn info(&self) {}

    /// Handle an application command; returns false if `cmd` is not one.
    async fn command(&self, _cmd: &str, _arg: Option<&str>) -> bool {
        false
    }

    /// The same with all the words after the command; by default `command` with the first of them.
    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        self.command(cmd, args.split_ascii_whitespace().next()).await
    }

    /// Help lines for the application commands.
    fn help(&self) -> &'static [u8] {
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
}

impl Write for Line {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Ring buffer size: about half of `.lowram` (8 KiB); the RMK build keeps its keymap record buffer in the rest.
const RING_BYTES: usize = 0xF00;

struct Ring {
    buf: [u8; RING_BYTES],
    head: usize,
    len: usize,
    dropped: u32,
}

// In the SRAM the bootloader leaves behind (link.x), so that it does not take space from the stack.
#[unsafe(link_section = ".lowram")]
static RING: Mutex<RefCell<Ring>> =
    Mutex::new(RefCell::new(Ring { buf: [0; RING_BYTES], head: 0, len: 0, dropped: 0 }));

/// Append as much as fits; returns the number of bytes taken.
fn push_some(data: &[u8]) -> usize {
    critical_section::with(|cs| {
        let mut r = RING.borrow_ref_mut(cs);
        let cap = r.buf.len();
        let n = data.len().min(cap - r.len);
        for &b in &data[..n] {
            let i = (r.head + r.len) % cap;
            r.buf[i] = b;
            r.len += 1;
        }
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
            r.head = (r.head + 1) % cap;
            r.len -= 1;
        }
        n
    })
}

pub fn pending() -> usize {
    critical_section::with(|cs| RING.borrow_ref(cs).len)
}

/// Log without waiting: what does not fit is dropped (and counted).
pub fn log(data: &[u8]) {
    let n = push_some(data);
    if n < data.len() {
        critical_section::with(|cs| RING.borrow_ref_mut(cs).dropped += 1);
    }
}

pub fn log_line(line: &Line) {
    log(line.as_bytes());
    log(b"\r\n");
}

/// Write everything, waiting for the CDC writer to make room.
pub async fn out(data: &[u8]) {
    let mut rest = data;
    while !rest.is_empty() {
        let n = push_some(rest);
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
}

static REQUEST: AtomicU8 = AtomicU8::new(Request::None as u8);
/// Key event log. Off by default: anyone who can open the console could read what is typed.
pub static LOG_KEYS: AtomicBool = AtomicBool::new(false);
/// Passes through the polling loop; the applications' scan tasks count them (every pass polls every task once).
pub static LOOPS: AtomicU32 = AtomicU32::new(0);

pub fn request() -> Request {
    match REQUEST.load(Ordering::SeqCst) {
        2 => Request::Reboot,
        3 => Request::Loader,
        _ => Request::None,
    }
}

pub fn clear_request() {
    REQUEST.store(Request::None as u8, Ordering::SeqCst);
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
    drain().await;
    let start = rt::mcycle();
    while rt::mcycle().wrapping_sub(start) < rt::sysclk_hz() / 20 {
        yield_now().await;
    }
    REQUEST.store(r as u8, Ordering::SeqCst);
}

fn parse_num(s: &str) -> Option<usize> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        usize::from_str_radix(h, 16).ok()
    } else {
        usize::from_str_radix(s, 16).ok()
    }
}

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
    use soc::{AON_BASE, CLOCK_BASE, SYS_BASE, USB_OTG, read};
    let (dt, dc) = rt::calibrate_mtime();
    outln!(
        "{}; sysclk {} Hz; mtime {dt} per {dc} cycles -> {} Hz; {} OUT packets",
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

/// `scan [gpio|hw [vendor|up|none] [SECONDS]|latency [TICKS|off]]`: the scan mode (RAM only; after a reset M3 asks for
/// hw, RMK stays on GPIO), its counters and the keys down; or the `kscan` latency probe.
async fn cmd_scan(args: [Option<&str>; 3]) {
    const USAGE: &str =
        "usage: scan [gpio|hw [vendor|up|none] [SECONDS (1-3600): then back to gpio]|latency [TICKS (1-80000000)|off]]";
    match args[0] {
        None => {}
        Some("gpio") if args[1].is_none() => {
            kscan::set_probe(None);
            matrix::request_mode(None, None);
        }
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
            kscan::set_probe(None);
            matrix::request_mode(Some(pads), seconds);
        }
        Some("latency") if args[2].is_none() => {
            match args[1] {
                None => {}
                Some("off") => return latency_probe(None),
                Some(n) => match n.parse::<u32>() {
                    Ok(t @ 1..=80_000_000) => {
                        latency_probe(Some(t));
                        return outln!(
                            "kscan latency probe with +0x38 = {t}: starts once no key is down (the block restarts); \
                             `scan latency` shows it, `scan latency off` ends it"
                        );
                    }
                    _ => return outln!("{USAGE}"),
                },
            }
            let mut l = Line::new();
            kscan::describe_probe(&mut l);
            return out_line(&l).await;
        }
        _ => return outln!("{USAGE}"),
    }
    let (idle, scans, quick, presses, state, hw, fixes, until) = critical_section::with(|cs| {
        let m = matrix::MATRIX.borrow_ref(cs);
        (m.idle_rows, m.scans, m.quick, m.presses, m.state, m.hw, m.resync_fixes, m.hw_until)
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
        outln!("a test: back to gpio in {} s", (t.wrapping_sub(matrix::now_us()) as i32).max(0) / 1_000_000);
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
            "kscan: {} events ({} bad bytes), DMA reports {} full {} partial, row-word reports {} ({} keys corrected), \
             other status {} (bits {:#x}); rows {:08x} {:08x} {:08x} {:08x} {:08x} {:08x} {:08x}",
            k.events,
            k.bad,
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

/// Start (`Some(+0x38)`) or end (`None`: its results go to the log) the `kscan` latency probe. The block restarts once
/// no key is down, with the pads it has (the vendor's if it was off) and, after the probe, fw 1.13's `+0x38`.
pub fn latency_probe(filter: Option<u32>) {
    if filter.is_none() {
        let mut l = Line::new();
        kscan::describe_probe(&mut l);
        log_line(&l);
    }
    kscan::set_probe(filter);
    if filter.is_some() || kscan::is_on() {
        let pads = if kscan::is_on() { kscan::pads() } else { kscan::Pads::Vendor };
        matrix::request_mode(Some(pads), None);
    }
}

async fn cmd_help<A: App>(app: &A) {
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
                   after a reset M3 asks for hw, RMK scans by gpio; matrix statistics and keys down\r\n\
  scan latency [TICKS|off] a test: restart the kscan block with +0x38 = TICKS (fw 1.13: 80000) and measure when\r\n\
                   event bytes land, are reported, and when the row words changed (no idle sleep meanwhile);\r\n\
                   without an argument the results; off: results to the log, +0x38 back to 80000\r\n\
  log on|off       key event log (default off)\r\n")
            .await;
    }
    out(app.help()).await;
    out(b"\
  crash [clear]    the crash record: how the previous run ended, the latest automatic restart (trap, panic, or no\r\n\
                   recorded end: the watchdog), the alert (clear: dismiss it), the watchdog's state\r\n\
  crash test trap|panic|hang  crash on purpose (hang: interrupts off for ever; only with the watchdog running)\r\n\
  reboot           soft reset (CSR 0x7e1), boot-mode register unchanged\r\n\
  loader           boot-mode register = 3, then soft reset: the ROM USB loader\r\n")
        .await;
}

/// `crash [clear | test trap|panic|hang]`: the crash record (`crash.rs`) and the watchdog (`wdt.rs`).
async fn cmd_crash(a1: Option<&str>, a2: Option<&str>) {
    use crate::{crash, wdt};
    match (a1, a2) {
        (None, None) => {}
        (Some("clear"), None) => {
            let n = crash::dismiss();
            outln!("crash alert dismissed ({n} automatic restart(s))");
        }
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
        _ => return outln!("usage: crash [clear | test trap|panic|hang]"),
    }
    let i = crash::info();
    outln!(
        "crash record: start {}{}, {} automatic restart(s) since it began, alert {}",
        i.boot,
        if i.fresh { " (began at this start: power-on)" } else { "" },
        i.crashes,
        i.alert
    );
    let mut l = Line::new();
    let _ = write!(l, "latest: ");
    crash::describe(&mut l, &i.last);
    out_line(&l).await;
    let a = crash::aon_at_start();
    outln!("this start: AON +04 {:#x} +78 {:#x} +88 {:#x}; up {} ms", a[0], a[1], a[2], crash::uptime_ms());
    let w = wdt::status();
    let [cr, torr, ccvr, stat] = w.regs;
    if w.rate_hz != 0 {
        outln!(
            "watchdog: on, timeout {} ms (top {}, clock {} Hz as measured), {} feeds; CR {cr:#x} TORR {torr:#x} CCVR \
             {ccvr:#x} STAT {stat:#x}",
            w.timeout_ms,
            w.top,
            w.rate_hz,
            w.feeds
        );
    } else {
        outln!("watchdog: off; CR {cr:#x} TORR {torr:#x} CCVR {ccvr:#x} STAT {stat:#x}");
    }
}

pub async fn run_command<A: App>(line: &str, app: &A) {
    let mut words = line.split_ascii_whitespace();
    let Some(cmd) = words.next() else { return };
    let a1 = words.next();
    let a2 = words.next();
    if !A::KEYBOARD_IMAGE && matches!(cmd, "flash" | "xip" | "scan" | "log") {
        outln!("{cmd}: not available in the RAM probe");
        return;
    }
    match cmd {
        "help" | "?" => cmd_help(app).await,
        "info" => cmd_info(app).await,
        "efuse" => cmd_efuse().await,
        "flash" => crate::flash::report().await,
        "xip" => cmd_xip().await,
        "scan" => crate::xip::cold(cmd_scan([a1, a2, words.next()])).await,
        "rom" => hexdump(0, 0x10000).await,
        "peek" => match (a1.and_then(parse_num), a2.map(parse_num).unwrap_or(Some(0x40))) {
            (Some(a), Some(n)) if a < 0x4000_0000 && n <= 0x10_0000 => hexdump(a, n).await,
            _ => outln!("usage: peek ADDR [LEN] (hex, ADDR below 40000000)"),
        },
        "reg" => match a1.and_then(parse_num) {
            Some(a) if a & 3 == 0 => match rt::probe_read(a) {
                Some(v) => outln!("{a:08x}: {v:08x}"),
                None => outln!("{a:08x}: fault"),
            },
            _ => outln!("usage: reg ADDR (hex, word aligned)"),
        },
        "log" => {
            match a1 {
                Some("on") => LOG_KEYS.store(true, Ordering::SeqCst),
                Some("off") => LOG_KEYS.store(false, Ordering::SeqCst),
                _ => {}
            }
            outln!("log {}", if LOG_KEYS.load(Ordering::SeqCst) { "on" } else { "off" });
        }
        "reboot" => {
            outln!("rebooting");
            finish_and_request(Request::Reboot).await;
        }
        "loader" => {
            outln!("boot mode 3, rebooting");
            finish_and_request(Request::Loader).await;
        }
        "crash" => crate::xip::cold(cmd_crash(a1, a2)).await,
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
        loop {
            rx.wait_connection().await;
            let Ok(n) = rx.read_packet(&mut pkt).await else { continue };
            for &b in &pkt[..n] {
                match b {
                    b'\r' | b'\n' => {
                        out(b"\r\n").await;
                        if let Ok(s) = core::str::from_utf8(&line[..len]) {
                            crate::xip::cold(run_command(s, app)).await;
                        }
                        len = 0;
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
    };

    join(output, input).await;
}
