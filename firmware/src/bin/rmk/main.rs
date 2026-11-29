//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), milestone M4: RMK on the NationalChip Sagitta
//! with M3's board support (`ctrl87_fw::app`):
//! - Start-up as in M3: safe pin states, matrix set-up, then 160 MHz and USB high speed (on a full-speed link the
//!   firmware restarts once with full-speed descriptors, as RMK's USB stack is built once), 2.4 GHz SmartRF wireless
//!   (radio + AFH + host battery protocol) when paired, watchdog, hardware `kscan`, stored battery/backlight/display
//!   settings, tilt motor, and idle sleep (`power slow idle`).
//! - The matrix scan and debounce feed RMK's keyboard as key events; the default keymap is the vendor's layers 0
//!   and 1 (Fn), with the display/lighting/wireless/tilt/battery keys exposed as Vial `customKeycodes` (`USER00`–
//!   `USER26`). RMK's own storage keeps Vial changes (keymap, macros, combos and the other settings) in flash (`store`);
//!   an unreadable storage is kept, not erased: the defaults run until `keymap reset`.
//! - USB: RMK's interfaces (boot keyboard, media/system, Vial) and our CDC-ACM console, which keeps the `loader`
//!   command, so the next image can be flashed without `JP1`.
//!
//! Everything runs in one busy-polling loop without interrupts, like M3.

#![no_std]
#![no_main]

mod store;

use core::cell::Cell;
use core::fmt::Write;
use core::sync::atomic::{AtomicU8, Ordering};

use ctrl87_fw::app::link::{self, SelfTest, Why};
use ctrl87_fw::app::{
    self, SRF_SELFTEST, USB_CONFIGURED, USB_LEDS, WATCHDOG_MS, alert, backlight, battery, dotmatrix, power, screen,
    tilt,
};
use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::keymap::{self as vendor, Action as VendorAction};
use ctrl87_fw::{USB_ENDPOINTS, clock, crash, kscan, matrix, outln, rt, soc, srf, usb, wdt, xip};
use embassy_futures::block_on;
use embassy_futures::join::join5;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb_synopsys_otg::StateStorage;
use rmk::config::{BehaviorConfig, DeviceConfig, PositionalConfig, RmkConfig, StorageConfig, VialConfig};
use rmk::core_traits::Runnable;
use rmk::event::{KeyboardEvent, publish_event_async};
use rmk::heapless::Vec;
use rmk::hid::{Report, USB_LED_STATES};
use rmk::host::HostService;
use rmk::keyboard::Keyboard;
use rmk::types::action::{Action, KeyAction};
use rmk::types::connection::UsbState;
use rmk::types::keycode::{ConsumerKey, HidKeyCode, KeyCode};
use rmk::usb::UsbTransport;
use rmk::{KeymapData, initialize_keymap_and_storage, run_all};
use static_cell::StaticCell;

const VERSION: &str = "M4 0.14 (RMK 0.9)";

/// Row 6 of the matrix has no keys (docs/layout.md).
const ROW: usize = 6;
const COL: usize = matrix::COLS;
const NUM_LAYER: usize = 4;

static OTG_STATE: StateStorage<USB_ENDPOINTS> = StateStorage::new();

const VIAL_KEYBOARD_ID: &[u8] = &[0xA5, 0x4B, 0x8E, 0x30, 0x8E, 0x07, 0x15, 0xBE];
const VIAL_KEYBOARD_DEF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vial.json.xz"));
/// Hold Esc and Enter to unlock Vial's protected functions.
const VIAL_UNLOCK_KEYS: &[(u8, u8)] = &[(0, 0), (3, 13)];

