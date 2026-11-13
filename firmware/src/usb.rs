//! `embassy-usb` driver for the Sagitta's DWC2 core: the generic `embassy-usb-synopsys-otg` driver plus the core
//! reset and PHY configuration that a chip HAL normally does before the first bus poll.

use embassy_usb::driver::{self as embassy_usb_driver, EndpointAddress, EndpointAllocError, EndpointType, Event, Unsupported};
use embassy_usb_synopsys_otg::otg_v1::{Otg, vals};
use embassy_usb_synopsys_otg::{Bus as OtgBus, Driver as OtgDriver};

pub struct Driver<'d> {
    inner: OtgDriver<'d>,
    regs: Otg,
    high_speed: bool,
}

impl<'d> Driver<'d> {
    /// With `high_speed` false the bus is forced to full speed through the high-speed PHY. High speed needs the AHB
    /// clock at 30 MHz or more, so it is only offered after the switch to 160 MHz.
    pub fn new(inner: OtgDriver<'d>, regs: Otg, high_speed: bool) -> Self {
        Self { inner, regs, high_speed }
    }
}

impl<'d> embassy_usb_driver::Driver<'d> for Driver<'d> {
    type EndpointOut = <OtgDriver<'d> as embassy_usb_driver::Driver<'d>>::EndpointOut;
    type EndpointIn = <OtgDriver<'d> as embassy_usb_driver::Driver<'d>>::EndpointIn;
    type ControlPipe = <OtgDriver<'d> as embassy_usb_driver::Driver<'d>>::ControlPipe;
    type Bus = Bus<'d>;

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.inner.alloc_endpoint_out(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.inner.alloc_endpoint_in(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn start(self, control_max_packet_size: u16) -> (Self::Bus, Self::ControlPipe) {
        let (bus, pipe) = self.inner.start(control_max_packet_size);
        (Bus { inner: bus, regs: self.regs, inited: false, high_speed: self.high_speed }, pipe)
    }
}

pub struct Bus<'d> {
    inner: OtgBus<'d>,
    regs: Otg,
    inited: bool,
    high_speed: bool,
}

impl Bus<'_> {
    fn init(&mut self) {
        self.inner.core_soft_reset();
        self.inner.configure_as_device();
        // The vendor selects the 16-bit UTMI+ interface regardless of GHWCFG4.
        self.regs.gusbcfg().modify(|w| w.set_phyif(true));
        self.inner.config_v2v3();
        // ST's HAL and the vendor wait after forcing device mode (the vendor: 50 ms).
        crate::rt::delay_ms(50);
    }
}

impl embassy_usb_driver::Bus for Bus<'_> {
    async fn enable(&mut self) {
        self.inner.enable().await
    }

    async fn disable(&mut self) {
        self.inner.disable().await
    }

    async fn poll(&mut self) -> Event {
        let first = !self.inited;
        if first {
            self.init();
            self.inited = true;
        }
        let event = self.inner.poll().await;
        if first && !self.high_speed {
            // The generic driver programs DCFG (and connects) in its first poll; the host samples the speed only at
            // the bus reset, at least 100 ms after the connect.
            self.regs.dcfg().modify(|w| w.set_dspd(vals::Dspd::FULL_SPEED_EXTERNAL));
        }
        event
    }

    fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        self.inner.endpoint_set_enabled(ep_addr, enabled)
    }

    fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        self.inner.endpoint_set_stalled(ep_addr, stalled)
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_stalled(ep_addr)
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        self.inner.remote_wakeup().await
    }
}

/// Turnaround time for GUSBCFG.TRDT: 9 is ST's value for high speed and safe (slower, not faster) for full speed at
/// 24 MHz, where ST's table gives 8.
pub fn trdt(_speed: vals::Dspd) -> u8 {
    9
}
