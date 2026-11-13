//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), milestone M3 on the NationalChip Sagitta: a wired
//! USB keyboard for daily use.
//! - At start-up: safe pin states, matrix set-up, then 160 MHz and USB high speed (full speed if the switch is refused).
//! - The matrix is scanned every millisecond (columns drive); layers 0 and Fn come from the vendor's defaults.
//! - USB: a boot keyboard, an NKRO keyboard with consumer control (media keys), and a CDC-ACM console that keeps the
//!   `loader` command, so the next image can be flashed without `JP1`.
//!
//! Everything runs in one busy-polling loop without interrupts. A USB session lasts until the console asks for a reboot
//! into the firmware or the ROM loader.

#![no_std]
#![no_main]

mod rt;
#[macro_use]
mod console;
mod clock;
mod keyboard;
mod keymap;
mod matrix;
mod soc;
mod usb;

use core::cell::RefCell;
use core::fmt::Write;
use core::future::poll_fn;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::Poll;

use embassy_futures::block_on;
use embassy_futures::join::{join, join4};
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::class::hid::{self, HidProtocolMode, HidWriter, ReportId};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Config as UsbConfig, Handler};
use embassy_usb_synopsys_otg::otg_v1::Otg;
use embassy_usb_synopsys_otg::{Config as OtgConfig, Driver as OtgDriver, OtgInstance, PhyType, StateStorage};
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

use console::{Line, Request};
use keyboard::Keyboard;
use keymap::Action;

/// Endpoint numbers 0–15: the core's OUT endpoints have high numbers (see `usb::endpoint_candidates`).
pub const USB_ENDPOINTS: usize = 16;
/// One driver state per USB session: the first one, and a full-speed one if the host turns out to be full speed only.
static OTG_STATES: [StateStorage<USB_ENDPOINTS>; 2] = [StateStorage::new(), StateStorage::new()];

/// The host has put the boot keyboard (interface 0) into boot protocol: a BIOS, which reads only that interface.
pub static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
pub static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// A key was pressed while the bus was suspended: the device task signals a remote wake-up.
static WAKE_REQUEST: AtomicBool = AtomicBool::new(false);

/// Accepts both protocols on the boot keyboard and ignores its LED output report.
struct BootKeyboardRequests;

impl hid::RequestHandler for BootKeyboardRequests {
    fn set_report(&mut self, _id: ReportId, _data: &[u8]) -> OutResponse {
        OutResponse::Accepted
    }

    fn get_protocol(&self) -> HidProtocolMode {
        if BOOT_PROTOCOL.load(Ordering::Relaxed) { HidProtocolMode::Boot } else { HidProtocolMode::Report }
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        BOOT_PROTOCOL.store(protocol == HidProtocolMode::Boot, Ordering::Relaxed);
        OutResponse::Accepted
    }
}

/// Bus events: a bus reset returns the boot keyboard to report protocol (USB HID 1.11, 7.2.6), and the suspend state
/// decides whether a key press triggers a remote wake-up.
struct DeviceEvents;

impl Handler for DeviceEvents {
    fn reset(&mut self) {
        BOOT_PROTOCOL.store(false, Ordering::Relaxed);
        // `embassy-usb` leaves the suspend state on a bus reset without calling `suspended(false)`.
        SUSPENDED.store(false, Ordering::Relaxed);
    }

    fn suspended(&mut self, suspended: bool) {
        SUSPENDED.store(suspended, Ordering::Relaxed);
        WAKE_REQUEST.store(false, Ordering::Relaxed);
    }
}

fn log_key_event(e: &matrix::Event, a: Action) {
    if !console::LOG_KEYS.load(Ordering::Relaxed) {
        return;
    }
    let mut l = Line::new();
    let _ = write!(l, "key ({},{}) {} {:?}", e.row, e.col, if e.down { "down" } else { "up" }, a);
    console::log_line(&l);
}

