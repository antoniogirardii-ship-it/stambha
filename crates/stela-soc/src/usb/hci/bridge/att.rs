//! The attribute protocol of a lent LE connection, in the pairing log
//! (`att:`), so the boot log shows how a Bluetooth LE mouse or keyboard
//! reports: macOS's discovery of the peer's services (each request and
//! response, their bytes in hex), the Report Map a HID peripheral answers
//! with, the Client Characteristic Configuration writes that turn its
//! reports on, and a few of the reports it then notifies, per attribute.
//!
//! The host's pointer is drawn at the display's rate only for a mouse the
//! host reads (`crate::dcp::host_cursor`); a mouse lent to macOS over
//! Bluetooth moves macOS's own, late, pointer. These lines are what a
//! host-side reading of such a mouse's reports is written from.
//!
//! What a HID peripheral notifies is its input: pointer motion, buttons,
//! keys. Only the first [`SAMPLES`] notifications of each attribute are
//! logged, then a count at each fourfold, so typing on a keyboard leaves
//! no more than its first keys. Discovery shows names the peer gives its
//! services (its Device Name too), no secret: keys and pairing values are
//! SMP's, never logged ([`super::notes`]).
//!
//! Evidence: Bluetooth Core v5.4 Vol 3 Part F 3.3-3.4 (PDU format and
//! opcodes), Vol 3 Part G 3.3 (characteristic declarations), HID over GATT
//! Profile 1.0 (Report Map 0x2a4b, Report 0x2a4d, Report Reference 0x2908).
use super::notes::Note;
use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

/// ATT's fixed channel on an LE connection (Vol 3 Part A 2.1).
const ATT: u16 = 0x0004;
/// Handle Value Notification and Indication (3.4.7.1-3.4.7.2).
const NOTIFICATION: u8 = 0x1b;
const INDICATION: u8 = 0x1d;
/// Lines of requests and responses a boot logs; notifications have their
/// own [`SAMPLES`].
pub const LINES: usize = 400;
/// Notifications logged per attribute before only their count is.
pub const SAMPLES: u64 = 8;
/// Attributes whose notifications are counted.
const ATTRIBUTES: usize = 32;
/// Bytes of one PDU shown; a longer one says how long it was.
const SHOWN: usize = 96;
/// The longest PDU put back together from the controller's fragments.
const LONGEST: usize = 1024;

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// An ATT opcode's name (3.4.8).
fn name(opcode: u8) -> &'static str {
    match opcode {
        0x01 => "error",
        0x02 => "exchange mtu request",
        0x03 => "exchange mtu response",
        0x04 => "find information request",
        0x05 => "find information response",
        0x06 => "find by type value request",
        0x07 => "find by type value response",
        0x08 => "read by type request",
        0x09 => "read by type response",
        0x0a => "read request",
        0x0b => "read response",
        0x0c => "read blob request",
        0x0d => "read blob response",
        0x0e => "read multiple request",
        0x0f => "read multiple response",
        0x10 => "read by group type request",
        0x11 => "read by group type response",
        0x12 => "write request",
        0x13 => "write response",
        0x16 => "prepare write request",
        0x17 => "prepare write response",
        0x18 => "execute write request",
        0x19 => "execute write response",
        0x1b => "notification",
        0x1d => "indication",
        0x1e => "confirmation",
        0x52 => "write command",
        0xd2 => "signed write command",
        _ => "opcode",
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut line = String::with_capacity(bytes.len().min(SHOWN) * 2 + 16);
    for byte in &bytes[..bytes.len().min(SHOWN)] {
        let _ = write!(line, "{byte:02x}");
    }
    if bytes.len() > SHOWN {
        let _ = write!(line, "... ({} bytes)", bytes.len());
    }
    line
}

/// A whole PDU of a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pdu {
    pub handle: u16,
    pub bytes: Vec<u8>,
    /// It came in one ACL packet, none of it sent on before.
    pub whole: bool,
}

/// A PDU the controller sent in fragments, until its last one comes.
#[derive(Debug, Clone)]
struct Partial {
    handle: u16,
    length: usize,
    pdu: Vec<u8>,
}

/// The ATT traffic of the lent LE connections.
#[derive(Debug, Clone, Default)]
pub struct Att {
    /// LE connections, whose fixed channel 4 is ATT (a classic one's is
    /// not: ATT over BR/EDR has a PSM of its own).
    le: Vec<u16>,
    /// The peer's PDUs in fragments, per connection.
    partial: Vec<Partial>,
    /// Request and response lines logged this boot.
    lines: usize,
    /// Notifications and indications seen per connection and attribute,
    /// and the count at which the next count line is due.
    seen: Vec<(u16, u16, u64, u64)>,
}

