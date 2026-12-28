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

#[cfg(feature = "feat-ble")]
use bt_hci::controller::ExternalController;
use ctrl87_fw::app::link::{self, SelfTest};
#[cfg(feature = "feat-radio")]
use ctrl87_fw::app::link::Why;
use ctrl87_fw::app::{
    self, SRF_SELFTEST, USB_CONFIGURED, USB_LEDS, WATCHDOG_MS, alert, backlight,
    battery, dotmatrix, power, screen, tilt,
};
#[cfg(feature = "feat-ble")]
use ctrl87_fw::app::{BLE_LEDS, BLE_PAIRING, BLE_SLOT};
use ctrl87_fw::console::{self, App, Line, Request};
use ctrl87_fw::keymap::{self as vendor, Action as VendorAction};
#[cfg(feature = "feat-ble")]
use ctrl87_fw::ble_ll;
#[cfg(feature = "feat-radio")]
use ctrl87_fw::srf;
use ctrl87_fw::{USB_ENDPOINTS, clock, crash, kscan, matrix, outln, rt, soc, usb, wdt, xip};
use embassy_futures::block_on;
use embassy_futures::join::join5;
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb_synopsys_otg::StateStorage;
#[cfg(feature = "feat-ble")]
use rmk::ble::{BLE_LED_STATES, BleTransport};
#[cfg(feature = "feat-ble")]
use rmk::config::BleBatteryConfig;
use rmk::config::{
    BehaviorConfig, DeviceConfig, Hand, PositionalConfig, RmkConfig, StorageConfig, VialConfig,
};
use rmk::core_traits::Runnable;
use rmk::event::{KeyboardEvent, publish_event_async};
use rmk::heapless::Vec;
use rmk::hid::USB_LED_STATES;
#[cfg(feature = "feat-radio")]
use rmk::hid::Report;
use rmk::host::HostService;
use rmk::keyboard::Keyboard;
use rmk::types::action::{Action, KeyAction};
#[cfg(feature = "feat-ble")]
use rmk::types::battery::{BatteryStatus, ChargeState};
#[cfg(feature = "feat-ble")]
use rmk::types::ble::BleState;
#[cfg(feature = "feat-ble")]
use rmk::types::connection::ConnectionType;
use rmk::types::connection::UsbState;
use rmk::types::keycode::{ConsumerKey, HidKeyCode, KeyCode};
use rmk::usb::UsbTransport;
use rmk::{KeymapData, initialize_keymap_and_storage, run_all};
use static_cell::StaticCell;

const VERSION: &str = "1.2.0";

/// Row 6 of the matrix has no keys (docs/layout.md).
const ROW: usize = 6;
const COL: usize = matrix::COLS;
const NUM_LAYER: usize = 4;

/// Physical left/right hand assignment for RMK's Unilateral Tap (docs/layout.md matrix layout).
/// Spacebar (5, 5) is `Bilateral`; unused matrix cells and hardware display/tilt buttons are `Unknown`.
#[rustfmt::skip]
const HANDS: [[Hand; COL]; ROW] = {
    use Hand::{Bilateral as B, Left as L, Right as R, Unknown as U};
    [
        // 0: Esc F1..F5 | F6..F12 Ins Home PgUp
        [L, L, L, L, L, L, R, R, R, R, R, R, R, R, R, R],
        // 1: ` 1..5 | 6..0 - = Bksp Del End
        [L, L, L, L, L, L, R, R, R, R, R, R, R, R, R, R],
        // 2: Tab Q..T | Y..P [ ] \ . PgDn
        [L, L, L, L, L, L, R, R, R, R, R, R, R, R, U, R],
        // 3: Caps A..G | H..' disp Enter tiltDn tiltUp
        [L, L, L, L, L, L, R, R, R, R, R, R, U, R, U, U],
        // 4: LShift ISO\ Z..B | N../ Ro RShift Up .
        [L, L, L, L, L, L, L, R, R, R, R, R, R, R, R, U],
        // 5: LCtrl LGui LAlt . . Space . . . RAlt Fn App RCtrl Left Down Right
        [L, L, L, U, U, B, U, U, U, R, R, R, R, R, R, R],
    ]
};

