//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), milestone M3 on the NationalChip Sagitta: a wired
//! USB and 2.4 GHz keyboard for daily use.
//! - At start-up: safe pin states, matrix set-up, then 160 MHz and USB high speed (full speed if the switch is refused).
//! - Keys: the vendor's key-scan block `kscan` scans the matrix and wakes the CPU on a change (`scan gpio` goes back to
//!   the millisecond GPIO scan until the next reset); layers 0 and Fn come from the vendor's defaults.
//! - USB: a boot keyboard, an NKRO keyboard with consumer control (media keys), and a CDC-ACM console that keeps the
//!   `loader` command, so the next image can be flashed without `JP1`.
//! - 2.4 GHz (`ctrl87_fw::app::link`, `src/srf.rs`): the SmartRF device role towards the unmodified vendor dongle, with
//!   the pairing record of the vendor firmware and `radio gate on` by default.
//! - Power, battery, lighting, display, crash alert, and tilt live in `ctrl87_fw::app` (`power slow idle` by default).

#![no_std]
#![no_main]

mod keyboard;

use core::cell::{Cell, RefCell};
use core::fmt::Write;
use core::future::poll_fn;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::Poll;

use ctrl87_fw::app::link::{self, RADIO_OUTPUT, SelfTest, Why};
use ctrl87_fw::app::{
    self, SRF_SELFTEST, SUSPENDED, USB_CONFIGURED, USB_LEDS, USB_RESET, WATCHDOG_MS, alert, backlight, battery,
    dotmatrix, power, screen, tilt,
};
use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::keymap::{self, Action};
use ctrl87_fw::{USB_ENDPOINTS, clock, crash, kscan, matrix, outln, rt, soc, usb, wdt, xip};
use embassy_futures::block_on;
use embassy_futures::join::{join, join5};
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::class::hid::{self, HidProtocolMode, HidWriter, ReportId};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Config as UsbConfig, Handler};
use embassy_usb_synopsys_otg::StateStorage;
use keyboard::Keyboard;
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

const VERSION: &str = "M3 0.53";

/// One driver state per USB session: the first one, and a full-speed one if the host turns out to be full speed only.
static OTG_STATES: [StateStorage<USB_ENDPOINTS>; 2] = [StateStorage::new(), StateStorage::new()];

/// The host has put the boot keyboard (interface 0) into boot protocol: a BIOS, which reads only that interface.
static BOOT_PROTOCOL: AtomicBool = AtomicBool::new(false);
/// HID reports on (console `hid`).
static HID_ON: AtomicBool = AtomicBool::new(true);
/// NKRO bitmap instead of the 6-key boot report (console `nkro`).
static NKRO_ON: AtomicBool = AtomicBool::new(true);
/// A key was pressed while the bus was suspended: the device task signals a remote wake-up.
static WAKE_REQUEST: AtomicBool = AtomicBool::new(false);

/// Accepts both protocols on the boot keyboard and records its LED output report (`app::USB_LEDS`).
struct BootKeyboardRequests;

impl hid::RequestHandler for BootKeyboardRequests {
    fn set_report(&mut self, _id: ReportId, data: &[u8]) -> OutResponse {
        if let Some(&leds) = data.first() {
            USB_LEDS.store(leds, Ordering::Relaxed);
        }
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
/// decides whether a key press triggers a remote wake-up. `usb::Bus` updates `USB_RESET` / `SUSPENDED` as well; keeping
/// these updates here too preserves exact timing for M3's session loop.
struct DeviceEvents;

impl Handler for DeviceEvents {
    fn enabled(&mut self, enabled: bool) {
        if !enabled {
            USB_RESET.store(false, Ordering::Relaxed);
            USB_CONFIGURED.store(false, Ordering::Relaxed);
        }
    }

    fn reset(&mut self) {
        BOOT_PROTOCOL.store(false, Ordering::Relaxed);
        SUSPENDED.store(false, Ordering::Relaxed);
        USB_RESET.store(true, Ordering::Relaxed);
        USB_CONFIGURED.store(false, Ordering::Relaxed);
    }

    fn configured(&mut self, configured: bool) {
        USB_CONFIGURED.store(configured, Ordering::Relaxed);
    }

    fn suspended(&mut self, suspended: bool) {
        SUSPENDED.store(suspended, Ordering::Relaxed);
        WAKE_REQUEST.store(false, Ordering::Relaxed);
    }
}

struct M3;

impl App for M3 {
    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        outln!(
            "hid: {} protocol, nkro {}, {}",
            if BOOT_PROTOCOL.load(Ordering::Relaxed) { "boot" } else { "report" },
            if NKRO_ON.load(Ordering::Relaxed) { "on" } else { "off" },
            if SUSPENDED.load(Ordering::Relaxed) { "suspended" } else { "not suspended" }
        );
        xip::cold(link::radio_status()).await;
        xip::cold(power::status()).await;
    }

    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        if app::handle_command(cmd, args).await {
            return true;
        }
        self.command(cmd, args.split_ascii_whitespace().next()).await
    }

