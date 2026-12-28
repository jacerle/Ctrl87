//! Board support for the Focus Lab CTRL87 (NationalChip Sagitta SoC), shared by the firmware applications in `src/bin`:
//! start-up and runtime, the crash record and the watchdog, clocks, pins, the key-matrix scan (GPIO or the `kscan`
//! block), the SPI flash, the USB driver wrapper, the CDC console, the 2.4 GHz radio with the SmartRF device link, the
//! battery voltage ADC, the LED chain (keys and display), and the tilt motor.

#![no_std]

pub mod rt;
#[macro_use]
pub mod console;
pub mod afh;
pub mod app;
pub mod assets;
pub mod battery;
#[cfg(feature = "feat-ble")]
pub mod ble_ll;
pub mod clock;
pub mod crash;
pub mod display;
pub mod effects;
pub mod flash;
pub mod keymap;
pub mod kscan;
pub mod led;
pub mod matrix;
pub mod motor;
pub mod radio;
pub mod soc;
pub mod srf;
pub mod usb;
pub mod backlight_cfg;
pub mod vialrgb;
pub mod wdt;
pub mod xip;

/// Endpoint numbers 0–15: the core's OUT endpoints have high numbers (see `usb::endpoint_candidates`).
pub const USB_ENDPOINTS: usize = 16;
