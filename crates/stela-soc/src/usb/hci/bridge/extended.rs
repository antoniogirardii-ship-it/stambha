//! LE Extended Create Connection (Core 5.0, Vol 4 Part E 7.8.66) for a
//! controller with only LE Create Connection (7.8.12), such as the
//! BCM20702 (Core 4.0).
//!
//! macOS 27's bluetoothd starts every LE connection it initiates, a paired
//! mouse's included, with the extended command, and gives up before
//! sending anything when the controller lacks it ("Could not start
//! auto-connect: STATUS 628", right after "Connecting with ...
//! initPHYs=00000003"; then it clears the Filter Accept List). The guest
//! is shown the command ([`SUPPORTED`]) and the bridge sends it on as the
//! legacy one, with the LE 1M parameters, the only PHY such a controller
//! initiates on. The guest gets the answers of the command it sent: the
//! Command Status of its opcode, and the LE Enhanced Connection Complete
//! when it unmasked it (7.7.65.10), which a Core 5 controller sends for
//! the extended command.

use alloc::vec::Vec;

pub const LE_EXTENDED_CREATE_CONNECTION: u16 = 0x2043;
/// Its Supported Commands bit (Vol 4 Part E 6.27): octet 37, bit 7.
pub const SUPPORTED: (usize, u8) = (37, 7);

const RESET: u16 = 0x0c03;
const LE_SET_EVENT_MASK: u16 = 0x2001;
const LE_CREATE_CONNECTION: u16 = 0x200d;
const COMMAND_STATUS: u8 = 0x0f;
const LE_META: u8 = 0x3e;
const LE_CONNECTION_COMPLETE: u8 = 0x01;
const LE_ENHANCED_CONNECTION_COMPLETE: u8 = 0x0a;
/// LE Event Mask bit of the LE Enhanced Connection Complete event.
const MASK_ENHANCED: u64 = 1 << 9;
/// The LE event mask a controller starts with (7.8.1): bits 0 to 4.
const DEFAULT_LE_EVENT_MASK: u64 = 0x1f;
const INVALID_PARAMETERS: u8 = 0x12;
const UNSUPPORTED_FEATURE: u8 = 0x11;
/// The LE 1M PHY's bit of Initiating_PHYs.
const PHY_1M: u8 = 1 << 0;
/// The PHYs Initiating_PHYs may name: 1M, 2M and Coded.
const PHYS: u8 = 0b111;
/// Each named PHY's parameters: scan interval and window, connection
/// interval minimum and maximum, latency, supervision timeout, CE lengths.
const PER_PHY: usize = 16;

/// What the bridge does with a command the guest sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// It goes on as it is.
    Pass,
    /// It goes on as this packet instead.
    Translated(Vec<u8>),
    /// The guest gets this event, and nothing goes on.
    Refused(Vec<u8>),
}

#[derive(Debug, Clone, Copy)]
pub struct Extended {
    /// The guest's LE event mask.
    le_event_mask: u64,
    /// A translated command's Command Status has yet to come.
    status: bool,
    /// A translated command initiates, until its connection's complete.
    initiating: bool,
}

impl Default for Extended {
    fn default() -> Self {
        Self {
            le_event_mask: DEFAULT_LE_EVENT_MASK,
            status: false,
            initiating: false,
        }
    }
}

impl Extended {
    /// After an HCI Reset.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The guest's `packet` (an HCI command).
    pub fn command(&mut self, packet: &[u8]) -> Command {
        let Some((opcode, p)) = split(packet) else {
            return Command::Pass;
        };
        match opcode {
            RESET => {
                self.reset();
                Command::Pass
            }
            LE_SET_EVENT_MASK => {
                if let Ok(mask) = <[u8; 8]>::try_from(p) {
                    self.le_event_mask = u64::from_le_bytes(mask);
                }
                Command::Pass
            }
            LE_EXTENDED_CREATE_CONNECTION => match legacy(p) {
                Ok(parameters) => {
                    self.status = true;
                    self.initiating = true;
                    let mut packet = LE_CREATE_CONNECTION.to_le_bytes().to_vec();
                    packet.push(parameters.len() as u8);
                    packet.extend_from_slice(&parameters);
                    Command::Translated(packet)
                }
                Err(status) => Command::Refused(command_status(status, opcode)),
            },
            _ => Command::Pass,
        }
    }

