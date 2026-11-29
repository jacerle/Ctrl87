//! `embassy-usb` driver for the Sagitta's DWC2 core: the generic `embassy-usb-synopsys-otg` driver plus the core
//! reset and PHY configuration that a chip HAL normally does before the first bus poll.

use embassy_usb::driver::{
    self as embassy_usb_driver, Endpoint as _, EndpointAddress, EndpointAllocError, EndpointError, EndpointInfo,
    Direction, EndpointType, Event, Unsupported,
};
use embassy_usb_synopsys_otg::otg_v1::{Otg, vals};
use embassy_usb_synopsys_otg::{
    Bus as OtgBus, Config as OtgConfig, Driver as OtgDriver, OtgInstance, PhyType, StateStorage, on_interrupt,
};

use crate::{USB_ENDPOINTS, soc};

use core::cell::UnsafeCell;
use core::future::{Future, poll_fn};
use core::mem::MaybeUninit;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::task::Poll;

/// OUT packets received on non-control endpoints since start (diagnostics for the console).
pub static RX_PACKETS: AtomicU32 = AtomicU32::new(0);
/// The host has reset the bus since the session started or USB power was lost.
pub static USB_RESET: AtomicBool = AtomicBool::new(false);
/// The USB bus is suspended.
pub static SUSPENDED: AtomicBool = AtomicBool::new(false);
/// The host enumerated the device at full speed although high speed was offered (a full-speed hub, dock or KVM). The
/// descriptors were built for high speed (512-byte bulk packets are invalid at full speed), so the session has to be
/// rebuilt for full speed.
pub static FULL_SPEED_LINK: AtomicBool = AtomicBool::new(false);

/// A request to the next start to offer full speed only (`full_speed_at_next_start`), kept across a reset in SRAM
/// that nothing clears (`.noinit`, link.x): a magic word and its complement, so that leftovers do not count.
struct NextStart(UnsafeCell<MaybeUninit<[u32; 2]>>);

// SAFETY: one hart; only start-up and the end of a run touch it.
unsafe impl Sync for NextStart {}

#[unsafe(link_section = ".noinit.usb")]
static NEXT_START: NextStart = NextStart(UnsafeCell::new(MaybeUninit::uninit()));

const FULL_SPEED_MAGIC: u32 = 0x4653_4C4B; // "FSLK"

/// For an application whose USB stack is built once (RMK), so that it cannot rebuild its session for a full-speed link
/// as M3 does: ask the next start, after `soc::system_reset`, to offer full speed only. A power-off loses the request.
pub fn full_speed_at_next_start() {
    // SAFETY: the slot is ours; volatile so that the write is not dropped before the reset, which cleans the data cache.
    unsafe { NEXT_START.0.get().cast::<[u32; 2]>().write_volatile([FULL_SPEED_MAGIC, !FULL_SPEED_MAGIC]) };
}

/// At start-up: whether the previous run asked for full speed (`full_speed_at_next_start`). Clears the request (also
/// in SRAM, for a later watchdog reset), so the start after this one offers high speed again.
pub fn take_full_speed_request() -> bool {
    let slot = NEXT_START.0.get().cast::<[u32; 2]>();
    // SAFETY: the slot is ours, and any bit pattern is a valid `[u32; 2]`.
    let words = unsafe { slot.read_volatile() };
    // SAFETY: as above.
    unsafe { slot.write_volatile([0, 0]) };
    soc::dcache_clean(slot as usize, size_of::<[u32; 2]>());
    words == [FULL_SPEED_MAGIC, !FULL_SPEED_MAGIC]
}

pub struct Driver<'d> {
    inner: OtgDriver<'d>,
    regs: Otg,
    high_speed: bool,
}

/// The DWC2 register block.
pub fn regs() -> Otg {
    // SAFETY: the DWC2 register block of this SoC.
    unsafe { Otg::from_ptr(soc::USB_OTG as *mut ()) }
}

/// No interrupts are enabled: run the driver's interrupt handler on every pass of the polling loop. Runs for ever.
pub async fn poll_interrupts(state: &StateStorage<USB_ENDPOINTS>) {
    let regs = regs();
    poll_fn(|cx| {
        // SAFETY: the only caller; the driver expects this to run whenever the core may have pending interrupts.
        unsafe { on_interrupt(regs, &state.as_state()) };
        cx.waker().wake_by_ref();
        Poll::<()>::Pending
    })
    .await
}