/// Run one USB session until the console requests a reboot, or until a high-speed session finds itself on a full-speed
/// link.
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
    config.product = Some("CTRL87 M3 (test)");
    config.serial_number = Some("M3");
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    config.supports_remote_wakeup = true;

    let mut config_descriptor = [0u8; 512];
    let mut bos_descriptor = [0u8; 256];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut boot_state = hid::State::new();
    let mut shared_state = hid::State::new();
    let mut cdc_state = cdc_acm::State::new();
    let mut boot_requests = BootKeyboardRequests;
    let mut device_events = DeviceEvents;
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    builder.handler(&mut device_events);
    let boot_config = hid::Config {
        report_descriptor: KeyboardReport::desc(),
        request_handler: Some(&mut boot_requests),
        poll_ms: 1,
        max_packet_size: 8,
        hid_subclass: hid::HidSubclass::Boot,
        hid_boot_protocol: hid::HidBootProtocol::Keyboard,
    };
    let mut boot_kbd = HidWriter::<_, 8>::new(&mut builder, &mut boot_state, boot_config);
    let shared_config = hid::Config {
        report_descriptor: keyboard::SHARED_REPORT_DESCRIPTOR,
        request_handler: None,
        poll_ms: 1,
        max_packet_size: 32,
        hid_subclass: hid::HidSubclass::No,
        hid_boot_protocol: hid::HidBootProtocol::None,
    };
    let mut shared = HidWriter::<_, 32>::new(&mut builder, &mut shared_state, shared_config);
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

    let run_device = async {
        loop {
            device.run_until_suspend().await;
            let wake = poll_fn(|cx| {
                if WAKE_REQUEST.swap(false, Ordering::Relaxed) {
                    Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            });
            if let Either::Second(()) = select(device.wait_resume(), wake).await {
                // Fails if the host has not enabled remote wake-up; the key press is then dropped.
                let _ = device.remote_wakeup().await;
            }
        }
    };

    let console_out = async {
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
            let n = if settled { console::pop(&mut pkt) } else { 0 };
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

    let keys = RefCell::new(Keyboard::new());

    let scan = async {
        let period = (rt::mtime_hz() / 1_000_000 * matrix::SCAN_PERIOD_US) as u64;
        let mut last_tick = rt::mtime();
        loop {
            if rt::mtime().wrapping_sub(last_tick) < period {
                yield_now().await;
                continue;
            }
            last_tick = rt::mtime();
            let mut kb = keys.borrow_mut();
            matrix::scan(|e| {
                let a = kb.event(&e);
                if e.down && SUSPENDED.load(Ordering::Relaxed) {
                    WAKE_REQUEST.store(true, Ordering::Relaxed);
                }
                log_key_event(&e, a);
            });
            drop(kb);
            yield_now().await;
        }
    };

    let nkro_active = || console::NKRO_ON.load(Ordering::Relaxed) && !BOOT_PROTOCOL.load(Ordering::Relaxed);
    let hid_on = || console::HID_ON.load(Ordering::Relaxed);

    // Each interface has its own writer, so that a host that never polls one of them (a BIOS ignores interface 1)
    // does not hold up the other.
    let boot_reports = async {
        loop {
            boot_kbd.ready().await;
            let mut last = [0u8; 8];
            loop {
                let report = if hid_on() && !nkro_active() { keys.borrow().boot_report() } else { [0u8; 8] };
                if report != last {
                    if boot_kbd.write(&report).await.is_err() {
                        break;
                    }
                    last = report;
                }
                yield_now().await;
            }
        }
    };

    let shared_reports = async {
        loop {
            shared.ready().await;
            let mut last_nkro = keyboard::NKRO_EMPTY;
            let mut last_consumer = [keyboard::CONSUMER_REPORT_ID, 0, 0];
            loop {
                let (nkro, consumer) = {
                    let kb = keys.borrow();
                    let nkro = if hid_on() && nkro_active() { kb.nkro_report() } else { keyboard::NKRO_EMPTY };
                    let consumer = if hid_on() { kb.consumer_report() } else { [keyboard::CONSUMER_REPORT_ID, 0, 0] };
                    (nkro, consumer)
                };
                if nkro != last_nkro {
                    if shared.write(&nkro).await.is_err() {
                        break;
                    }
                    last_nkro = nkro;
                }
                if consumer != last_consumer {
                    if shared.write(&consumer).await.is_err() {
                        break;
                    }
                    last_consumer = consumer;
                }
                yield_now().await;
            }
        }
    };

    let console = join(console_out, console_in);
    let keyboard = join(scan, join(boot_reports, shared_reports));
    let session = join4(run_device, console, keyboard, irq_poll);
    let wait_request = poll_fn(|cx| match console::request() {
        Request::None if usb::FULL_SPEED_LINK.load(Ordering::Relaxed) => Poll::Ready(Request::FullSpeed),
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

    // The vendor's early init clears the USB clock register before anything else; the switch refuses to run while a
    // clock it does not handle runs from the PLL.
    soc::usb_clock_reset();
    let mut l = Line::new();
    let _ = write!(l, "160 MHz:");
    let mut high_speed = clock::switch_to_160mhz(&mut l).is_ok();
    if !high_speed {
        let _ = write!(l, "; staying at 24 MHz, USB full speed");
    }
    console::log_line(&l);

    let mut session = 0;
    loop {
        let request = run_session(&OTG_STATES[session], high_speed);
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            // Until the next reset: a later move to a high-speed port does not reset the chip (it runs on battery).
            Request::FullSpeed if session == 0 => {
                console::log(b"full-speed link: reconnecting with full-speed descriptors\r\n");
                high_speed = false;
                session = 1;
            }
            Request::FullSpeed | Request::None => {}
        }
    }
}