static OTG_STATE: StateStorage<USB_ENDPOINTS> = StateStorage::new();

const VIAL_KEYBOARD_ID: &[u8] = &[0xA5, 0x4B, 0x8E, 0x30, 0x8E, 0x07, 0x15, 0xBE];
const VIAL_KEYBOARD_DEF: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vial.json.xz"));
/// Hold Esc and Enter to unlock Vial's protected functions.
const VIAL_UNLOCK_KEYS: &[(u8, u8)] = &[(0, 0), (3, 13)];

/// Maps Vial custom keycode index `USER00..=USER29` (`vial.json`) to the corresponding vendor function ID (0 = `Batt`).
const USER_VENDOR_FUNCS: [u8; 30] = [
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
    vendor::VENDOR_OUTPUT_BLE1,    // 27: Output BT1 (hold 3 s: pair)
    vendor::VENDOR_OUTPUT_BLE2,    // 28: Output BT2 (hold 3 s: pair)
    vendor::VENDOR_OUTPUT_BLE3,    // 29: Output BT3 (hold 3 s: pair)
];

/// Output switch requested by a custom key or console:
/// `0` = none, `1` = USB, `2` = 2.4G radio, `3..=5` = BLE slot 0..=2, `6..=8` = BLE slot 0..=2 + clear bond & pair,
/// `9` = 2.4G radio + pair.
static PENDING_OUTPUT: AtomicU8 = AtomicU8::new(0);
/// Currently held wireless slot key (`0` = none, `1..=3` = BT1..=BT3, `4` = 2.4G) for 3-second hold-to-pair detection.
static HELD_BT_SLOT: AtomicU8 = AtomicU8::new(0);
static HELD_BT_SINCE_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Called from RMK's `VialService::process_via_packet` (firmware/patches/rmk-0.9.0.patch)
/// for VIA `CustomSetValue` (0x07), `CustomGetValue` (0x08), and `CustomSave` (0x09).
#[unsafe(no_mangle)]
fn ctrl87_rmk_lighting(data: &mut [u8; 32]) -> bool {
    backlight::vialrgb_packet(data)
}

/// Called from RMK's `Keyboard::process_user` (firmware/patches/rmk-0.9.0.patch) on `Action::User(id)`.
#[unsafe(no_mangle)]
fn ctrl87_rmk_user_key(id: u8, pressed: bool) {
    let Some(&f) = USER_VENDOR_FUNCS.get(id as usize) else {
        return;
    };
    match id {
        0 => {
            if pressed {
                PENDING_OUTPUT.store(2, Ordering::Relaxed);
                HELD_BT_SINCE_MS.store((matrix::now_us() / 1000) as u32, Ordering::Relaxed);
                HELD_BT_SLOT.store(4, Ordering::Relaxed);
            } else if HELD_BT_SLOT.load(Ordering::Relaxed) == 4 {
                HELD_BT_SLOT.store(0, Ordering::Relaxed);
            }
        }
        1 if pressed => PENDING_OUTPUT.store(1, Ordering::Relaxed),
        2 if pressed => screen::gauge(),
        3 => {
            alert::key(pressed);
            backlight::vendor_key(f, pressed);
        }
        4..=16 => backlight::vendor_key(f, pressed),
        17..=24 => dotmatrix::vendor_key(f, pressed),
        25..=26 => tilt::key(f, pressed),
        27..=29 => {
            let slot = id - 27; // 0..=2
            if pressed {
                PENDING_OUTPUT.store(3 + slot, Ordering::Relaxed);
                HELD_BT_SINCE_MS.store((matrix::now_us() / 1000) as u32, Ordering::Relaxed);
                HELD_BT_SLOT.store(slot + 1, Ordering::Relaxed);
            } else if HELD_BT_SLOT.load(Ordering::Relaxed) == slot + 1 {
                HELD_BT_SLOT.store(0, Ordering::Relaxed);
            }
        }
        _ => {}
    }
}

struct M4;