impl Att {
    /// `handle` is an LE connection.
    pub fn opened_le(&mut self, handle: u16) {
        if !self.le.contains(&handle) {
            self.le.push(handle);
        }
    }

    /// The connection `handle` closed.
    pub fn closed(&mut self, handle: u16) {
        self.le.retain(|&h| h != handle);
        self.partial.retain(|p| p.handle != handle);
        self.seen.retain(|s| s.0 != handle);
    }

    /// Every connection is gone.
    pub fn forget(&mut self) {
        self.le.clear();
        self.partial.clear();
        self.seen.clear();
    }

    /// The lines for an ACL `packet` of a connection, sent by the guest
    /// (`from_guest`) or the peer.
    pub fn packet(&mut self, from_guest: bool, packet: &[u8]) -> Vec<Note> {
        self.read(from_guest, packet).0
    }

    /// The line for an ACL `packet` of a connection, sent by the guest
    /// (`from_guest`) or the peer, and the whole PDU it ends, if it ends
    /// one: its connection, its bytes and whether it came in this packet.
    pub fn read(&mut self, from_guest: bool, packet: &[u8]) -> (Vec<Note>, Option<Pdu>) {
        let Some(header) = u16_at(packet, 0) else {
            return (Vec::new(), None);
        };
        let handle = header & 0x0fff;
        if !self.le.contains(&handle) {
            return (Vec::new(), None);
        }
        let data = packet.get(4..).unwrap_or_default();
        let (pdu, whole) = if header >> 12 & 0b11 == 0b01 {
            // A continuing fragment: only the peer's are put back together;
            // the guest's packets reach the bridge whole.
            if from_guest {
                return (Vec::new(), None);
            }
            let Some(at) = self.partial.iter().position(|p| p.handle == handle) else {
                return (Vec::new(), None);
            };
            let partial = &mut self.partial[at];
            partial.pdu.extend_from_slice(data);
            if partial.pdu.len() < partial.length {
                return (Vec::new(), None);
            }
            let mut pdu = self.partial.swap_remove(at).pdu;
            pdu.truncate(pdu.len().min(LONGEST));
            (pdu, false)
        } else {
            let (Some(length), Some(channel)) = (u16_at(data, 0), u16_at(data, 2)) else {
                return (Vec::new(), None);
            };
            if channel != ATT {
                return (Vec::new(), None);
            }
            let length = usize::from(length);
            let pdu = data.get(4..).unwrap_or_default();
            if pdu.len() < length && !from_guest {
                self.partial.retain(|p| p.handle != handle);
                if length <= LONGEST {
                    self.partial.push(Partial {
                        handle,
                        length,
                        pdu: pdu.to_vec(),
                    });
                }
                return (Vec::new(), None);
            }
            (pdu[..pdu.len().min(length)].to_vec(), true)
        };
        let note = self.pdu(from_guest, handle, &pdu).into_iter().collect();
        (
            note,
            Some(Pdu {
                handle,
                bytes: pdu,
                whole,
            }),
        )
    }

