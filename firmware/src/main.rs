//! Open firmware for the Focus Lab CTRL87, milestone M1 (docs/firmware-plan.md): bring up USB on the NationalChip
//! Sagitta and enumerate as an (empty) HID boot keyboard with the pid.codes test ID 1209:0001.
//!
//! Everything runs in one busy-polling loop: no interrupts, no PLL change (24 MHz), no key matrix yet.

#![no_std]
#![no_main]

mod rt;
mod soc;
mod usb;

use core::future::poll_fn;
use core::task::Poll;

use embassy_futures::block_on;
use embassy_futures::join::join3;
use embassy_usb::class::hid::{self, HidProtocolMode, HidWriter};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Config as UsbConfig};
use embassy_usb_synopsys_otg::otg_v1::Otg;
use embassy_usb_synopsys_otg::{Config as OtgConfig, Driver as OtgDriver, OtgInstance, PhyType, StateStorage};
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

static OTG_STATE: StateStorage<4> = StateStorage::new();

/// Accepts both HID protocols. The 8-byte keyboard report is the boot format, so it serves both.
struct KeyboardRequests {
    protocol: HidProtocolMode,
}

impl hid::RequestHandler for KeyboardRequests {
    fn get_protocol(&self) -> HidProtocolMode {
        self.protocol
    }

    fn set_protocol(&mut self, protocol: HidProtocolMode) -> OutResponse {
        self.protocol = protocol;
        OutResponse::Accepted
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    soc::safe_pins();
    soc::usb_prelude();

    // SAFETY: the DWC2 register block of this SoC.
    let regs = unsafe { Otg::from_ptr(soc::USB_OTG as *mut ()) };
    let instance = OtgInstance {
        regs,
        state: OTG_STATE.as_state(),
        fifo_depth_words: soc::usb_fifo_words(),
        phy_type: PhyType::InternalHighSpeed,
        extra_rx_fifo_words: 30,
        calculate_trdt_fn: usb::trdt,
    };
    let mut ep_out_buffer = [0u8; 256];
    let driver = usb::Driver::new(OtgDriver::new(&mut ep_out_buffer, instance, OtgConfig::default()), regs);

    let mut config = UsbConfig::new(0x1209, 0x0001);
    config.manufacturer = Some("ctrl87 open firmware");
    config.product = Some("CTRL87 M1 (test)");
    config.serial_number = Some("M1");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0u8; 256];
    let mut bos_descriptor = [0u8; 256];
    let mut msos_descriptor = [0u8; 0];
    let mut control_buf = [0u8; 64];
    let mut hid_state = hid::State::new();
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
    let mut writer = HidWriter::<_, 8>::new(&mut builder, &mut hid_state, hid_config);
    let mut device = builder.build();

    // No interrupts are enabled: call the driver's interrupt handler on every pass of the polling loop.
    let irq_poll = poll_fn(|cx| {
        // SAFETY: the only caller; the driver expects this to run whenever the core may have pending interrupts.
        unsafe { embassy_usb_synopsys_otg::on_interrupt(regs, &OTG_STATE.as_state()) };
        cx.waker().wake_by_ref();
        Poll::<()>::Pending
    });

    let keyboard = async {
        writer.ready().await;
        // One empty report proves the interrupt IN endpoint; there is no matrix scan yet.
        let _ = writer.write(&[0u8; 8]).await;
        core::future::pending::<()>().await
    };

    block_on(join3(device.run(), keyboard, irq_poll));
    unreachable!()
}