impl App for M4 {
    fn version(&self) -> &'static str {
        VERSION
    }

    async fn info(&self) {
        outln!("usb: {:?}", rmk::state::current_usb_state());
        link::radio_status_rmk().await;
    }

    async fn keyboard_command(&self, cmd: &str, [a1, a2, _]: [Option<&str>; 3]) -> bool {
        #[cfg(feature = "diag-crash")]
        if cmd == "crash" {
            xip::cold(console::crash_command(a1, a2)).await;
            return true;
        }
        let _ = (cmd, a1, a2);
        false
    }

    async fn command_args(&self, cmd: &str, args: &str) -> bool {
        #[cfg(feature = "feat-ble")]
        if cmd == "ble" {
            let mut parts = args.split_ascii_whitespace();
            let slot_arg = |p: Option<&str>| match p {
                Some("1") => Some(0u8),
                Some("2") => Some(1),
                Some("3") => Some(2),
                _ => None,
            };
            match parts.next() {
                Some("on") => {
                    let slot = BLE_SLOT.load(Ordering::Relaxed).min(2);
                    PENDING_OUTPUT.store(3 + slot, Ordering::Relaxed);
                    outln!("ble: BT{}", slot + 1);
                    return true;
                }
                Some("slot") => {
                    if let Some(slot) = slot_arg(parts.next()) {
                        PENDING_OUTPUT.store(3 + slot, Ordering::Relaxed);
                        outln!("ble: BT{}", slot + 1);
                    } else {
                        outln!("usage: ble slot 1|2|3");
                    }
                    return true;
                }
                Some("pair") => {
                    let slot = slot_arg(parts.next()).unwrap_or_else(|| BLE_SLOT.load(Ordering::Relaxed).min(2));
                    PENDING_OUTPUT.store(6 + slot, Ordering::Relaxed);
                    outln!("ble: pair BT{}", slot + 1);
                    return true;
                }
                _ => {}
            }
        }
        if app::handle_command_rmk(cmd, args).await {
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
        b""
    }

    fn help_extra(&self) -> &'static [u8] {
        app::HELP_RMK
    }
}