    /// An event for the guest, as the command it sent would have had it.
    pub fn event(&mut self, mut event: Vec<u8>) -> Vec<u8> {
        match event.as_slice() {
            [COMMAND_STATUS, 4, status, _, low, high]
                if self.status && u16::from_le_bytes([*low, *high]) == LE_CREATE_CONNECTION =>
            {
                self.status = false;
                if *status != 0 {
                    self.initiating = false;
                }
                event[4..6].copy_from_slice(&LE_EXTENDED_CREATE_CONNECTION.to_le_bytes());
                event
            }
            // Subevent, status, handle, role, peer type and address,
            // interval, latency, timeout, clock accuracy.
            [LE_META, 19, LE_CONNECTION_COMPLETE, ..] if self.initiating && event.len() == 21 => {
                self.initiating = false;
                if self.le_event_mask & MASK_ENHANCED == 0 {
                    return event;
                }
                // The local and peer resolvable private addresses go after
                // the peer's: none, as the controller resolves none.
                let mut enhanced = Vec::with_capacity(33);
                enhanced.extend_from_slice(&[LE_META, 31, LE_ENHANCED_CONNECTION_COMPLETE]);
                enhanced.extend_from_slice(&event[3..14]);
                enhanced.extend_from_slice(&[0; 12]);
                enhanced.extend_from_slice(&event[14..]);
                enhanced
            }
            _ => event,
        }
    }
}

fn split(packet: &[u8]) -> Option<(u16, &[u8])> {
    let [low, high, length, ref p @ ..] = *packet else {
        return None;
    };
    (p.len() == usize::from(length)).then_some((u16::from_le_bytes([low, high]), p))
}

/// LE Create Connection's parameters for LE Extended Create Connection's
/// `p`, or the status refusing them.
fn legacy(p: &[u8]) -> Result<Vec<u8>, u8> {
    // Filter policy, own address type, peer address type and address,
    // Initiating_PHYs, then each named PHY's parameters.
    let [
        filter,
        own,
        peer_type,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        phys,
        ref sets @ ..,
    ] = *p
    else {
        return Err(INVALID_PARAMETERS);
    };
    if phys == 0 || phys & !PHYS != 0 || sets.len() != PER_PHY * phys.count_ones() as usize {
        return Err(INVALID_PARAMETERS);
    }
    if phys & PHY_1M == 0 {
        return Err(UNSUPPORTED_FEATURE);
    }
    // The 1M PHY's parameters come first.
    let set = &sets[..PER_PHY];
    let mut legacy = Vec::with_capacity(25);
    legacy.extend_from_slice(&set[0..4]);
    legacy.extend_from_slice(&[filter, peer_type, a0, a1, a2, a3, a4, a5, own]);
    legacy.extend_from_slice(&set[4..16]);
    Ok(legacy)
}

