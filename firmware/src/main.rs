//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), diagnostic build for milestones M2 and M1b on the
//! NationalChip Sagitta:
//! - a HID boot keyboard fed by a GPIO-polled matrix scan in both diode directions (M2);
//! - a CDC-ACM console for register dumps, the mask-ROM read, soft reset and the switch to 160 MHz + high speed (M1b).
//!
//! Everything runs in one busy-polling loop without interrupts. Each USB "session" lasts until the console asks for a
//! change; the main loop then disconnects, acts, and starts a new session (or resets the chip).

#![no_std]
#![no_main]

mod rt;
#[macro_use]
mod console;
mod clock;
mod keymap;
mod matrix;
mod soc;
mod usb;

use core::fmt::Write;
use core::future::poll_fn;
use core::sync::atomic::Ordering;
use core::task::Poll;

use embassy_futures::block_on;
use embassy_futures::join::join5;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::class::hid::{self, HidProtocolMode, HidWriter, ReportId};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Config as UsbConfig};
use embassy_usb_synopsys_otg::otg_v1::Otg;
use embassy_usb_synopsys_otg::{Config as OtgConfig, Driver as OtgDriver, OtgInstance, PhyType, StateStorage};
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

use console::{Line, Request};

/// Endpoint numbers 0–15: the core's OUT endpoints have high numbers (see `usb::endpoint_candidates`).
pub const USB_ENDPOINTS: usize = 16;
/// One driver state per USB session: the full-speed session at boot and the high-speed one after the clock switch.
static OTG_STATES: [StateStorage<USB_ENDPOINTS>; 2] = [StateStorage::new(), StateStorage::new()];

/// Accepts both HID protocols (the 8-byte report is the boot format) and ignores the LED output report.
struct KeyboardRequests {
    protocol: HidProtocolMode,
}

impl hid::RequestHandler for KeyboardRequests {
    fn set_report(&mut self, _id: ReportId, _data: &[u8]) -> OutResponse {
        OutResponse::Accepted
    }

    fn get_protocol(&self) -> HidProtocolMode {
        self.protocol
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        self.protocol = protocol;
        OutResponse::Accepted
    }
}

fn log_key_event(e: &matrix::Event) {
    if !console::LOG_KEYS.load(Ordering::Relaxed) {
        return;
    }
    let mut l = Line::new();
    let _ = write!(l, "key ({},{}) {}", e.row, e.col, if e.down { "down" } else { "up" });
    if e.down {
        let _ = write!(
            l,
            " [{}{}]",
            if e.seen_by & 1 != 0 { "rows-drive " } else { "" },
            if e.seen_by & 2 != 0 { "cols-drive" } else { "" }
        );
    }
    console::log_line(&l);
}

