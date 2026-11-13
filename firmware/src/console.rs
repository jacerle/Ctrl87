//! A text console on the CDC-ACM interface: a ring buffer that every part of the firmware can log into, and the
//! command interpreter. Commands that change state are spelled out in full (`reboot`, `loader`, `hs`), so that a
//! modem prober sending `AT` commands cannot trigger them.

use core::cell::RefCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use critical_section::Mutex;
use embassy_futures::yield_now;

use crate::{matrix, rt, soc};

pub const VERSION: &str = "M2 diag 0.4";

/// A formatted line on the stack; output beyond its capacity is cut off.
pub struct Line {
    buf: [u8; 200],
    len: usize,
}

impl Line {
    pub const fn new() -> Self {
        Self { buf: [0; 200], len: 0 }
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

struct Ring {
    buf: [u8; 8192],
    head: usize,
    len: usize,
    dropped: u32,
}

static RING: Mutex<RefCell<Ring>> = Mutex::new(RefCell::new(Ring { buf: [0; 8192], head: 0, len: 0, dropped: 0 }));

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

macro_rules! outln {
    ($($arg:tt)*) => {{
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
    HighSpeed = 1,
    Reboot = 2,
    Loader = 3,
}

static REQUEST: AtomicU8 = AtomicU8::new(Request::None as u8);
pub static LOG_KEYS: AtomicBool = AtomicBool::new(true);
pub static HID_ON: AtomicBool = AtomicBool::new(true);
static HIGH_SPEED_DONE: AtomicBool = AtomicBool::new(false);

pub fn request() -> Request {
    match REQUEST.load(Ordering::SeqCst) {
        1 => Request::HighSpeed,
        2 => Request::Reboot,
        3 => Request::Loader,
        _ => Request::None,
    }
}

pub fn clear_request() {
    REQUEST.store(Request::None as u8, Ordering::SeqCst);
}

pub fn mark_high_speed_done() {
    HIGH_SPEED_DONE.store(true, Ordering::SeqCst);
}

/// Let the CDC writer send what is queued (up to about 1 s), then ask the main loop to end the session.
async fn finish_and_request(r: Request) {
    let start = rt::mcycle();
    while pending() > 0 && rt::mcycle().wrapping_sub(start) < rt::sysclk_hz() {
        yield_now().await;
    }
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

async fn hexdump(addr: usize, len: usize) {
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

async fn cmd_info() {
    use soc::{AON_BASE, CLOCK_BASE, SYS_BASE, USB_OTG, read};
    let (dt, dc) = rt::calibrate_mtime();
    outln!(
        "{VERSION}; sysclk {} Hz; mtime {dt} per {dc} cycles -> {} Hz; {} OUT packets",
        rt::sysclk_hz(),
        rt::mtime_hz(),
        crate::usb::RX_PACKETS.load(Ordering::Relaxed)
    );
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

async fn cmd_scan() {
    let (cal, downs, scans, state) = critical_section::with(|cs| {
        let m = matrix::MATRIX.borrow_ref(cs);
        (m.cal, m.downs, m.scans, m.state)
    });
    match cal {
        Some(c) => outln!(
            "pull mode {}, idle {}, idle masks {:#08x} {:#08x} {:#08x}",
            if c.pull == soc::Pull::Mode3 { 3 } else { 4 },
            if c.idle_high { "high" } else { "low" },
            c.idle[0],
            c.idle[1],
            c.idle[2]
        ),
        None => outln!("matrix not calibrated"),
    }
    outln!("{scans} scans; key downs seen: rows driving {}, columns driving {}", downs[0], downs[1]);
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

async fn cmd_help() {
    out(b"commands:\r\n\
  info             clocks, PMU, boot-mode and USB registers; measures mtime\r\n\
  efuse            the 32 eFuse bytes (read only)\r\n\
  peek ADDR [LEN]  hex dump of memory below 0x40000000 (faults show as --------)\r\n\
  reg ADDR         read one 32-bit register at any address\r\n\
  rom              peek 0 10000 (the mask ROM)\r\n\
  scan             matrix calibration, statistics and keys down\r\n\
  log on|off       key event log (default on)\r\n\
  hid on|off       HID reports (default on)\r\n\
  hs               M1b: core voltage, 160 MHz, reconnect at high speed\r\n\
  reboot           soft reset (CSR 0x7e1), boot-mode register unchanged\r\n\
  loader           boot-mode register = 3, then soft reset (hypothesis: ROM USB loader)\r\n")
        .await;
}

pub async fn run_command(line: &str) {
    let mut words = line.split_ascii_whitespace();
    let Some(cmd) = words.next() else { return };
    let a1 = words.next();
    let a2 = words.next();
    match cmd {
        "help" | "?" => cmd_help().await,
        "info" => cmd_info().await,
        "efuse" => cmd_efuse().await,
        "scan" => cmd_scan().await,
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
        "log" | "hid" => {
            let flag = if cmd == "log" { &LOG_KEYS } else { &HID_ON };
            match a1 {
                Some("on") => flag.store(true, Ordering::SeqCst),
                Some("off") => flag.store(false, Ordering::SeqCst),
                _ => {}
            }
            outln!("{cmd} {}", if flag.load(Ordering::SeqCst) { "on" } else { "off" });
        }
        "hs" => {
            if HIGH_SPEED_DONE.load(Ordering::SeqCst) {
                outln!("already switched");
            } else {
                outln!("switching to 160 MHz; USB reconnects (the result is logged here after the reconnect)");
                finish_and_request(Request::HighSpeed).await;
            }
        }
        "reboot" => {
            outln!("rebooting");
            finish_and_request(Request::Reboot).await;
        }
        "loader" => {
            outln!("boot mode 3, rebooting");
            finish_and_request(Request::Loader).await;
        }
        _ => outln!("unknown command (try help)"),
    }
}