async fn keymap_status() {
    let s = store::status();
    let (start, end) = s.partition.unwrap_or((0, 0));
    outln!(
        "storage: {start:#x}..{end:#x}{} crc {:08x} err {}",
        if s.unreadable { " UNREADABLE" } else { "" },
        s.keymap_crc,
        s.errors
    );
    outln!(
        "start: {}e/{}w/{}r ({} ms); since: {}e/{}w/{}r",
        s.startup_erases,
        s.startup_writes,
        s.startup_reads,
        s.startup_ms,
        s.erases - s.startup_erases,
        s.writes - s.startup_writes,
        s.reads - s.startup_reads
    );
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
                #[cfg(feature = "feat-ble")]
                ble_ll::hw::mix_entropy(((e.row as u32) << 8) | (e.col as u32) | ((e.down as u32) << 16));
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
            product_name: "CTRL87",
            ..Default::default()
        },
        vial_config: VialConfig::new(VIAL_KEYBOARD_ID, VIAL_KEYBOARD_DEF, VIAL_UNLOCK_KEYS),
        // The whole partition (flash::PARTITION_SIZE): start address 0 means "the last num_sectors sectors".
        storage_config: StorageConfig { start_addr: 0, num_sectors: 8, clear_storage: false, clear_layout: false },
        #[cfg(feature = "feat-ble")]
        ble_battery_config: BleBatteryConfig::default(),
    });

    // The defaults for a new storage: the vendor keymap.
    let mut layers = [[[KeyAction::No; COL]; ROW]; NUM_LAYER];
    default_keymap(&mut layers);

    let mut keymap_data = KeymapData::new(layers);
    let mut behavior_config = BehaviorConfig::default();
    let positional_config = PositionalConfig::new(HANDS);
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
    #[cfg(feature = "feat-ble")]
    let mut ble_transport = {
        let ble_ctrl: ExternalController<link::RivieraTransport, 4> = ExternalController::new(link::RivieraTransport);
        BleTransport::new(
            ble_ctrl,
            ble_ll::default_addr(),
            RmkConfig {
                device_config: rmk_config.device_config,
                ble_battery_config: BleBatteryConfig { enabled: true, ..Default::default() },
                ..Default::default()
            },
        )
    };

    let next_scan = Cell::new(0u64);
    let mut scanner = Scanner { next_scan: &next_scan };
    let mut keyboard = Keyboard::new(&keymap);
    let mut storage = store::Task(&mut storage);

    let radio_link = async {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Wireless {
            #[cfg(feature = "feat-radio")]
            SmartRf,
            #[cfg(feature = "feat-ble")]
            Ble(u8),
            #[cfg(not(any(feature = "feat-radio", feature = "feat-ble")))]
            None,
        }
        let mut test = SelfTest::new();
        #[cfg(feature = "feat-radio")]
        let mut prev_output = link::radio_output();
        #[cfg(feature = "feat-radio")]
        let mut last_wireless = Wireless::SmartRf;
        #[cfg(all(not(feature = "feat-radio"), feature = "feat-ble"))]
        let mut last_wireless = Wireless::Ble(0);
        #[cfg(not(any(feature = "feat-radio", feature = "feat-ble")))]
        let last_wireless = Wireless::None;
        let mut prev_usb_cfg = false;
        let mut prev_vbus: Option<bool> = None;
        #[cfg(feature = "feat-ble")]
        let mut pending_ble_start: Option<(u8, bool)> = None;
        #[cfg(feature = "feat-radio")]
        let mut last_kbd = [0u8; 8];
        #[cfg(feature = "feat-radio")]
        let mut last_consumer = 0u16;
        loop {
            // Check 3-second hold on Fn+1/2/3 (BLE clear-bond & pair) or Fn+4 (2.4G dongle pair).
            let held_bt = HELD_BT_SLOT.load(Ordering::Relaxed);
            if held_bt != 0 {
                let now_ms = (matrix::now_us() / 1000) as u32;
                if now_ms.wrapping_sub(HELD_BT_SINCE_MS.load(Ordering::Relaxed)) >= 3000 {
                    HELD_BT_SLOT.store(0, Ordering::Relaxed);
                    PENDING_OUTPUT.store(if held_bt == 4 { 9 } else { 6 + (held_bt - 1) }, Ordering::Relaxed);
                }
            }

            // Auto-switch to USB on newly Configured enumeration, and back to last wireless mode ONLY on physical
            // VBUS unplug (charger pin 2 high -> low), NOT on USB bus suspend (`PC sleep`), so USB remote wake-up works!
            let usb_cfg = USB_CONFIGURED.load(Ordering::Relaxed);
            if SRF_SELFTEST.load(Ordering::Relaxed) == 0 {
                if usb_cfg && !prev_usb_cfg {
                    PENDING_OUTPUT.store(1, Ordering::Relaxed);
                }
                prev_usb_cfg = usb_cfg;
                if let Some((vbus, _)) = battery::pins() {
                    if prev_vbus == Some(true) && !vbus {
                        match last_wireless {
                            #[cfg(feature = "feat-radio")]
                            Wireless::SmartRf => PENDING_OUTPUT.store(2, Ordering::Relaxed),
                            #[cfg(feature = "feat-ble")]
                            Wireless::Ble(slot) => PENDING_OUTPUT.store(3 + slot, Ordering::Relaxed),
                            #[cfg(not(any(feature = "feat-radio", feature = "feat-ble")))]
                            Wireless::None => {}
                        }
                    }
                    prev_vbus = Some(vbus);
                }
            }

            match PENDING_OUTPUT.swap(0, Ordering::Relaxed) {
                #[cfg(feature = "feat-radio")]
                req @ (2 | 9) => {
                    #[cfg(feature = "feat-ble")]
                    {
                        pending_ble_start = None;
                        BLE_LEDS.store(0, Ordering::Relaxed);
                        BLE_LED_STATES.store(0, Ordering::Relaxed);
                    }
                    last_wireless = Wireless::SmartRf;
                    backlight::save_wireless_mode(0);
                    link::ble_off();
                    if req == 9 {
                        let l = link::start_pairing(Why::Fn4);
                        console::log_line(&l);
                    } else if let Some(l) = link::switch_output(true, Why::Fn4) {
                        console::log_line(&l);
                    }
                    rmk::channel::set_ext_output(link::radio_output());
                    screen::output();
                }
                1 => {
                    #[cfg(feature = "feat-ble")]
                    {
                        pending_ble_start = None;
                        BLE_LEDS.store(0, Ordering::Relaxed);
                        BLE_LED_STATES.store(0, Ordering::Relaxed);
                    }
                    link::ble_close();
                    #[cfg(feature = "feat-radio")]
                    if let Some(l) = link::switch_output(false, Why::Fn5) {
                        console::log_line(&l);
                    }
                    rmk::channel::set_ext_output(false);
                    #[cfg(feature = "feat-ble")]
                    rmk::state::set_preferred_connection(ConnectionType::Usb);
                    screen::output();
                }
                #[cfg(feature = "feat-ble")]
                req @ 3..=8 => {
                    let pair = req >= 6;
                    let slot = if pair { req - 6 } else { req - 3 };
                    last_wireless = Wireless::Ble(slot);
                    backlight::save_wireless_mode(1 + slot);
                    BLE_SLOT.store(slot, Ordering::Relaxed);
                    BLE_PAIRING.store(pair, Ordering::Relaxed);
                    BLE_LEDS.store(0, Ordering::Relaxed);
                    BLE_LED_STATES.store(0, Ordering::Relaxed);
                    #[cfg(feature = "feat-radio")]
                    if let Some(l) = link::switch_output(false, Why::Console) {
                        console::log_line(&l);
                    }
                    rmk::channel::set_ext_output(false);
                    rmk::state::set_preferred_connection(ConnectionType::Ble);
                    if link::radio_on_flag() {
                        // Wait until SmartRF finishes sending key-release + disconnect packets before starting BLE.
                        pending_ble_start = Some((slot, pair));
                    } else {
                        pending_ble_start = None;
                        link::ble_on();
                        if pair {
                            rmk::state::clear_and_switch_ble_profile(slot);
                        } else {
                            rmk::state::switch_ble_profile(slot);
                        }
                    }
                    #[cfg(feature = "diag-logs")]
                    {
                        let mut l = Line::new();
                        let _ = write!(l, "output: BT{}{}", slot + 1, if pair { " (pairing)" } else { "" });
                        console::log_line(&l);
                    }
                    screen::output();
                }
                _ => {}
            }
            #[cfg(feature = "feat-ble")]
            if let Some((slot, pair)) = pending_ble_start {
                if !link::radio_on_flag() {
                    pending_ble_start = None;
                    link::ble_on();
                    rmk::state::set_preferred_connection(ConnectionType::Ble);
                    if pair {
                        rmk::state::clear_and_switch_ble_profile(slot);
                    } else {
                        rmk::state::switch_ble_profile(slot);
                    }
                }
            }
            link::poll_step(&mut test);
            #[cfg(feature = "feat-radio")]
            {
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
            }
            yield_now().await;
        }
    };

    let idle = async {
        let mut next_beat = 0u64;
        let mut tilt_test = false;
        #[cfg(feature = "feat-ble")]
        let mut last_batt: Option<(u8, u8)> = None;
        #[cfg(feature = "feat-ble")]
        let mut prev_ble_conn = false;
        loop {
            USB_CONFIGURED.store(rmk::state::current_usb_state() == UsbState::Configured, Ordering::Relaxed);
            USB_LEDS.store(USB_LED_STATES.load(Ordering::Relaxed), Ordering::Relaxed);
            #[cfg(feature = "feat-ble")]
            {
                BLE_LEDS.store(BLE_LED_STATES.load(Ordering::Relaxed), Ordering::Relaxed);
                let ble_conn = rmk::state::current_ble_status().state == BleState::Connected;
                let ble_just_connected = ble_conn && !prev_ble_conn;
                prev_ble_conn = ble_conn;
                let cur_batt = battery::status();
                if cur_batt != last_batt || ble_just_connected {
                    last_batt = cur_batt;
                    if let Some((pct, state)) = cur_batt {
                        let charge_state = match state {
                            1 | 2 => ChargeState::Charging,
                            _ => ChargeState::Discharging,
                        };
                        rmk::input_device::battery::set_battery_status(BatteryStatus::Available {
                            charge_state,
                            level: Some(pct),
                        });
                    }
                }
            }
            app::poll_idle(next_scan.get(), rt::take_embassy_wake(), &mut next_beat, &mut tilt_test);
            yield_now().await;
        }
    };

    // Start `ble_transport` lazily on first BLE activation so `trouble-host`'s one-time P-256 keygen does not stall
    // 2.4 GHz / USB start-up or kscan when BLE is off.
    #[cfg(feature = "feat-ble")]
    let ble_task = async {
        while !link::ble_on_flag() {
            yield_now().await;
        }
        xip::cold(rmk::core_traits::Runnable::run(&mut ble_transport)).await;
    };
    // RMK's tasks (keyboard, USB, BLE, Vial, storage) run from XIP; BLE is wrapped separately in xip::cold so it stays
    // out of Join5 (which sram-sections.x places in SRAM for `session`) and does not bloat the join's stack frame.
    #[cfg(feature = "feat-ble")]
    let rmk = xip::cold(embassy_futures::join::join(
        ble_task,
        run_all!(scanner, usb_transport, keyboard, storage),
    ));
    #[cfg(not(feature = "feat-ble"))]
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