/// Run one USB session until the console requests something.
fn run_session(state: &'static StateStorage<USB_ENDPOINTS>, high_speed: bool) -> Request {
    soc::usb_prelude();

    // SAFETY: the DWC2 register block of this SoC.
    let regs = unsafe { Otg::from_ptr(soc::USB_OTG as *mut ()) };
    let instance = OtgInstance {
        regs,
        state: state.as_state(),
        fifo_depth_words: soc::usb_fifo_words(),
        phy_type: PhyType::InternalHighSpeed,
        extra_rx_fifo_words: 30,
        calculate_trdt_fn: usb::trdt,
    };
    let mut ep_out_buffer = [0u8; 1024];
    let driver = usb::Driver::new(OtgDriver::new(&mut ep_out_buffer, instance, OtgConfig::default()), regs, high_speed);

    let mut config = UsbConfig::new(0x1209, 0x0001);
    config.manufacturer = Some("ctrl87 open firmware");
    config.product = Some("CTRL87 M2 diag (test)");
    config.serial_number = Some("M2");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 512];
    let mut bos_descriptor = [0u8; 256];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut hid_state = hid::State::new();
    let mut cdc_state = cdc_acm::State::new();
    let mut hid_requests = KeyboardRequests { protocol: HidProtocolMode::Report };
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    let hid_config = hid::Config {
        report_descriptor: KeyboardReport::desc(),
        request_handler: Some(&mut hid_requests),
        poll_ms: 1,
        max_packet_size: 8,
        hid_subclass: hid::HidSubclass::Boot,
        hid_boot_protocol: hid::HidBootProtocol::Keyboard,
    };
    let mut keyboard = HidWriter::<_, 8>::new(&mut builder, &mut hid_state, hid_config);
    let cdc = CdcAcmClass::new(&mut builder, &mut cdc_state, if high_speed { 512 } else { 64 });
    let (mut tx, mut rx) = cdc.split();
    let mut device = builder.build();

    // No interrupts are enabled: call the driver's interrupt handler on every pass of the polling loop.
    let irq_poll = poll_fn(|cx| {
        // SAFETY: the only caller; the driver expects this to run whenever the core may have pending interrupts.
        unsafe { embassy_usb_synopsys_otg::on_interrupt(regs, &state.as_state()) };
        cx.waker().wake_by_ref();
        Poll::<()>::Pending
    });

    let console_out = async {
        let mut pkt = [0u8; 64];
        // The host ends a bulk transfer only on a short packet: after a full one, send a zero-length packet once idle.
        let mut need_zlp = false;
        let mut last_status = rt::mtime();
        let mut status_lines = 0;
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
            let n = if settled { console::pop(&mut pkt) } else { 0 };
            if n == 0 {
                // Until the first console input arrives, report the OUT endpoint registers every 5 s (at most 6 times).
                if status_lines < 6
                    && usb::RX_PACKETS.load(Ordering::Relaxed) == 0
                    && rt::mtime().wrapping_sub(last_status) > rt::mtime_hz() as u64 * 5
                {
                    last_status = rt::mtime();
                    status_lines += 1;
                    let mut l = Line::new();
                    let _ = write!(
                        l,
                        "no input yet: gintsts {:#x} ghwcfg1 {:#x} daintmsk {:#x}",
                        soc::read(soc::USB_OTG + 0x14),
                        soc::read(soc::USB_OTG + 0x44),
                        soc::read(soc::USB_OTG + 0x81C)
                    );
                    for ep in [1, 7] {
                        let b = soc::USB_OTG + 0xB00 + 0x20 * ep;
                        let _ = write!(l, "; ep{ep} ctl {:#x} int {:#x} tsiz {:#x}", soc::read(b), soc::read(b + 8), soc::read(b + 0x10));
                    }
                    console::log_line(&l);
                }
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

    let console_in = async {
        let mut pkt = [0u8; 512];
        let mut line = [0u8; 80];
        let mut len = 0;
        loop {
            rx.wait_connection().await;
            let Ok(n) = rx.read_packet(&mut pkt).await else { continue };
            for &b in &pkt[..n] {
                match b {
                    b'\r' | b'\n' => {
                        console::out(b"\r\n").await;
                        if let Ok(s) = core::str::from_utf8(&line[..len]) {
                            console::run_command(s).await;
                        }
                        len = 0;
                    }
                    0x08 | 0x7F if len > 0 => {
                        len -= 1;
                        console::out(b"\x08 \x08").await;
                    }
                    0x20..=0x7E if len < line.len() => {
                        line[len] = b;
                        len += 1;
                        console::out(&[b]).await;
                    }
                    _ => {}
                }
            }
        }
    };

    let scan = async {
        keyboard.ready().await;
        let mut last_tick = rt::mtime();
        let mut last_report = [0u8; 8];
        let mut suspicious = false;
        loop {
            if rt::mtime().wrapping_sub(last_tick) < (rt::mtime_hz() / 1000) as u64 {
                yield_now().await;
                continue;
            }
            last_tick = rt::mtime();
            let Some(down) = matrix::scan(|e| log_key_event(&e)) else {
                yield_now().await;
                continue;
            };
            if down > matrix::MAX_PLAUSIBLE_KEYS && !suspicious {
                suspicious = true;
                console::log(b"too many keys down at once: HID reports paused until all are released\r\n");
            } else if down == 0 {
                suspicious = false;
            }
            let report = if suspicious || !console::HID_ON.load(Ordering::Relaxed) {
                [0u8; 8]
            } else {
                keymap::report(&matrix::state())
            };
            if report != last_report {
                last_report = report;
                let _ = keyboard.write(&report).await;
            }
        }
    };

    let session = join5(device.run(), console_out, console_in, scan, irq_poll);
    let wait_request = poll_fn(|cx| match console::request() {
        Request::None => {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
        r => Poll::Ready(r),
    });
    match block_on(select(session, wait_request)) {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    soc::safe_pins();
    let mut l = Line::new();
    let _ = write!(l, "{}: ", console::VERSION);
    matrix::init(&mut l);
    console::log_line(&l);

    let mut session = 0;
    let mut high_speed = false;
    loop {
        let request = run_session(&OTG_STATES[session], high_speed);
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::HighSpeed if session == 0 => {
                let mut l = Line::new();
                let _ = write!(l, "hs:");
                high_speed = clock::switch_to_160mhz(&mut l).is_ok();
                console::log_line(&l);
                console::mark_high_speed_done();
                session = 1;
            }
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            _ => {}
        }
    }
}