fn command_status(status: u8, opcode: u16) -> Vec<u8> {
    let [low, high] = opcode.to_le_bytes();
    alloc::vec![COMMAND_STATUS, 4, status, 1, low, high]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LE Extended Create Connection with the 1M and 2M PHYs, as macOS 27
    /// sends it (initPHYs=00000003), to a random address in the accept list.
    fn extended() -> Vec<u8> {
        let mut p = alloc::vec![0x01, 0x00, 0x01, 0x82, 0xaa, 0xbb, 0x60, 0xea, 0xec, 0x03];
        // 1M: scan 0x01e0/0x0030, interval 6-12, latency 0, timeout 0x24, CE 2-12.
        p.extend_from_slice(&[
            0xe0, 0x01, 0x30, 0x00, 6, 0, 12, 0, 0, 0, 0x24, 0, 2, 0, 12, 0,
        ]);
        // 2M: other values, never sent on.
        p.extend_from_slice(&[0x99; 16]);
        let mut packet = LE_EXTENDED_CREATE_CONNECTION.to_le_bytes().to_vec();
        packet.push(p.len() as u8);
        packet.extend_from_slice(&p);
        packet
    }

    #[test]
    fn the_extended_command_goes_on_as_the_legacy_one_with_the_1m_parameters() {
        let mut ext = Extended::default();
        let Command::Translated(packet) = ext.command(&extended()) else {
            panic!("not translated");
        };
        assert_eq!(
            packet,
            [
                0x0d, 0x20, 25, // LE Create Connection
                0xe0, 0x01, 0x30, 0x00, // scan interval and window
                0x01, 0x01, 0x82, 0xaa, 0xbb, 0x60, 0xea, 0xec, // filter, peer
                0x00, // own address type
                6, 0, 12, 0, 0, 0, 0x24, 0, 2, 0, 12, 0,
            ]
        );
    }

    #[test]
    fn its_answers_are_those_of_the_command_the_guest_sent() {
        let mut ext = Extended::default();
        // bluetoothd's LE event mask (Enhanced Connection Complete on).
        assert_eq!(
            ext.command(&[
                0x01, 0x20, 8, 0x7f, 0xfa, 0x86, 0x3f, 0xff, 0xfb, 0x8f, 0x80
            ]),
            Command::Pass
        );
        ext.command(&extended());
        assert_eq!(
            ext.event(alloc::vec![0x0f, 4, 0, 1, 0x0d, 0x20]),
            [0x0f, 4, 0, 1, 0x43, 0x20]
        );
        let mut complete = alloc::vec![
            0x3e, 19, 0x01, 0, 0x40, 0x00, 0, 1, 0x82, 0xaa, 0xbb, 0x60, 0xea, 0xec
        ];
        complete.extend_from_slice(&[9, 0, 0, 0, 0x24, 0, 0]);
        let enhanced = ext.event(complete);
        assert_eq!(enhanced.len(), 33);
        assert_eq!(enhanced[..3], [0x3e, 31, 0x0a]);
        assert_eq!(
            enhanced[3..14],
            [0, 0x40, 0x00, 0, 1, 0x82, 0xaa, 0xbb, 0x60, 0xea, 0xec]
        );
        assert_eq!(enhanced[14..26], [0; 12]);
        assert_eq!(enhanced[26..], [9, 0, 0, 0, 0x24, 0, 0]);
        // A later connection, not the translated command's, is left alone.
        let mut later = alloc::vec![0x3e, 19, 0x01, 0, 0x41, 0x00, 1, 0, 1, 2, 3, 4, 5, 6];
        later.extend_from_slice(&[9, 0, 0, 0, 0x24, 0, 0]);
        assert_eq!(ext.event(later.clone()), later);
    }

    #[test]
    fn a_legacy_connection_complete_stays_one_when_the_enhanced_event_is_masked() {
        let mut ext = Extended::default();
        ext.command(&extended());
        ext.event(alloc::vec![0x0f, 4, 0, 1, 0x0d, 0x20]);
        let mut complete = alloc::vec![0x3e, 19, 0x01, 0, 0x40, 0x00, 0, 1, 1, 2, 3, 4, 5, 6];
        complete.extend_from_slice(&[9, 0, 0, 0, 0x24, 0, 0]);
        assert_eq!(ext.event(complete.clone()), complete);
    }

    #[test]
    fn a_refused_translation_ends_the_initiation() {
        let mut ext = Extended::default();
        ext.command(&[0x01, 0x20, 8, 0xff, 0x03, 0, 0, 0, 0, 0, 0]);
        ext.command(&extended());
        assert_eq!(
            ext.event(alloc::vec![0x0f, 4, 0x0c, 1, 0x0d, 0x20]),
            [0x0f, 4, 0x0c, 1, 0x43, 0x20]
        );
        let mut complete = alloc::vec![0x3e, 19, 0x01, 0, 0x40, 0x00, 0, 1, 1, 2, 3, 4, 5, 6];
        complete.extend_from_slice(&[9, 0, 0, 0, 0x24, 0, 0]);
        assert_eq!(ext.event(complete.clone()), complete);
    }

    #[test]
    fn malformed_or_coded_only_commands_are_refused() {
        let mut ext = Extended::default();
        let mut coded = extended();
        coded[3 + 9] = 0b100;
        coded.truncate(3 + 10 + 16);
        coded[2] = 26;
        assert_eq!(
            ext.command(&coded),
            Command::Refused(alloc::vec![0x0f, 4, 0x11, 1, 0x43, 0x20])
        );
        let mut short = extended();
        short.pop();
        short[2] -= 1;
        assert_eq!(
            ext.command(&short),
            Command::Refused(alloc::vec![0x0f, 4, 0x12, 1, 0x43, 0x20])
        );
        // Other commands pass.
        assert_eq!(ext.command(&[0x0d, 0x20, 0]), Command::Pass);
    }
}