    /// The line for one whole PDU, if one is due.
    fn pdu(&mut self, from_guest: bool, handle: u16, pdu: &[u8]) -> Option<Note> {
        let (&opcode, rest) = pdu.split_first()?;
        let side = if from_guest { "guest" } else { "peer" };
        if opcode == NOTIFICATION || opcode == INDICATION {
            let attribute = u16_at(rest, 0)?;
            let value = rest.get(2..).unwrap_or_default();
            let at = match self
                .seen
                .iter()
                .position(|s| s.0 == handle && s.1 == attribute)
            {
                Some(at) => at,
                None if self.seen.len() < ATTRIBUTES => {
                    self.seen.push((handle, attribute, 0, SAMPLES * 4));
                    self.seen.len() - 1
                }
                None => return None,
            };
            let seen = &mut self.seen[at];
            seen.2 += 1;
            if seen.2 <= SAMPLES {
                return Some(Note(format!(
                    "att: from the {side} handle={handle:#06x} {} attribute={attribute:#06x} \
                     #{} value={} ({} bytes)",
                    name(opcode),
                    seen.2,
                    hex(value),
                    value.len()
                )));
            }
            if seen.2 < seen.3 {
                return None;
            }
            seen.3 = seen.2.saturating_mul(4);
            return Some(Note(format!(
                "att: from the {side} handle={handle:#06x} {} attribute={attribute:#06x} \
                 count={}",
                name(opcode),
                seen.2
            )));
        }
        if self.lines >= LINES {
            return None;
        }
        self.lines += 1;
        if self.lines == LINES {
            return Some(Note(String::from(
                "att: the request and response lines end here for this boot",
            )));
        }
        Some(Note(format!(
            "att: from the {side} handle={handle:#06x} {} ({opcode:#04x}) {}",
            name(opcode),
            hex(rest)
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ACL packet of `handle`, boundary `flags`, carrying `data`.
    fn acl(handle: u16, flags: u16, data: &[u8]) -> Vec<u8> {
        let mut packet = Vec::new();
        packet.extend_from_slice(&(handle | flags << 12).to_le_bytes());
        packet.extend_from_slice(&(data.len() as u16).to_le_bytes());
        packet.extend_from_slice(data);
        packet
    }

    /// An L2CAP frame on ATT's channel.
    fn frame(pdu: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&(pdu.len() as u16).to_le_bytes());
        data.extend_from_slice(&ATT.to_le_bytes());
        data.extend_from_slice(pdu);
        data
    }

    fn text(notes: Vec<Note>) -> Vec<String> {
        notes.into_iter().map(|n| n.0).collect()
    }

    #[test]
    fn a_read_by_type_request_and_its_response_are_logged_in_hex() {
        let mut att = Att::default();
        att.opened_le(0x40);
        let request = acl(
            0x40,
            0b10,
            &frame(&[0x08, 0x01, 0x00, 0xff, 0xff, 0x03, 0x28]),
        );
        assert_eq!(
            text(att.packet(true, &request)),
            ["att: from the guest handle=0x0040 read by type request (0x08) 0100ffff0328"]
        );
        let response = acl(
            0x40,
            0b10,
            &frame(&[0x09, 0x07, 0x02, 0x00, 0x12, 0x03, 0x00, 0x4d, 0x2a]),
        );
        assert_eq!(
            text(att.packet(false, &response)),
            ["att: from the peer handle=0x0040 read by type response (0x09) 0702001203004d2a"]
        );
    }

    #[test]
    fn a_classic_connection_and_another_channel_log_nothing() {
        let mut att = Att::default();
        att.opened_le(0x40);
        let classic = acl(0x41, 0b10, &frame(&[0x0a, 0x03, 0x00]));
        assert!(att.packet(true, &classic).is_empty());
        let mut smp = frame(&[0x01, 0x03, 0x00, 0x01, 0x10, 0x07, 0x07]);
        smp[2] = 0x06;
        assert!(att.packet(true, &acl(0x40, 0b10, &smp)).is_empty());
    }

    #[test]
    fn the_peers_fragments_are_put_back_together() {
        let mut att = Att::default();
        att.opened_le(0x40);
        let whole = frame(&[0x0b, 0x05, 0x01, 0x09, 0x02, 0xa1, 0x01]);
        let (first, second) = whole.split_at(6);
        assert!(att.packet(false, &acl(0x40, 0b10, first)).is_empty());
        assert_eq!(
            text(att.packet(false, &acl(0x40, 0b01, second))),
            ["att: from the peer handle=0x0040 read response (0x0b) 05010902a101"]
        );
    }

    #[test]
    fn notifications_show_their_first_values_then_only_counts() {
        let mut att = Att::default();
        att.opened_le(0x40);
        let report = acl(
            0x40,
            0b10,
            &frame(&[0x1b, 0x1e, 0x00, 0x00, 0x00, 0x05, 0xf0, 0xff, 0x00]),
        );
        let mut lines = Vec::new();
        for _ in 0..SAMPLES * 16 {
            lines.extend(text(att.packet(false, &report)));
        }
        assert_eq!(
            lines[0],
            "att: from the peer handle=0x0040 notification attribute=0x001e #1 \
             value=000005f0ff00 (6 bytes)"
        );
        assert_eq!(lines.len() as u64, SAMPLES + 2);
        assert_eq!(
            lines[SAMPLES as usize],
            "att: from the peer handle=0x0040 notification attribute=0x001e count=32"
        );
        assert!(lines[SAMPLES as usize + 1].ends_with("count=128"));
        att.closed(0x40);
        assert!(att.packet(false, &report).is_empty());
    }
}