impl<'d> Driver<'d> {
    /// Run the USB prelude (clock, pins, PHY wrapper) and create the driver. `state` must not have been used by an
    /// earlier driver. With `high_speed` false the bus is forced to full speed through the high-speed PHY. High speed
    /// needs the AHB clock at 30 MHz or more, so it is only offered after the switch to 160 MHz.
    pub fn new(state: &'d StateStorage<USB_ENDPOINTS>, ep_out_buffer: &'d mut [u8], high_speed: bool) -> Self {
        USB_RESET.store(false, Ordering::Relaxed);
        SUSPENDED.store(false, Ordering::Relaxed);
        soc::usb_prelude();
        let regs = regs();
        let instance = OtgInstance {
            regs,
            state: state.as_state(),
            fifo_depth_words: soc::usb_fifo_words(),
            phy_type: PhyType::InternalHighSpeed,
            extra_rx_fifo_words: 30,
            calculate_trdt_fn: trdt,
        };
        Self { inner: OtgDriver::new(ep_out_buffer, instance, OtgConfig::default()), regs, high_speed }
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
    type ControlPipe = ControlPipe<'d>;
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
        (
            Bus { inner: bus, regs: self.regs, inited: false, high_speed: self.high_speed },
            ControlPipe { inner: pipe, regs: self.regs },
        )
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
        USB_RESET.store(false, Ordering::Relaxed);
        SUSPENDED.store(false, Ordering::Relaxed);
        self.inner.disable().await
    }

    async fn poll(&mut self) -> Event {
        let first = !self.inited;
        if first {
            self.init();
            self.inited = true;
        }
        let regs = self.regs;
        let event = {
            let mut inner = pin!(self.inner.poll());
            poll_fn(|cx| {
                // Before the generic driver handles a bus reset (it reconfigures the endpoints but cannot stop a
                // transfer that is still queued, see `abort_in_endpoint`).
                if regs.gintsts().read().usbrst() {
                    for index in core::iter::once(0).chain(endpoint_candidates(regs, Direction::In)) {
                        if regs.diepctl(index).read().epena() {
                            abort_in_endpoint(regs, index);
                            flush_tx_fifo(regs, regs.diepctl(index).read().txfnum());
                            log_usb(format_args!("reset: stopped the transfer queued on IN {index}"));
                        }
                    }
                    // A suspend from before the reset no longer applies; reported after the reset, it would make
                    // `embassy-usb` wait for a resume instead of answering the enumeration.
                    regs.gintsts().write(|w| w.set_usbsusp(true));
                }
                inner.as_mut().poll(cx)
            })
            .await
        };
        // The generic driver returns `Reset` once the speed is known (ENUMDNE).
        let full_speed = self.regs.dsts().read().enumspd() != vals::Dspd::HIGH_SPEED;
        match event {
            Event::Reset => {
                USB_RESET.store(true, Ordering::Relaxed);
                SUSPENDED.store(false, Ordering::Relaxed);
                log_usb(format_args!("bus reset, {} speed", if full_speed { "full" } else { "high" }));
            }
            Event::Suspend => {
                SUSPENDED.store(true, Ordering::Relaxed);
                log_usb(format_args!("suspend"));
            }
            Event::Resume => {
                SUSPENDED.store(false, Ordering::Relaxed);
                log_usb(format_args!("resume"));
            }
            Event::PowerRemoved => {
                USB_RESET.store(false, Ordering::Relaxed);
                SUSPENDED.store(false, Ordering::Relaxed);
            }
            Event::PowerDetected => {}
        }
        if self.high_speed && matches!(event, Event::Reset) && full_speed {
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
        // The generic driver sets SNAK and EPDIS together, which leaves EPENA set; it then flushes the FIFO.
        if ep_addr.direction() == Direction::In && self.regs.diepctl(ep_addr.index()).read().epena() {
            abort_in_endpoint(self.regs, ep_addr.index());
        }
        self.inner.endpoint_set_enabled(ep_addr, enabled)
    }

    fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        if stalled && ep_addr.direction() == Direction::In && self.regs.diepctl(ep_addr.index()).read().epena() {
            abort_in_endpoint(self.regs, ep_addr.index());
            flush_tx_fifo(self.regs, self.regs.diepctl(ep_addr.index()).read().txfnum());
        }
        self.inner.endpoint_set_stalled(ep_addr, stalled)
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_stalled(ep_addr)
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        log_usb(format_args!("remote wake-up"));
        let result = self.inner.remote_wakeup().await;
        // The core raises no resume interrupt for its own resume signalling (on the keyboard, 2026-11-27: no `usb:
        // resume` after `usb: remote wake-up`), so `poll` never sees a `Resume` here, and `SUSPENDED` would stay set
        // with the host active again: the idle sleep (`app::power`) would then slow the clocks under a high-speed link.
        if result.is_ok() {
            SUSPENDED.store(false, Ordering::Relaxed);
        }
        result
    }
}

/// Log a USB event with the time since start in milliseconds.
fn log_usb(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let mut l = crate::console::Line::new();
    let ms = crate::rt::mtime() / (crate::rt::mtime_hz() / 1000).max(1) as u64;
    let _ = write!(l, "[{ms} ms] usb: {args}");
    crate::console::log_line(&l);
}

/// Wait up to about 10 ms for `cond`.
fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
    let start = crate::rt::mcycle();
    let limit = crate::rt::sysclk_hz() / 100;
    while crate::rt::mcycle().wrapping_sub(start) < limit {
        if cond() {
            return true;
        }
    }
    cond()
}

