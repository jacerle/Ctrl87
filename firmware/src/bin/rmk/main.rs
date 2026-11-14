//! Open firmware for the Focus Lab CTRL87 (docs/firmware-plan.md), milestone M4: RMK on the NationalChip Sagitta.
//! - Start-up as in M3: safe pin states, matrix set-up, then 160 MHz and USB high speed (full speed if the switch is
//!   refused).
//! - The matrix scan and debounce of M3 feed RMK's keyboard as key events; the default keymap is the vendor's layers 0
//!   and 1 (Fn), plus two empty layers. Vial changes to the keymap are saved in flash (`store`) and loaded at
//!   start-up.
//! - USB: RMK's interfaces (boot keyboard, media/system, Vial) and our CDC-ACM console, which keeps the `loader` command,
//!   so the next image can be flashed without `JP1`.
//!
//! Everything runs in one busy-polling loop without interrupts, like M3.

#![no_std]
#![no_main]

mod store;

use core::fmt::Write;
use core::sync::atomic::Ordering;
use core::future::poll_fn;
use core::task::Poll;

use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::keymap::{self as vendor, Action as VendorAction};
use ctrl87_fw::{USB_ENDPOINTS, clock, matrix, rt, soc, usb, xip};
use embassy_futures::block_on;
use embassy_futures::join::join4;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb_synopsys_otg::StateStorage;
use rmk::config::{BehaviorConfig, DeviceConfig, PositionalConfig, RmkConfig, VialConfig};
use rmk::core_traits::Runnable;
use rmk::event::{KeyboardEvent, publish_event_async};
use rmk::heapless::Vec;
use rmk::host::HostService;
use rmk::keyboard::Keyboard;
use rmk::types::action::{Action, KeyAction};
use rmk::types::keycode::{ConsumerKey, HidKeyCode, KeyCode};
use rmk::usb::UsbTransport;
use rmk::{KeymapData, initialize_keymap, run_all};
use static_cell::StaticCell;

const VERSION: &str = concat!("M4 0.3 (RMK 0.9", env!("CTRL87_VARIANT"), ")");

/// Row 6 of the matrix has no keys (docs/layout.md).
const ROW: usize = 6;
const COL: usize = matrix::COLS;
const NUM_LAYER: usize = 4;

static OTG_STATE: StateStorage<USB_ENDPOINTS> = StateStorage::new();

const VIAL_KEYBOARD_ID: &[u8] = &[0xA5, 0x4B, 0x8E, 0x30, 0x8E, 0x07, 0x15, 0xBE];
const VIAL_KEYBOARD_DEF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vial.json.xz"));
/// Hold Esc and Enter to unlock Vial's protected functions.
const VIAL_UNLOCK_KEYS: &[(u8, u8)] = &[(0, 0), (3, 13)];

struct M4;

impl App for M4 {
    fn version(&self) -> &'static str {
        VERSION
    }

    async fn command(&self, cmd: &str, arg: Option<&str>) -> bool {
        match (cmd, arg) {
            ("keymap", None) => keymap_status().await,
            ("keymap", Some("save")) => keymap_request(store::REQ_SAVE).await,
            ("keymap", Some("reset")) => keymap_request(store::REQ_RESET).await,
            _ => return false,
        }
        true
    }

    fn help(&self) -> &'static [u8] {
        b"  keymap           where the keymap is stored, the newest record, saves since start-up\r\n\
  keymap save      save the keymap now (Vial changes are saved by themselves after 2 s)\r\n\
  keymap reset     erase the stored keymap, then soft reset: the default keymap\r\n"
    }
}

async fn keymap_status() {
    let s = critical_section::with(|cs| *store::STATUS.borrow_ref(cs));
    match s.partition {
        Some((start, end)) => ctrl87_fw::outln!("keymap partition {start:#x}..{end:#x}"),
        None => ctrl87_fw::outln!("keymap partition: none (unknown boot bank), changes are not saved"),
    }
    match s.newest {
        Some(r) => ctrl87_fw::outln!(
            "newest record: seq {} at sector {} + {:#x}, {} bytes{}",
            r.seq,
            r.sector,
            r.offset,
            r.len,
            if r.matches { "" } else { ", other layout or format (ignored)" }
        ),
        None => ctrl87_fw::outln!("no record"),
    }
    match s.loaded {
        Some(seq) => ctrl87_fw::outln!("loaded at start-up: record {seq}"),
        None => ctrl87_fw::outln!("loaded at start-up: defaults"),
    }
    match s.last_error {
        Some(e) => ctrl87_fw::outln!("saves since start-up: {}; last error: {e}", s.saves),
        None => ctrl87_fw::outln!("saves since start-up: {}; no error", s.saves),
    }
}

/// Hand a request to the store task and wait for its answer.
async fn keymap_request(request: u8) {
    store::REQUEST.store(request, Ordering::SeqCst);
    let start = rt::mtime();
    while store::REQUEST.load(Ordering::SeqCst) == request
        && rt::mtime().wrapping_sub(start) < 30 * rt::mtime_hz() as u64
    {
        embassy_futures::yield_now().await;
    }
    let what = if request == store::REQ_SAVE { "save" } else { "erase" };
    match store::REQUEST.swap(store::REQ_IDLE, Ordering::SeqCst) {
        store::REQ_DONE if request == store::REQ_RESET => {
            ctrl87_fw::outln!("stored keymap erased, rebooting");
            console::finish_and_request(Request::Reboot).await;
        }
        store::REQ_DONE => keymap_status().await,
        store::REQ_FAILED => match critical_section::with(|cs| store::STATUS.borrow_ref(cs).last_error) {
            Some(e) => ctrl87_fw::outln!("{what} failed: {e}"),
            None => ctrl87_fw::outln!("{what} failed"),
        },
        _ => ctrl87_fw::outln!("{what} did not finish"),
    }
}