/// Maps Vial custom keycode index `USER00..=USER26` (`vial.json`) to the corresponding vendor function ID (0 = `Batt`).
const USER_VENDOR_FUNCS: [u8; 27] = [
    vendor::VENDOR_OUTPUT_RADIO,   // 0: Output 2.4G
    vendor::VENDOR_OUTPUT_USB,     // 1: Output USB
    0,                             // 2: Battery gauge
    vendor::VENDOR_LIGHT_TOGGLE,   // 3: Backlight toggle / dismiss crash alert
    vendor::VENDOR_LIGHT_MODE,     // 4: Backlight mode
    vendor::VENDOR_LIGHT_COLOUR,   // 5: Backlight colour
    vendor::VENDOR_LIGHT_UP,       // 6: Backlight brighter
    vendor::VENDOR_LIGHT_DOWN,     // 7: Backlight dimmer
    vendor::VENDOR_LIGHT_FASTER,   // 8: Backlight faster
    vendor::VENDOR_LIGHT_SLOWER,   // 9: Backlight slower
    vendor::VENDOR_LOGO_TOGGLE,    // 10: Logo toggle
    vendor::VENDOR_LOGO_MODE,      // 11: Logo mode
    vendor::VENDOR_LOGO_COLOUR,    // 12: Logo colour
    vendor::VENDOR_LOGO_UP,        // 13: Logo brighter
    vendor::VENDOR_LOGO_DOWN,      // 14: Logo dimmer
    vendor::VENDOR_LOGO_FASTER,    // 15: Logo faster
    vendor::VENDOR_LOGO_SLOWER,    // 16: Logo slower
    vendor::VENDOR_DISPLAY_TOGGLE, // 17: Display toggle
    vendor::VENDOR_DISPLAY_MODE,   // 18: Display mode
    vendor::VENDOR_DISPLAY_COLOUR, // 19: Display colour
    vendor::VENDOR_DISPLAY_UP,     // 20: Display brighter
    vendor::VENDOR_DISPLAY_DOWN,   // 21: Display dimmer
    vendor::VENDOR_DISPLAY_FASTER, // 22: Display faster
    vendor::VENDOR_DISPLAY_SLOWER, // 23: Display slower
    vendor::VENDOR_DISPLAY_LABELS, // 24: Display key labels
    vendor::VENDOR_TILT_UP,        // 25: Tilt up
    vendor::VENDOR_TILT_DOWN,      // 26: Tilt down
];

/// Output switch requested by a custom key (`0` = none, `1` = USB, `2` = radio).
static PENDING_OUTPUT: AtomicU8 = AtomicU8::new(0);

/// Called from RMK's `Keyboard::process_user` (firmware/patches/rmk-0.9.0.patch) on `Action::User(id)`.
#[unsafe(no_mangle)]
fn ctrl87_rmk_user_key(id: u8, pressed: bool) {
    let Some(&f) = USER_VENDOR_FUNCS.get(id as usize) else {
        return;
    };
    match id {
        0 if pressed => PENDING_OUTPUT.store(2, Ordering::Relaxed),
        1 if pressed => PENDING_OUTPUT.store(1, Ordering::Relaxed),
        2 if pressed => screen::gauge(),
        3 => {
            alert::key(pressed);
            backlight::vendor_key(f, pressed);
        }
        4..=16 => backlight::vendor_key(f, pressed),
        17..=24 => dotmatrix::vendor_key(f, pressed),
        25..=26 => tilt::key(f, pressed),
        _ => {}
    }
}

struct M4;

impl App for M4 {
    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        let state = rmk::state::current_usb_state();
        outln!(
            "usb state: {:?}{}",
            state,
            if state == UsbState::Suspended { " (suspended)" } else { "" }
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
        match (cmd, arg) {
            ("keymap", None) => xip::cold(keymap_status()).await,
            ("keymap", Some("reset")) => xip::cold(keymap_reset()).await,
            _ => return false,
        }
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  keymap           the storage partition, flash writes since start-up, the keymap's CRC\r\n\
  keymap reset     erase the storage (keymap and Vial settings), then soft reset: the defaults\r\n"
    }

    fn help_extra(&self) -> &'static [u8] {
        app::HELP
    }
}

async fn keymap_status() {
    let s = store::status();
    match s.partition {
        Some((start, end)) => outln!("storage partition {start:#x}..{end:#x} (RMK storage)"),
        None => outln!("storage partition: none (unknown boot bank), changes are not saved"),
    }
    if s.unreadable {
        outln!("storage UNREADABLE at start-up: kept as it is, defaults in use, changes not saved (`keymap reset`)");
    }
    outln!(
        "start-up: {} sectors erased, {} writes, {} reads in {} ms",
        s.startup_erases,
        s.startup_writes,
        s.startup_reads,
        s.startup_ms
    );
    outln!(
        "since then: {} sectors erased, {} writes, {} reads",
        s.erases - s.startup_erases,
        s.writes - s.startup_writes,
        s.reads - s.startup_reads
    );
    match s.last_error {
        Some(e) => outln!("{} flash errors; last: {e}", s.errors),
        None => outln!("no flash error"),
    }
    outln!("keymap crc {:08x} at start-up", s.keymap_crc);
}

/// Erase the storage partition from here, then reboot. `store::erase_all` first stops the storage task's own flash
/// writes (it may be in the middle of an operation), so nothing is written into the erased partition before the reboot.
async fn keymap_reset() {
    match store::erase_all() {
        Ok(()) => {
            outln!("storage erased, rebooting");
            console::finish_and_request(Request::Reboot).await;
        }
        Err(e) => outln!("erase failed: {e}; storage writes stay off until a restart"),
    }
}