/// Stop a transfer that is queued on an IN endpoint (EPENA set), like upstream's `abort_in_endpoint` (fixed after
/// 0.4.0). The core obeys EPDIS only once the NAK is effective; writing 0 to EPENA does nothing. Without this, a report
/// that was queued while the bus was suspended stays queued through the host's reset: the endpoint NAKs for ever and
/// every later write waits for EPENA to clear (seen on the keyboard after a resume with a reset, 2026-11-13). The data
/// stays in the FIFO; the caller flushes it if needed.
fn abort_in_endpoint(regs: Otg, index: usize) {
    let ctl = regs.diepctl(index);
    let int = regs.diepint(index);
    ctl.modify(|w| w.set_snak(true));
    wait_for(|| int.read().inepne());
    ctl.modify(|w| {
        w.set_snak(true);
        w.set_epdis(true);
    });
    wait_for(|| int.read().epdisd());
    int.write(|w| {
        w.set_epdisd(true);
        w.set_inepne(true);
    });
}

fn flush_tx_fifo(regs: Otg, txfnum: u8) {
    regs.grstctl().write(|w| {
        w.set_txfflsh(true);
        w.set_txfnum(txfnum);
    });
    wait_for(|| !regs.grstctl().read().txfflsh());
}

/// Endpoint numbers 1–15 that the core supports in `dir`, by GHWCFG2 (NUMDEVEPS, bits 13:10: the highest endpoint
/// number, 12 on this core) and GHWCFG1 (2 bits per endpoint: 0 both directions, 1 IN only, 2 OUT only). The generic
/// driver assumes every endpoint works both ways; this core has one-way endpoints (the vendor firmware and the ROM
/// loader use IN on 1–3 and OUT on 7–9).
fn endpoint_candidates(regs: Otg, dir: Direction) -> impl Iterator<Item = usize> {
    let hwcfg1 = regs.hwcfg1().read();
    let last = (regs.hwcfg2().read().0 >> 10 & 0xF) as usize;
    (1..=last.min(USB_ENDPOINTS - 1)).filter(move |&i| match (hwcfg1 >> (2 * i)) & 3 {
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

/// The control pipe of the generic driver, with every stage that waits for the host ended by a bus reset, like
/// upstream's `abort_on_new_setup_or_reset` (fixed after 0.4.0). `embassy-usb` does not poll the bus during a control
/// transfer, so a stage that waits for ever (EP0's EPENA survives the reset; an OUT packet never comes) keeps the
/// reset from being handled: the device then ignores its default address until power is removed. Seen on the
/// keyboard when the host reset the bus repeatedly after a resume from S3 (2026-11-13). Upstream also ends a stage on
/// a new SETUP; that flag is private in 0.4.0, and the host resets the bus when its request times out.
pub struct ControlPipe<'d> {
    inner: <OtgDriver<'d> as embassy_usb_driver::Driver<'d>>::ControlPipe,
    regs: Otg,
}

async fn abort_on_reset<T>(regs: Otg, stage: impl Future<Output = Result<T, EndpointError>>) -> Result<T, EndpointError> {
    let mut stage = pin!(stage);
    poll_fn(|cx| {
        // Checked first, so that a stage does not start a transfer after a reset; `Bus::poll` clears USBRST.
        if regs.gintsts().read().usbrst() {
            log_usb(format_args!("bus reset during a control transfer: stage ended"));
            return Poll::Ready(Err(EndpointError::Disabled));
        }
        stage.as_mut().poll(cx)
    })
    .await
}

impl embassy_usb_driver::ControlPipe for ControlPipe<'_> {
    fn max_packet_size(&self) -> usize {
        self.inner.max_packet_size()
    }

    async fn setup(&mut self) -> [u8; 8] {
        self.inner.setup().await
    }

    async fn data_out(&mut self, buf: &mut [u8], first: bool, last: bool) -> Result<usize, EndpointError> {
        abort_on_reset(self.regs, self.inner.data_out(buf, first, last)).await
    }

    async fn data_in(&mut self, data: &[u8], first: bool, last: bool) -> Result<(), EndpointError> {
        abort_on_reset(self.regs, self.inner.data_in(data, first, last)).await
    }

    async fn accept(&mut self) {
        let inner = &mut self.inner;
        let _ = abort_on_reset(self.regs, async {
            inner.accept().await;
            Ok(())
        })
        .await;
    }

    async fn reject(&mut self) {
        self.inner.reject().await
    }

    async fn accept_set_address(&mut self, addr: u8) {
        let inner = &mut self.inner;
        let _ = abort_on_reset(self.regs, async {
            inner.accept_set_address(addr).await;
            Ok(())
        })
        .await;
    }
}

/// Turnaround time for GUSBCFG.TRDT: 9 is ST's value for high speed and safe (slower, not faster) for full speed at
/// 24 MHz, where ST's table gives 8.
pub fn trdt(_speed: vals::Dspd) -> u8 {
    9
}
