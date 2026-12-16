//! Host USB devices lent whole to the guest (`--usb-forward VID:PID`): the
//! probe binds no driver to one (`stela_drivers::usb::forwarding::reserve`),
//! the start claims it from its controller ([`HostForwarded::claim`]), and
//! the guest's hub carries a port for it (`stela_soc::usb::forwarded`),
//! where macOS sees the device's own descriptors and drives it with its own
//! drivers: a keyboard's maker's utility finds its keyboard.
//!
//! Each service turn takes what the guest asked of each device under the
//! devices' lock, runs it on the device under the host drivers' lock
//! (`stela_drivers::usb::forwarding::lend::Lender`), and hands the answers
//! back. A turn that finds the host drivers busy keeps what the guest asked
//! for the next one: the guest's control transfers NAK meanwhile, as a slow
//! device's do.
//!
//! A device that could not be claimed is left to the host's own drivers
//! the next boot, and said so; this boot it is unused, as the probe left it
//! unbound.
//!
//! A lent device that leaves the bus disconnects its guest port, so macOS
//! lets it go, and is awaited back (`stela_drivers::usb::forwarding::
//! await_return`): plugged in again, the probe binds it no class driver,
//! the USB poll claims it again ([`Returned::claim`]), and the service lends
//! it to the same guest port ([`HostForwarded::reattach`]), which connects
//! anew and macOS enumerates it as plugged in. Before, it came back as the
//! host's generic keyboard, and its maker's utility lost it.
use super::{output, parallel, storage::RestoreRoot};
use alloc::{string::String, vec::Vec};
use stela_drivers::{
    bus::dma::DmaAllocator,
    usb::{
        forwarding::lend::{Counters, Lender, Turn},
        xhci,
    },
};
use stela_soc::{machine::UsbForwardedIdentity, usb::Speed};

/// How many lines a device's counters may take in the log: the first ones,
/// then each power of two.
fn worth_a_line(count: u64) -> bool {
    count <= 16 || count.is_power_of_two()
}

/// What the guest's hub is told of `device`: its descriptors as the
/// probe read them, and its speed; `None` for a speed the guest's USB2 hub
/// cannot carry.
pub(super) fn identity(device: &xhci::Device) -> Option<UsbForwardedIdentity> {
    let speed = match device.speed {
        xhci::LOW_SPEED => Speed::Low,
        xhci::FULL_SPEED => Speed::Full,
        xhci::HIGH_SPEED => Speed::High,
        _ => return None,
    };
    Some(UsbForwardedIdentity {
        device: device.descriptor,
        configuration: device.configuration.clone(),
        speed,
    })
}

fn ids(device: &xhci::Device) -> (u16, u16) {
    (
        u16::from_le_bytes([device.descriptor[8], device.descriptor[9]]),
        u16::from_le_bytes([device.descriptor[10], device.descriptor[11]]),
    )
}

struct Lent {
    location: String,
    ids: (u16, u16),
    lender: Lender,
    /// What the guest asked that no turn has run yet.
    pending: Option<Turn>,
    /// The counters the log last named.
    reported: Counters,
    lines: u64,
}

impl Lent {
    fn queue(&mut self, turn: Turn) {
        match &mut self.pending {
            Some(pending) => {
                pending.asks.extend(turn.asks);
                pending.epoch = turn.epoch;
                pending.wanted = turn.wanted;
            }
            None => self.pending = Some(turn),
        }
    }

    /// A line when the counters moved in a way worth one: a refused
    /// request, a halt or a new error.
    fn report(&mut self) {
        let now = self.lender.counters().clone();
        let moved = now.refused != self.reported.refused
            || now.halted != self.reported.halted
            || now.last_error != self.reported.last_error
            || (self.reported.control == 0 && now.control != 0)
            || (self.reported.transfers == 0 && now.transfers != 0);
        if !moved {
            return;
        }
        self.lines += 1;
        if worth_a_line(self.lines) {
            let (vendor, product) = self.ids;
            output::arguments(format_args!(
                "USB FORWARD {vendor:04x}:{product:04x} {} control={} refused={} transfers={} \
                 halted={} dropped={} last_error={}\n",
                self.location,
                now.control,
                now.refused,
                now.transfers,
                now.halted,
                now.dropped,
                now.last_error.as_deref().unwrap_or("-"),
            ));
        }
        self.reported = now;
    }
}

