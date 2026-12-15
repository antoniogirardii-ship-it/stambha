//! `--bluetooth-autoconnect`, an experiment, off unless asked: the bridge
//! connects an LE device the guest means to connect.
//!
//! bluetoothd 26B123 on this board never sends LE Create Connection. To
//! connect an LE device it adds it to the accept list (LE Add Device To
//! Filter Accept List, 7.8.16), clears the list 38 ms later and starts
//! Apple's multi-core scan with one core more (core 2, active); then it
//! waits (0.6.6 test of 2026-12-15: an MX Master, three times in three
//! minutes). An Apple controller seems to connect such a device itself;
//! a host controller only scans. So, with the option, the device the guest
//! last added is wanted for [`WANTED_SECONDS`]: when the controller reports
//! a connectable advertisement of it (ADV_IND or ADV_DIRECT_IND), the
//! bridge stops the controller's scan and runs LE Create Connection
//! itself (7.8.12). Its LE Connection Complete reaches the guest as any
//! controller's does and the bridge carries the connection's data; a
//! connection that fails or does not come in [`CONNECT_SECONDS`]
//! (cancelled, 7.8.13) never reaches the guest. Either way the guest's
//! scan runs on again as it was. Whether bluetoothd takes a connection it
//! did not ask for is what the experiment tells.
use super::policy::ChipCommand;
use crate::counter::FREQUENCY_HZ;
use alloc::vec::Vec;

/// LE Add Device To Filter Accept List, LE Create Connection and its
/// Cancel (7.8.16, 7.8.12, 7.8.13).
pub const ACCEPT_LIST_ADD: u16 = 0x2011;
pub const CREATE_CONNECTION: u16 = 0x200d;
pub const CREATE_CONNECTION_CANCEL: u16 = 0x200e;
/// How long the device the guest added is wanted.
pub const WANTED_SECONDS: u64 = 60;
/// How long the controller may take to connect it.
pub const CONNECT_SECONDS: u64 = 10;

const LE_META: u8 = 0x3e;
const ADVERTISING_REPORT: u8 = 0x02;
const ADV_IND: u8 = 0x00;
const ADV_DIRECT_IND: u8 = 0x01;

/// An LE device: its address type and address, in HCI order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub kind: u8,
    pub address: [u8; 6],
}

/// What the experiment did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    pub wanted: u64,
    pub attempts: u64,
    pub connected: u64,
    pub failed: u64,
}

/// The bridge's state for the option.
#[derive(Debug, Clone, Default)]
pub struct Autoconnect {
    pub enabled: bool,
    wanted: Option<(Peer, u64)>,
    /// The connection the controller is making, since when.
    connecting: Option<(Peer, u64)>,
    /// Whether its cancel went to the controller.
    pub cancelled: bool,
    pub counters: Counters,
}

impl Autoconnect {
    /// The guest's command `packet` at `now`: an accept-list addition
    /// makes its device the wanted one.
    pub fn guest_command(&mut self, packet: &[u8], now: u64) {
        if !self.enabled || u16::from_le_bytes([packet[0], packet[1]]) != ACCEPT_LIST_ADD {
            return;
        }
        let [_, _, 7, kind, ref address @ ..] = *packet else {
            return;
        };
        let Ok(address) = address.try_into() else {
            return;
        };
        self.wanted = Some((
            Peer { kind, address },
            now.saturating_add(WANTED_SECONDS * FREQUENCY_HZ),
        ));
        self.counters.wanted += 1;
    }

    /// The wanted device, if `event` (an LE Advertising Report, as the
    /// guest gets it) holds a connectable advertisement of it and no
    /// connection is being made.
    pub fn heard(&self, event: &[u8], now: u64) -> Option<Peer> {
        let (wanted, until) = self.wanted?;
        if self.connecting.is_some() || now > until {
            return None;
        }
        let [LE_META, _, ADVERTISING_REPORT, count, ref reports @ ..] = *event else {
            return None;
        };
        let mut rest = reports;
        for _ in 0..count {
            // Event type, address type, address, data length, data, RSSI.
            let [kind, address_type, ref after @ ..] = *rest else {
                return None;
            };
            let (address, after) = after.split_at_checked(6)?;
            let (&length, after) = after.split_first()?;
            let after = after.get(usize::from(length) + 1..)?;
            if matches!(kind, ADV_IND | ADV_DIRECT_IND)
                && address_type == wanted.kind
                && address == wanted.address
            {
                return Some(wanted);
            }
            rest = after;
        }
        None
    }

    /// The controller is connecting `peer` from `now`.
    pub fn connecting(&mut self, peer: Peer, now: u64) {
        self.connecting = Some((peer, now));
        self.cancelled = false;
        self.counters.attempts += 1;
    }

    /// Whether the connection being made is past its time and not yet
    /// cancelled.
    pub fn overdue(&self, now: u64) -> bool {
        self.connecting.is_some_and(|(_, since)| {
            !self.cancelled && now.saturating_sub(since) > CONNECT_SECONDS * FREQUENCY_HZ
        })
    }