/// Per-slot BLE Static Random Address callback invoked by RMK's `ProfileManager::sync_slot_address`.
#[cfg(feature = "feat-ble")]
#[unsafe(no_mangle)]
fn ctrl87_ble_slot_addr(slot: u8) -> [u8; 6] {
    link::set_ble_slot_addr(slot)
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

    #[cfg(feature = "feat-radio")]
    if let Some(map) = backlight::saved_afh_map() {
        link::set_initial_afh_map(map);
    }
    if let Some(m @ 1..=3) = backlight::saved_wireless_mode() {
        #[cfg(feature = "feat-ble")]
        PENDING_OUTPUT.store(3 + (m - 1), Ordering::Relaxed);
        #[cfg(not(feature = "feat-ble"))]
        let _ = m;
    } else {
        #[cfg(feature = "feat-radio")]
        if let Some(l) = link::switch_output(true, Why::Startup) {
            console::log_line(&l);
        }
    }

    matrix::request_mode(Some(kscan::Pads::Vendor), None);

    backlight::load();
    tilt::load();
    battery::load();

    let request = block_on(run(high_speed));
    soc::usb_disconnect();
    match request {
        Request::Loader => soc::system_reset(Some(3)),
        Request::DeepSleep => {
            // SAFETY: masks interrupts, so no handler runs on the blocks gated off below.
            unsafe { core::arch::asm!("csrci mstatus, 8") };
            link::ble_off();
            link::stop_radio();
            backlight::save_afh_map(link::afh_active_map());
            soc::safe_pins();
            ctrl87_fw::battery::power_down();
            let (mut wake_lo, wake_hi, pol_hi) = matrix::prepare_deep_sleep();
            // VBUS (pin 2): wake on plug-in on battery; on a charger, wake on unplug so the next sleep (on battery)
            // arms plug-in wake again.
            let mut pol_lo = 0;
            if let Some((vbus, _)) = battery::pins() {
                soc::pad_bit15(2, true);
                wake_lo |= 1 << 2;
                if vbus {
                    pol_lo |= 1 << 2;
                }
            }
            soc::deep_sleep(console::DEEP_SLEEP_S.load(Ordering::Relaxed), wake_lo, pol_lo, wake_hi, pol_hi)
        }
        Request::FullSpeed => {
            console::log(b"full-speed link: restarting with full-speed descriptors\r\n");
            usb::full_speed_at_next_start();
            soc::system_reset(None)
        }
        _ => soc::system_reset(None),
    }
}