/// A lent device that came back to the host's bus, claimed again.
pub(super) struct Returned {
    ids: (u16, u16),
    location: String,
    name: String,
    claimed: Result<Lender, stela_drivers::block::BlockError>,
}

impl Returned {
    /// Claim `device` from `host` again, as the boot's claim does. Called
    /// in the loader's root with the host drivers' lock held.
    pub(super) fn claim(
        device: xhci::Device,
        host: &mut xhci::Host,
        dma: &mut dyn DmaAllocator,
    ) -> Self {
        let value = device.configuration_value();
        let claimed = host
            .forward_device(device.id)
            .and_then(|owner| Lender::claim(owner, value, dma));
        Self {
            ids: ids(&device),
            location: device.location.clone(),
            name: alloc::format!("{:?}", device.name()),
            claimed,
        }
    }
}

/// The devices lent whole, in the guest hub's port order.
pub(super) struct HostForwarded {
    lent: Vec<Lent>,
    root: u64,
}

impl HostForwarded {
    /// Claims `devices` from `hosts`, at most `room` (the guest hub's ports
    /// left), with their endpoint buffers from `dma`; what the guest's hub
    /// is told of each claimed one, in the same order. Called in the
    /// loader's root with the host drivers' lock held.
    pub(super) fn claim(
        devices: Vec<xhci::Device>,
        hosts: &mut [xhci::Host],
        dma: &mut dyn DmaAllocator,
        room: usize,
        root: u64,
    ) -> (Option<Self>, Vec<UsbForwardedIdentity>) {
        let mut lent = Vec::new();
        let mut identities = Vec::new();
        for device in devices {
            let (vendor, product) = ids(&device);
            let name = device.name();
            if lent.len() == room {
                output::arguments(format_args!(
                    "USB FORWARD {vendor:04x}:{product:04x} {} {name:?} not lent: the guest's \
                     hub has no port left; it stays unused this boot\n",
                    device.location
                ));
                continue;
            }
            let Some(identity) = identity(&device) else {
                output::arguments(format_args!(
                    "USB FORWARD {vendor:04x}:{product:04x} {} {name:?} not lent: the guest's \
                     hub is USB 2 and the device is SuperSpeed; it stays unused this boot\n",
                    device.location
                ));
                continue;
            };
            let value = device.configuration_value();
            let claimed = hosts
                .iter_mut()
                .find_map(|host| host.forward_device(device.id).ok())
                .ok_or(stela_drivers::block::BlockError::Unsupported(
                    "no controller lets the device go",
                ))
                .and_then(|owner| Lender::claim(owner, value, &mut *dma));
            match claimed {
                Ok(lender) => {
                    output::arguments(format_args!(
                        "USB FORWARD {vendor:04x}:{product:04x} {} {name:?} lent whole to the \
                         guest at {:?} speed: macOS drives it with its own drivers\n",
                        device.location, identity.speed
                    ));
                    identities.push(identity);
                    lent.push(Lent {
                        location: device.location.clone(),
                        ids: (vendor, product),
                        lender,
                        pending: None,
                        reported: Counters::default(),
                        lines: 0,
                    });
                }
                Err(error) => output::arguments(format_args!(
                    "USB FORWARD {vendor:04x}:{product:04x} {} {name:?} not lent: {error:?}; it \
                     stays unused this boot\n",
                    device.location
                )),
            }
        }
        let forwarded = (!lent.is_empty()).then_some(Self { lent, root });
        (forwarded, identities)
    }

