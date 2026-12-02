//! CEVA RivieraWaves BLE 5.0 Peripheral Link Layer & HCI bridge.

pub mod hci;
pub mod hw;
pub mod ll;

pub use hci::HciBridge;
pub use hw::{ProbeResult, addr_for_slot, default_addr, em_base, probe, read_slot_clock};
pub use ll::{BleLl, CONN_HANDLE, LlEvent, Mode};