    async fn command(&self, cmd: &str, arg: Option<&str>) -> bool {
        let flag = match cmd {
            "hid" => &HID_ON,
            "nkro" => &NKRO_ON,
            _ => return false,
        };
        match arg {
            Some("on") => flag.store(true, Ordering::SeqCst),
            Some("off") => flag.store(false, Ordering::SeqCst),
            _ => {}
        }
        outln!("{cmd} {}", if flag.load(Ordering::SeqCst) { "on" } else { "off" });
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  hid on|off       HID reports (default on)\r\n\
  nkro on|off      NKRO bitmap instead of the 6-key boot report (default on)\r\n"
    }

    fn help_extra(&self) -> &'static [u8] {
        app::HELP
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
    let mut ep_out_buffer = [0u8; 1024];
    let driver = usb::Driver::new(state, &mut ep_out_buffer, high_speed);
    USB_CONFIGURED.store(false, Ordering::Relaxed);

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
    let mut device = builder.build();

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
                let _ = device.remote_wakeup().await;
            }
        }
    };

    let keys = RefCell::new(Keyboard::new());
    let next_scan = Cell::new(0u64);

    let scan = async {
        let period = (rt::mtime_hz() / 1_000_000 * matrix::SCAN_PERIOD_US) as u64;
        let mut last_tick = rt::mtime();
        next_scan.set(last_tick + period);
        let mut radio_report = [0u8; 8];
        let mut radio_consumer = 0u16;
        loop {
            console::LOOPS.fetch_add(1, Ordering::Relaxed);
            app::step_scan_selftest();
            app::step_led_selftest();
            let hw = matrix::hw();
            if !hw && rt::mtime().wrapping_sub(last_tick) < period {
                yield_now().await;
                continue;
            }
            last_tick = rt::mtime();
            next_scan.set(last_tick + period);
            let radio_output = RADIO_OUTPUT.load(Ordering::Relaxed);
            let mut pressed = false;
            let mut request = None;
            let mut kb = keys.borrow_mut();
            matrix::scan(|e| {
                backlight::key_event(&e);
                power::key_event();
                dotmatrix::key_event(&e);
                if backlight::paint_key(&e) {
                    return;
                }
                let a = kb.event(&e);
                if e.down && SUSPENDED.load(Ordering::Relaxed) && !radio_output {
                    WAKE_REQUEST.store(true, Ordering::Relaxed);
                }
                match a {
                    Action::Vendor(f, _) => {
                        match f {
                            keymap::VENDOR_OUTPUT_RADIO if e.down => request = Some(true),
                            keymap::VENDOR_OUTPUT_USB if e.down => request = Some(false),
                            keymap::VENDOR_ALERT_DISMISS => alert::key(e.down),
                            _ => {}
                        }
                        backlight::vendor_key(f, e.down);
                        dotmatrix::vendor_key(f, e.down);
                        tilt::key(f, e.down);
                    }
                    Action::Battery if e.down => screen::gauge(),
                    _ => {}
                }
                pressed |= e.down;
                log_key_event(&e, a);
            });
            if matrix::hw() {
                next_scan.set(match matrix::next_release() {
                    Some(due) => {
                        let us = (due.wrapping_sub(matrix::now_us()) as i32).max(0) as u64;
                        rt::mtime() + us * (rt::mtime_hz() / 1_000_000).max(1) as u64
                    }
                    None if matrix::mode_pending() => last_tick + period,
                    None => u64::MAX,
                });
            }
            let (report, consumer) = if radio_output { (kb.boot_report(), kb.consumer()) } else { ([0; 8], 0) };
            drop(kb);
            link::set_keys_held(report != [0; 8] || consumer != 0);
            let changed = report != radio_report || consumer != radio_consumer;
            if radio_output && SRF_SELFTEST.load(Ordering::Relaxed) == 0 && (pressed || changed) {
                link::wake_and_queue(
                    pressed,
                    (report != radio_report).then_some(report),
                    (consumer != radio_consumer).then_some(consumer),
                );
            }
            radio_report = report;
            radio_consumer = consumer;
            if let Some(radio) = request {
                if let Some(l) = link::switch_output(radio, if radio { Why::Fn4 } else { Why::Fn5 }) {
                    console::log_line(&l);
                }
                screen::output();
            }
            yield_now().await;
        }
    };

    let radio_link = async {
        let mut test = SelfTest::new();
        loop {
            link::poll_step(&mut test);
            yield_now().await;
        }
    };

    let nkro_active = || NKRO_ON.load(Ordering::Relaxed) && !BOOT_PROTOCOL.load(Ordering::Relaxed);
    let hid_on = || HID_ON.load(Ordering::Relaxed) && !RADIO_OUTPUT.load(Ordering::Relaxed);

    let report_inputs = || (keys.borrow().changes(), hid_on(), nkro_active());
    let boot_reports = async {
        loop {
            boot_kbd.ready().await;
            let mut last = [0u8; 8];
            let mut seen = None;
            loop {
                let inputs = report_inputs();
                if seen != Some(inputs) {
                    let (_, hid, nkro) = inputs;
                    let report = if hid && !nkro { keys.borrow().boot_report() } else { [0u8; 8] };
                    if report != last {
                        if boot_kbd.write(&report).await.is_err() {
                            break;
                        }
                        last = report;
                    }
                    seen = Some(inputs);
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
            let mut seen = None;
            loop {
                let inputs = report_inputs();
                if seen != Some(inputs) {
                    let (_, hid, nkro_on) = inputs;
                    let (nkro, consumer) = {
                        let kb = keys.borrow();
                        let nkro = if hid && nkro_on { kb.nkro_report() } else { keyboard::NKRO_EMPTY };
                        let consumer = if hid { kb.consumer_report() } else { [keyboard::CONSUMER_REPORT_ID, 0, 0] };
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
                    seen = Some(inputs);
                }
                yield_now().await;
            }
        }
    };

    let idle = async {
        let mut next_beat = 0u64;
        let mut tilt_test = false;
        loop {
            app::poll_idle(next_scan.get(), u64::MAX, &mut next_beat, &mut tilt_test);
            yield_now().await;
        }
    };

    let keyboard = join(scan, join(radio_link, join(boot_reports, shared_reports)));
    let session = join5(run_device, console::serve(cdc, &M3), keyboard, usb::poll_interrupts(state), idle);
    match block_on(xip::hot(select(session, console::wait_request()))) {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".sram.text.main")]
extern "C" fn main() -> ! {
    crash::start();
    xip::early_start();
    main_xip()
}

/// Everything after the SRAM-only start-up; runs from XIP by default (`link.x`).
#[inline(never)]
fn main_xip() -> ! {
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: ");
    matrix::describe(&mut l);
    console::log_line(&l);
    crash::report(console::log_line);

    soc::usb_clock_reset();
    let mut l = Line::new();
    let _ = write!(l, "160 MHz:");
    let mut high_speed = clock::switch_to_160mhz(&mut l).is_ok();
    if !high_speed {
        let _ = write!(l, "; staying at 24 MHz, USB full speed");
    }
    console::log_line(&l);

    if let Some(l) = link::switch_output(true, Why::Startup) {
        console::log_line(&l);
    }

    let mut l = Line::new();
    let _ = match wdt::start(WATCHDOG_MS) {
        Ok(s) => write!(l, "watchdog: on, timeout {} ms (top {}, clock {} Hz as measured)", s.timeout_ms, s.top, s.rate_hz),
        Err(e) => write!(l, "watchdog: off ({e:?})"),
    };
    console::log_line(&l);

    matrix::request_mode(Some(kscan::Pads::Vendor), None);

    backlight::load();
    tilt::load();
    battery::load();

    let mut session = 0;
    loop {
        let request = run_session(&OTG_STATES[session], high_speed);
        console::clear_request();
        soc::usb_disconnect();
        match request {
            Request::Reboot => soc::system_reset(None),
            Request::Loader => soc::system_reset(Some(3)),
            Request::FullSpeed if session == 0 => {
                console::log(b"full-speed link: reconnecting with full-speed descriptors\r\n");
                usb::FULL_SPEED_LINK.store(false, Ordering::Relaxed);
                high_speed = false;
                session = 1;
            }
            Request::FullSpeed | Request::None => {}
        }
    }
}