    /// An LE Connection Complete of `peer` with `status`: whether it ends
    /// the bridge's own connection, and then whether the guest gets it.
    pub fn completed(&mut self, peer: Option<Peer>, status: u8) -> Option<bool> {
        let (making, _) = self.connecting?;
        // A cancel's completion names no peer (7.8.13: zeroes).
        if peer.is_some_and(|p| p != making) && status == 0 {
            return None;
        }
        self.connecting = None;
        self.cancelled = false;
        if status == 0 {
            self.wanted = None;
            self.counters.connected += 1;
            Some(true)
        } else {
            self.counters.failed += 1;
            Some(false)
        }
    }

    /// The guest's or the controller's reset: nothing is wanted.
    pub fn reset(&mut self) {
        self.wanted = None;
        self.connecting = None;
        self.cancelled = false;
    }
}

/// LE Create Connection of `peer`: a 60 ms interval and 30 ms window, no
/// accept list, the controller's public address, connection intervals of
/// 7.5 to 15 ms (an HID device's), no latency, a 5 s supervision timeout.
pub fn create_connection(peer: Peer) -> ChipCommand {
    let mut p: Vec<u8> = alloc::vec![0x60, 0x00, 0x30, 0x00, 0, peer.kind];
    p.extend_from_slice(&peer.address);
    p.extend_from_slice(&[0, 0x06, 0x00, 0x0c, 0x00, 0, 0, 0xf4, 0x01, 0, 0, 0, 0]);
    ChipCommand::new(CREATE_CONNECTION, &p)
}

/// LE Create Connection Cancel.
pub fn cancel() -> ChipCommand {
    ChipCommand::new(CREATE_CONNECTION_CANCEL, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUSE: [u8; 6] = [0x82, 0x11, 0x22, 0x60, 0xea, 0xec];

    fn added(kind: u8) -> Vec<u8> {
        let mut packet = alloc::vec![0x11, 0x20, 7, kind];
        packet.extend_from_slice(&MOUSE);
        packet
    }

    fn report(kind: u8, address_type: u8, address: [u8; 6]) -> Vec<u8> {
        let mut p = alloc::vec![ADVERTISING_REPORT, 1, kind, address_type];
        p.extend_from_slice(&address);
        p.extend_from_slice(&[3, 0x02, 0x01, 0x06, 0xc4]);
        let mut event = alloc::vec![LE_META, p.len() as u8];
        event.extend_from_slice(&p);
        event
    }

    #[test]
    fn nothing_is_wanted_without_the_option() {
        let mut a = Autoconnect::default();
        a.guest_command(&added(1), 0);
        assert_eq!(a.heard(&report(ADV_IND, 1, MOUSE), 1), None);
    }

    #[test]
    fn a_connectable_advertisement_of_the_added_device_is_heard() {
        let mut a = Autoconnect {
            enabled: true,
            ..Autoconnect::default()
        };
        a.guest_command(&added(1), 0);
        let peer = Peer {
            kind: 1,
            address: MOUSE,
        };
        assert_eq!(a.heard(&report(ADV_IND, 1, MOUSE), 1), Some(peer));
        assert_eq!(a.heard(&report(ADV_DIRECT_IND, 1, MOUSE), 1), Some(peer));
        // A scan response, another address type or device, or too late.
        assert_eq!(a.heard(&report(0x04, 1, MOUSE), 1), None);
        assert_eq!(a.heard(&report(ADV_IND, 0, MOUSE), 1), None);
        assert_eq!(a.heard(&report(ADV_IND, 1, [1; 6]), 1), None);
        let late = WANTED_SECONDS * FREQUENCY_HZ + 1;
        assert_eq!(a.heard(&report(ADV_IND, 1, MOUSE), late), None);
    }

    #[test]
    fn a_connection_that_comes_reaches_the_guest_and_one_that_fails_does_not() {
        let mut a = Autoconnect {
            enabled: true,
            ..Autoconnect::default()
        };
        a.guest_command(&added(1), 0);
        let peer = a.heard(&report(ADV_IND, 1, MOUSE), 1).unwrap();
        a.connecting(peer, 1);
        assert_eq!(
            a.heard(&report(ADV_IND, 1, MOUSE), 2),
            None,
            "one at a time"
        );
        assert!(!a.overdue(CONNECT_SECONDS * FREQUENCY_HZ));
        assert!(a.overdue(CONNECT_SECONDS * FREQUENCY_HZ + 2));
        assert_eq!(a.completed(None, 0x02), Some(false));
        assert_eq!(a.completed(Some(peer), 0), None, "no longer being made");
        let peer = a.heard(&report(ADV_IND, 1, MOUSE), 3).unwrap();
        a.connecting(peer, 3);
        assert_eq!(a.completed(Some(peer), 0), Some(true));
        assert_eq!(a.heard(&report(ADV_IND, 1, MOUSE), 4), None, "connected");
        assert_eq!(
            a.counters,
            Counters {
                wanted: 1,
                attempts: 2,
                connected: 1,
                failed: 1
            }
        );
    }

    #[test]
    fn the_connection_command_names_the_device() {
        let command = create_connection(Peer {
            kind: 1,
            address: MOUSE,
        });
        let bytes = command.bytes();
        assert_eq!(&bytes[..3], &[0x0d, 0x20, 25]);
        assert_eq!(bytes[3 + 5], 1);
        assert_eq!(&bytes[3 + 6..3 + 12], &MOUSE);
        assert_eq!(bytes.len(), 3 + 25);
    }
}