/// The vendor's action as an RMK key action. The battery gauge and all M3 lighting/display/wireless/tilt keys map to
/// RMK `User(id)` actions configurable via Vial `customKeycodes`. The vendor's Fn+F6, consumer usage 0x183 (AL Consumer
/// Control Configuration), needs `ConsumerKey::AlConsumerControlConfig` from firmware/patches/rmk-types-0.4.0.patch.
fn key_action(a: VendorAction) -> KeyAction {
    match a {
        VendorAction::None => KeyAction::No,
        VendorAction::Key(usage) => KeyAction::Single(Action::Key(KeyCode::Hid(HidKeyCode::from(usage)))),
        VendorAction::Consumer(usage) => match ConsumerKey::from(usage) {
            ConsumerKey::No => KeyAction::No,
            key => KeyAction::Single(Action::Key(KeyCode::Consumer(key))),
        },
        VendorAction::Fn => KeyAction::Single(Action::LayerOn(1)),
        VendorAction::Battery => KeyAction::Single(Action::User(2)),
        VendorAction::Vendor(f, _) => match USER_VENDOR_FUNCS.iter().position(|&v| v == f && v != 0) {
            Some(id) => KeyAction::Single(Action::User(id as u8)),
            None => KeyAction::No,
        },
    }
}

/// Fill in the default keymap in place (a keymap is about 2.7 KB, and the stack is short).
fn default_keymap(layers: &mut store::Layers) {
    for (layer, vendor_layer) in layers.iter_mut().zip(vendor::LAYERS) {
        for (row, vendor_row) in layer.iter_mut().zip(vendor_layer) {
            for (key, action) in row.iter_mut().zip(vendor_row) {
                *key = key_action(action);
            }
        }
    }
    // Layers 2 and 3 are free for the user.
    for key in layers[2..].iter_mut().flatten().flatten() {
        *key = KeyAction::Transparent;
    }
}

/// M3's scan (GPIO or hardware `kscan`) and debounce as an RMK input device.
struct Scanner<'a> {
    next_scan: &'a Cell<u64>,
}

impl Runnable for Scanner<'_> {
    async fn run(&mut self) -> ! {
        let mut events: Vec<KeyboardEvent, 128> = Vec::new();
        let mut sent_state = [0u16; ROW];
        let period = rt::ticks_per_us() * matrix::SCAN_PERIOD_US as u64;
        let mut last_tick = rt::mtime();
        self.next_scan.set(last_tick + period);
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
            self.next_scan.set(last_tick + period);
            let radio_output = link::radio_output();
            let mut overflowed = false;
            matrix::scan(|e| {
                backlight::key_event(&e);
                power::key_event();
                dotmatrix::key_event(&e);
                if backlight::paint_key(&e) {
                    return;
                }
                if e.down && radio_output && SRF_SELFTEST.load(Ordering::Relaxed) == 0 {
                    link::wake();
                }
                if console::LOG_KEYS.load(Ordering::Relaxed) {
                    let mut l = Line::new();
                    let _ = write!(l, "key ({},{}) {}", e.row, e.col, if e.down { "down" } else { "up" });
                    console::log_line(&l);
                }
                if (e.row as usize) < ROW {
                    if events.push(KeyboardEvent::key(e.row, e.col, e.down)).is_ok() {
                        let bit = 1u16 << e.col;
                        if e.down {
                            sent_state[e.row as usize] |= bit;
                        } else {
                            sent_state[e.row as usize] &= !bit;
                        }
                    } else {
                        overflowed = true;
                    }
                }
            });
            if matrix::hw() {
                self.next_scan.set(match matrix::next_release() {
                    Some(due) => {
                        let us = due.saturating_sub(matrix::now_us());
                        rt::mtime() + us * rt::ticks_per_us()
                    }
                    None if matrix::mode_pending() => last_tick + period,
                    None => u64::MAX,
                });
            }
            for e in events.drain(..) {
                publish_event_async(e).await;
            }
            if overflowed {
                let actual = matrix::state();
                let painting = backlight::painting();
                for r in 0..ROW {
                    let mut diff = sent_state[r] ^ actual[r];
                    while diff != 0 {
                        let c = diff.trailing_zeros() as usize;
                        let bit = 1u16 << c;
                        diff &= diff - 1;
                        let down = actual[r] & bit != 0;
                        if down && painting {
                            continue;
                        }
                        if down {
                            sent_state[r] |= bit;
                        } else {
                            sent_state[r] &= !bit;
                        }
                        publish_event_async(KeyboardEvent::key(r as u8, c as u8, down)).await;
                    }
                }
            }
            yield_now().await;
        }
    }
}