/// The vendor's action as an RMK key action. Vendor functions (lighting, wireless and the like) do nothing, like in
/// M3. RMK has no consumer usage 0x183 (AL Consumer Control Configuration, the vendor's Fn+F6), so that key does
/// nothing either.
fn key_action(a: VendorAction) -> KeyAction {
    match a {
        VendorAction::None | VendorAction::Vendor(..) => KeyAction::No,
        VendorAction::Key(usage) => KeyAction::Single(Action::Key(KeyCode::Hid(HidKeyCode::from(usage)))),
        VendorAction::Consumer(usage) => match ConsumerKey::from(usage) {
            ConsumerKey::No => KeyAction::No,
            key => KeyAction::Single(Action::Key(KeyCode::Consumer(key))),
        },
        VendorAction::Fn => KeyAction::Single(Action::LayerOn(1)),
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

/// M3's scan and debounce as an RMK input device.
struct Scanner;

impl Runnable for Scanner {
    async fn run(&mut self) -> ! {
        let mut events: Vec<KeyboardEvent, { matrix::KEYS }> = Vec::new();
        let mut last_tick = rt::mtime();
        loop {
            console::LOOPS.fetch_add(1, Ordering::Relaxed);
            let period = (rt::mtime_hz() / 1_000_000 * matrix::SCAN_PERIOD_US) as u64;
            if rt::mtime().wrapping_sub(last_tick) < period {
                yield_now().await;
                continue;
            }
            last_tick = rt::mtime();
            matrix::scan(|e| {
                if console::LOG_KEYS.load(core::sync::atomic::Ordering::Relaxed) {
                    let mut l = Line::new();
                    let _ = write!(l, "key ({},{}) {}", e.row, e.col, if e.down { "down" } else { "up" });
                    console::log_line(&l);
                }
                if (e.row as usize) < ROW {
                    let _ = events.push(KeyboardEvent::key(e.row, e.col, e.down));
                }
            });
            for e in events.drain(..) {
                publish_event_async(e).await;
            }
            yield_now().await;
        }
    }
}

/// Wait for a reboot request from the console. RMK's USB stack cannot be rebuilt for a full-speed link (M3 can), so
/// that case is only logged.
async fn wait_reboot_request() -> Request {
    let mut logged = false;
    poll_fn(|cx| match console::request() {
        Request::Reboot => Poll::Ready(Request::Reboot),
        Request::Loader => Poll::Ready(Request::Loader),
        _ => {
            if !logged && usb::FULL_SPEED_LINK.load(core::sync::atomic::Ordering::Relaxed) {
                logged = true;
                console::log(b"full-speed link: the RMK build keeps its high-speed descriptors\r\n");
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await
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
    });

    let mut store = store::Store::new();
    store.open();
    let mut layers = [[[KeyAction::No; COL]; ROW]; NUM_LAYER];
    default_keymap(&mut layers);
    let mut l = Line::new();
    match store.load(&mut layers) {
        Some(seq) => {
            let _ = write!(l, "keymap: stored record {seq}");
        }
        None => {
            let _ = write!(l, "keymap: defaults");
        }
    }
    console::log_line(&l);

    let mut keymap_data = KeymapData::new(layers);
    let mut behavior_config = BehaviorConfig::default();
    let positional_config = PositionalConfig::default();
    let keymap = initialize_keymap(&mut keymap_data, &mut behavior_config, &positional_config).await;

    static EP_OUT_BUFFER: StaticCell<[u8; 1024]> = StaticCell::new();
    let driver = usb::Driver::new(&OTG_STATE, EP_OUT_BUFFER.init([0; 1024]), high_speed);
    let mut builder = UsbTransport::builder(driver, rmk_config.device_config);
    static CDC_STATE: StaticCell<cdc_acm::State> = StaticCell::new();
    let cdc = CdcAcmClass::new(builder.usb_builder(), CDC_STATE.init(cdc_acm::State::new()), if high_speed { 512 } else { 64 });
    let host_service = HostService::new(&keymap, rmk_config);
    let mut usb_transport = builder.build().with_host_service(&host_service);

    let mut scanner = Scanner;
    let mut keyboard = Keyboard::new(&keymap);

    let rmk = run_all!(scanner, usb_transport, keyboard);
    let session = join4(rmk, console::serve(cdc, &M4), usb::poll_interrupts(&OTG_STATE), store.run(&keymap));
    // The session is polled on every pass: its state machine goes into xip::Hot's poll in SRAM, not into `run`'s in XIP.
    match xip::hot(select(session, wait_reboot_request())).await {
        Either::First(_) => unreachable!(),
        Either::Second(r) => r,
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    xip::early_start();
    main_xip()
}

/// Everything after the SRAM-only start-up; it runs from XIP (link/rmk/xip-sections.x).
#[inline(never)]
fn main_xip() -> ! {
    let mut l = Line::new();
    let _ = write!(l, "{VERSION}: ");
    matrix::describe(&mut l);
    console::log_line(&l);

    // As in M3: the vendor's early init clears the USB clock register before the switch to 160 MHz.
    soc::usb_clock_reset();
    let mut l = Line::new();
    let _ = write!(l, "160 MHz:");
    let high_speed = clock::switch_to_160mhz(&mut l).is_ok();
    if !high_speed {
        let _ = write!(l, "; staying at 24 MHz, USB full speed");
    }
    console::log_line(&l);

    let request = block_on(run(high_speed));
    soc::usb_disconnect();
    match request {
        Request::Loader => soc::system_reset(Some(3)),
        _ => soc::system_reset(None),
    }
}
