//! `embassy-usb` driver for the Sagitta's DWC2 core: the generic `embassy-usb-synopsys-otg` driver plus the core
//! reset and PHY configuration that a chip HAL normally does before the first bus poll.

use embassy_usb::driver::{
    self as embassy_usb_driver, Endpoint as _, EndpointAddress, EndpointAllocError, EndpointError, EndpointInfo,
    Direction, EndpointType, Event, Unsupported,
};
use embassy_usb_synopsys_otg::otg_v1::{Otg, vals};
use embassy_usb_synopsys_otg::{Bus as OtgBus, Driver as OtgDriver};

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// OUT packets received on non-control endpoints since start (diagnostics for the console).
pub static RX_PACKETS: AtomicU32 = AtomicU32::new(0);
/// The host enumerated the device at full speed although high speed was offered (a full-speed hub, dock or KVM). The
/// descriptors were built for high speed (512-byte bulk packets are invalid at full speed), so the session has to be
/// rebuilt for full speed.
pub static FULL_SPEED_LINK: AtomicBool = AtomicBool::new(false);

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

    /// `embassy-usb` writes the interval it is given into bInterval unchanged, which is right for full speed only.
    /// At high speed, an interrupt endpoint polls every 2^(bInterval-1) microframes of 125 µs, with bInterval 1–16
    /// (the CDC notification endpoint asks for 255, which is invalid there). Clamping to 1–16 gives a value that is
    /// valid at both speeds: 1 polls every 125 µs at high speed (8 kHz, like the vendor) and every 1 ms at full speed.
    fn b_interval(&self, ep_type: EndpointType, interval_ms: u8) -> u8 {
        if !self.high_speed || ep_type != EndpointType::Interrupt {
            return interval_ms;
        }
        interval_ms.clamp(1, 16)
    }
}

impl<'d> embassy_usb_driver::Driver<'d> for Driver<'d> {
    type EndpointOut = EndpointOut<'d>;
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
        let interval_ms = self.b_interval(ep_type, interval_ms);
        let inner = match ep_addr {
            Some(_) => self.inner.alloc_endpoint_out(ep_type, ep_addr, max_packet_size, interval_ms)?,
            None => {
                let mut result = Err(EndpointAllocError);
                for index in endpoint_candidates(self.regs, Direction::Out) {
                    let addr = Some(EndpointAddress::from_parts(index, Direction::Out));
                    result = self.inner.alloc_endpoint_out(ep_type, addr, max_packet_size, interval_ms);
                    if result.is_ok() {
                        break;
                    }
                }
                result?
            }
        };
        Ok(EndpointOut { inner, regs: self.regs })
    }

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, EndpointAllocError> {
        let interval_ms = self.b_interval(ep_type, interval_ms);
        if ep_addr.is_some() {
            return self.inner.alloc_endpoint_in(ep_type, ep_addr, max_packet_size, interval_ms);
        }
        let mut result = Err(EndpointAllocError);
        for index in endpoint_candidates(self.regs, Direction::In) {
            let addr = Some(EndpointAddress::from_parts(index, Direction::In));
            result = self.inner.alloc_endpoint_in(ep_type, addr, max_packet_size, interval_ms);
            if result.is_ok() {
                break;
            }
        }
        result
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
        // The generic driver returns `Reset` once the speed is known (ENUMDNE).
        if self.high_speed && matches!(event, Event::Reset) && self.regs.dsts().read().enumspd() != vals::Dspd::HIGH_SPEED {
            FULL_SPEED_LINK.store(true, Ordering::Relaxed);
        }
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

/// Endpoint numbers 1–15 that the core supports in `dir`, by GHWCFG1 (2 bits per endpoint: 0 both directions,
/// 1 IN only, 2 OUT only). The generic driver assumes every endpoint works both ways; this core has one-way endpoints
/// (the vendor firmware and the ROM loader use IN on 1–3 and OUT on 7–9).
fn endpoint_candidates(regs: Otg, dir: Direction) -> impl Iterator<Item = usize> {
    let hwcfg1 = regs.hwcfg1().read();
    (1..crate::USB_ENDPOINTS).filter(move |&i| match (hwcfg1 >> (2 * i)) & 3 {
        0 => true,
        1 => dir == Direction::In,
        2 => dir == Direction::Out,
        _ => false,
    })
}

/// An OUT endpoint of the generic driver that is re-armed with EPENA after every packet. Version 0.4.0 of
/// `embassy-usb-synopsys-otg` only clears NAK after a read; this core (like other newer DWC2 cores) clears EPENA when
/// a transfer completes and then NAKs every further packet. Upstream fixed this later (`arm_out`).
pub struct EndpointOut<'d> {
    inner: <OtgDriver<'d> as embassy_usb_driver::Driver<'d>>::EndpointOut,
    regs: Otg,
}

impl embassy_usb_driver::Endpoint for EndpointOut<'_> {
    fn info(&self) -> &EndpointInfo {
        self.inner.info()
    }

    async fn wait_enabled(&mut self) {
        self.inner.wait_enabled().await
    }
}

impl embassy_usb_driver::EndpointOut for EndpointOut<'_> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        let len = self.inner.read(buf).await?;
        RX_PACKETS.fetch_add(1, Ordering::Relaxed);
        // The generic read has already set DOEPTSIZ for one packet and cleared NAK.
        let index = self.inner.info().addr.index();
        critical_section::with(|_| {
            self.regs.doepctl(index).modify(|w| {
                w.set_epena(true);
                w.set_cnak(true);
            });
        });
        Ok(len)
    }
}

/// Turnaround time for GUSBCFG.TRDT: 9 is ST's value for high speed and safe (slower, not faster) for full speed at
/// 24 MHz, where ST's table gives 8.
pub fn trdt(_speed: vals::Dspd) -> u8 {
    9
}
