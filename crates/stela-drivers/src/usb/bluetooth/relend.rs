//! A lent Bluetooth controller that left the bus (`--bluetooth-relend`):
//! the engine names its IDs ([`await_return`]) when its transport fails, and
//! the next device of those IDs to arrive after boot binds as a Bluetooth
//! controller ([`awaited`]), where every other one is kept unused until the
//! next boot, for the engine to start it and lend it to the guest again.

use core::sync::atomic::{AtomicU32, Ordering};

/// The awaited controller's vendor and product, 0 for none.
static AWAITED: AtomicU32 = AtomicU32::new(0);

fn id_value(vendor: u16, product: u16) -> u32 {
    u32::from(vendor) << 16 | u32::from(product)
}

/// The lent controller with these IDs left the bus: the next to arrive is
/// bound again, replacing any awaited before.
pub fn await_return(vendor: u16, product: u16) {
    AWAITED.store(id_value(vendor, product), Ordering::Relaxed);
}

/// The awaited controller came back, or is awaited no more.
pub fn returned() {
    AWAITED.store(0, Ordering::Relaxed);
}

/// Whether the device whose descriptor is `descriptor` is the awaited
/// controller.
pub fn awaited(descriptor: &[u8; 18]) -> bool {
    let value = id_value(
        u16::from_le_bytes([descriptor[8], descriptor[9]]),
        u16::from_le_bytes([descriptor[10], descriptor[11]]),
    );
    value != 0 && AWAITED.load(Ordering::Relaxed) == value
}

/// The vendor and product of the device whose descriptor is `descriptor`.
pub fn ids(descriptor: &[u8; 18]) -> (u16, u16) {
    (
        u16::from_le_bytes([descriptor[8], descriptor[9]]),
        u16::from_le_bytes([descriptor[10], descriptor[11]]),
    )
}