    /// Lend the devices that came back to the ports they left: each to the
    /// first port of its IDs whose device is gone. One no port awaits, or
    /// one whose claim failed, is said so and dropped.
    pub(super) fn reattach(&mut self, returned: Vec<Returned>, devices: &parallel::Board) {
        for back in returned {
            let (vendor, product) = back.ids;
            let lender = match back.claimed {
                Ok(lender) => lender,
                Err(error) => {
                    output::arguments(format_args!(
                        "USB FORWARD {vendor:04x}:{product:04x} {} {} came back but was not \
                         lent again: {error:?}\n",
                        back.location, back.name
                    ));
                    continue;
                }
            };
            let Some(index) = self
                .lent
                .iter()
                .position(|lent| lent.ids == back.ids && lent.lender.gone())
            else {
                output::arguments(format_args!(
                    "USB FORWARD {vendor:04x}:{product:04x} {} {} came back but no guest port \
                     awaits it\n",
                    back.location, back.name
                ));
                // SAFETY: as in `Drop`: its controller's pages are mapped.
                let _root = unsafe { RestoreRoot::enter(self.root) };
                drop(lender);
                continue;
            };
            let lent = &mut self.lent[index];
            let old = core::mem::replace(&mut lent.lender, lender);
            {
                // SAFETY: as in `Drop`.
                let _root = unsafe { RestoreRoot::enter(self.root) };
                drop(old);
            }
            lent.pending = None;
            lent.location = back.location.clone();
            lent.reported = Counters::default();
            stela_drivers::usb::forwarding::returned(vendor, product);
            devices.serve(|devices| devices.forwarded_reattach(index));
            output::arguments(format_args!(
                "USB FORWARD {vendor:04x}:{product:04x} {} {} came back: lent again to the \
                 guest's same port, which connects anew\n",
                back.location, back.name
            ));
        }
    }

    /// One turn: what the guest asked of each device runs on it, and the
    /// answers go back to the guest.
    pub(super) fn serve(&mut self, devices: &parallel::Board) {
        for (index, lent) in self.lent.iter_mut().enumerate() {
            if let Some(turn) = devices.with(|devices| devices.forwarded_take(index)) {
                lent.queue(turn);
            }
        }
        // SAFETY: the loader root `storage::open` captured, which maps the
        // controllers' registers and DMA pages for the whole run.
        let Some(root) = (unsafe { RestoreRoot::try_enter(self.root) }) else {
            return;
        };
        let answered: Vec<_> = self
            .lent
            .iter_mut()
            .map(|lent| {
                let turn = lent.pending.take().unwrap_or_default();
                lent.lender.serve(turn)
            })
            .collect();
        drop(root);
        for (index, answers) in answered.into_iter().enumerate() {
            // A device that left the bus is awaited back, for its port.
            if answers
                .iter()
                .any(|answer| matches!(answer, stela_drivers::usb::forwarding::lend::Answer::Gone))
            {
                let lent = &self.lent[index];
                let (vendor, product) = lent.ids;
                stela_drivers::usb::forwarding::await_return(vendor, product);
                output::arguments(format_args!(
                    "USB FORWARD {vendor:04x}:{product:04x} {} left the bus: its guest port \
                     disconnects; plugged in again, it is lent again there\n",
                    lent.location
                ));
            }
            if !answers.is_empty() {
                devices.serve(|devices| devices.forwarded_deliver(index, answers));
            }
        }
        for lent in &mut self.lent {
            lent.report();
        }
    }
}

impl Drop for HostForwarded {
    /// The devices are released in the loader's root, where their
    /// controllers' registers and DMA pages are mapped.
    fn drop(&mut self) {
        let lent = core::mem::take(&mut self.lent);
        // SAFETY: as in `serve`; a drop waits for the lock.
        let _root = unsafe { RestoreRoot::enter(self.root) };
        drop(lent);
    }
}