async fn run(high_speed: bool) -> Request {
    static RMK_CONFIG: StaticCell<RmkConfig<'static>> = StaticCell::new();
    let rmk_config = RMK_CONFIG.init(RmkConfig {
        device_config: DeviceConfig {
            vid: 0x1209,
            pid: 0x0001,
            manufacturer: "ctrl87 open firmware",
            product_name: "CTRL87 RMK (test)",
            ..Default::default()
        },
        vial_config: VialConfig::new(VIAL_KEYBOARD_ID, VIAL_KEYBOARD_DEF, VIAL_UNLOCK_KEYS),
        // The whole partition (flash::PARTITION_SIZE): start address 0 means "the last num_sectors sectors".
        storage_config: StorageConfig { start_addr: 0, num_sectors: 8, clear_storage: false, clear_layout: false },
    });

    // The defaults for a new storage: the vendor keymap.
    let mut layers = [[[KeyAction::No; COL]; ROW]; NUM_LAYER];
    default_keymap(&mut layers);

    let mut keymap_data = KeymapData::new(layers);
    let mut behavior_config = BehaviorConfig::default();
    let positional_config = PositionalConfig::default();
    let start = rt::mtime();
    let (keymap, mut storage) = initialize_keymap_and_storage(
        &mut keymap_data,
        store::Partition::new(),
        &rmk_config.storage_config,
        &mut behavior_config,
        &positional_config,
    )
    .await;
    store::startup_done(
        &keymap,
        storage.unreadable(),
        (rt::mtime().wrapping_sub(start) / (rt::mtime_hz() / 1000) as u64) as u32,
    );
    let s = store::status();
    let mut l = Line::new();
    let _ = write!(
        l,
        "storage: {} sectors erased, {} writes, {} reads, {} errors in {} ms; keymap crc {:08x}{}",
        s.startup_erases,
        s.startup_writes,
        s.startup_reads,
        s.errors,
        s.startup_ms,
        s.keymap_crc,
        if s.unreadable { "; UNREADABLE, kept: defaults in use, changes not saved" } else { "" }
    );
    console::log_line(&l);

    // Start the watchdog only after storage setup so a first-boot 8-sector erase never times out.
    let mut l = Line::new();
    let _ = match wdt::start(WATCHDOG_MS) {
        Ok(s) => write!(l, "watchdog: on, timeout {} ms (top {}, clock {} Hz as measured)", s.timeout_ms, s.top, s.rate_hz),
        Err(e) => write!(l, "watchdog: off ({e:?})"),
    };
    console::log_line(&l);

    rmk::channel::set_ext_output(link::radio_output());

    static EP_OUT_BUFFER: StaticCell<[u8; 1024]> = StaticCell::new();
    let driver = usb::Driver::new(&OTG_STATE, EP_OUT_BUFFER.init([0; 1024]), high_speed);
    let mut builder = UsbTransport::builder(driver, rmk_config.device_config);
    static CDC_STATE: StaticCell<cdc_acm::State> = StaticCell::new();
    let cdc = CdcAcmClass::new(builder.usb_builder(), CDC_STATE.init(cdc_acm::State::new()), if high_speed { 512 } else { 64 });
    let host_service = HostService::new(&keymap, rmk_config);
    let mut usb_transport = builder.build().with_host_service(&host_service);

    let next_scan = Cell::new(0u64);
    let mut scanner = Scanner { next_scan: &next_scan };
    let mut keyboard = Keyboard::new(&keymap);
    let mut storage = store::Task(&mut storage);

    let radio_link = async {
        let mut test = SelfTest::new();
        let mut prev_output = link::radio_output();
        let mut last_kbd = [0u8; 8];
        let mut last_consumer = 0u16;
        loop {
            match PENDING_OUTPUT.swap(0, Ordering::Relaxed) {
                2 => {
                    if let Some(l) = link::switch_output(true, Why::Fn4) {
                        console::log_line(&l);
                    }
                    screen::output();
                }
                1 => {
                    if let Some(l) = link::switch_output(false, Why::Fn5) {
                        console::log_line(&l);
                    }
                    screen::output();
                }
                _ => {}
            }
            link::poll_step(&mut test);
            let cur_output = link::radio_output();
            if cur_output != prev_output {
                rmk::channel::set_ext_output(cur_output);
                if !cur_output {
                    last_kbd = [0; 8];
                    last_consumer = 0;
                    link::set_keys_held(false);
                }
                prev_output = cur_output;
            }
            while let Ok(report) = rmk::channel::EXT_REPORT_CHANNEL.try_receive() {
                if !cur_output || SRF_SELFTEST.load(Ordering::Relaxed) != 0 {
                    continue;
                }
                // Only changes are queued: the link keeps the newest keyboard and consumer state queued until the
                // dongle answers it, even when full (`srf::Device::queue`), so a state skipped here is never lost.
                match report {
                    Report::KeyboardReport(r) => {
                        let mut buf = [r.modifier, 0, 0, 0, 0, 0, 0, 0];
                        buf[2..8].copy_from_slice(&r.keycodes);
                        if buf != last_kbd {
                            last_kbd = buf;
                            link::queue_report(srf::Report::Keyboard(buf));
                        }
                    }
                    Report::MediaKeyboardReport(r) => {
                        if r.usage_id != last_consumer {
                            last_consumer = r.usage_id;
                            link::queue_report(srf::Report::Consumer(r.usage_id));
                        }
                    }
                    _ => {}
                }
                link::set_keys_held(last_kbd != [0; 8] || last_consumer != 0);
            }
            yield_now().await;
        }
    };

    let idle = async {
        let mut next_beat = 0u64;
        let mut tilt_test = false;
        loop {
            USB_CONFIGURED.store(rmk::state::current_usb_state() == UsbState::Configured, Ordering::Relaxed);
            USB_LEDS.store(USB_LED_STATES.load(Ordering::Relaxed), Ordering::Relaxed);
            app::poll_idle(next_scan.get(), rt::take_embassy_wake(), &mut next_beat, &mut tilt_test);
            yield_now().await;
        }
    };

    // RMK's tasks (keyboard, USB, Vial, storage) run from XIP, as their join's poll did up to 0.9 by the compiler's
    // choice: inlined into the session's poll, they put about 20 KB more code into SRAM, at the stack's expense.
    let rmk = xip::cold(run_all!(scanner, usb_transport, keyboard, storage));
    let session = join5(rmk, radio_link, console::serve(cdc, &M4), usb::poll_interrupts(&OTG_STATE), idle);
    // The session is polled on every pass: its state machine goes into xip::Hot's poll in SRAM, not into `run`'s in XIP.
    match xip::hot(select(session, console::wait_request())).await {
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

/// RMK's `reboot_keyboard` on RISC-V (firmware/patches/rmk-0.9.0.patch): after VIA's EEPROM reset (RMK has erased the
/// storage by then), and for the `Reboot` and `Bootloader` keys. As at the end of `main_xip`.
#[unsafe(no_mangle)]
fn ctrl87_rmk_reboot() -> ! {
    soc::usb_disconnect();
    soc::system_reset(None)
}

/// Everything after the SRAM-only start-up; it runs from XIP by default (`link.x`).
#[inline(never)]
fn main_xip() -> ! {
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: ");
    matrix::describe(&mut l);
    console::log_line(&l);
    crash::report(console::log_line);

    // As in M3: the vendor's early init clears the USB clock register before the switch to 160 MHz.
    soc::usb_clock_reset();
    let mut l = Line::new();
    let _ = write!(l, "160 MHz:");
    let clock_ok = clock::switch_to_160mhz(&mut l).is_ok();
    // The previous run found a full-speed link and restarted (`Request::FullSpeed` below); M3 instead rebuilds its
    // session without a restart.
    let full_speed_link = usb::take_full_speed_request();
    let high_speed = clock_ok && !full_speed_link;
    if !clock_ok {
        let _ = write!(l, "; staying at 24 MHz, USB full speed");
    } else if full_speed_link {
        let _ = write!(l, "; USB full speed (the previous run found a full-speed link)");
    }
    console::log_line(&l);

    if let Some(l) = link::switch_output(true, Why::Startup) {
        console::log_line(&l);
    }

    matrix::request_mode(Some(kscan::Pads::Vendor), None);

    backlight::load();
    tilt::load();
    battery::load();

    let request = block_on(run(high_speed));
    soc::usb_disconnect();
    match request {
        Request::Loader => soc::system_reset(Some(3)),
        Request::FullSpeed => {
            console::log(b"full-speed link: restarting with full-speed descriptors\r\n");
            usb::full_speed_at_next_start();
            soc::system_reset(None)
        }
        _ => soc::system_reset(None),
    }
}
