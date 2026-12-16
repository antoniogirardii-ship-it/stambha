//! A Bluetooth LE mouse lent to macOS, read on the host (HID over GATT), so
//! its pointer moves at the display's rate as a USB mouse's does.
//!
//! Lent, a mouse's reports reach macOS's own Bluetooth HID driver, and its
//! pointer is WindowServer's, which under translation trails the mouse by
//! up to seconds while clicks land where the mouse really is (Antonio's
//! MX Master 2S, 0.6.6: fluid on USB, late over Bluetooth). The host's
//! pointer ([`crate::dcp::host_cursor`]) is drawn at each vblank only for a
//! mouse the host reads. So the bridge follows macOS's own discovery of
//! the peer, which it runs at each connection, and learns from it:
//!
//! - the characteristic declarations it reads (Read By Type of 0x2803:
//!   each value handle and its 16-bit UUID), so the Report Map (0x2a4b)
//!   and the Reports (0x2a4d) are known by handle;
//! - the descriptors Find Information names, so each Report Reference
//!   (0x2908) is known with the Report it follows, and the values macOS
//!   reads from them: the report ID and type of each Report;
//! - the Report Map's bytes, read whole and in blobs.
//!
//! A notification of the Report whose ID is the Report Map's pointer
//! report is then decoded by the HID translator USB mice share
//! (`stela_drivers::usb::hid::Translator`), its report ID before its value
//! as a numbered report carries it, into motion, buttons and wheels the
//! host's input reads ([`take`]) as a USB mouse's, and the notification
//! does not reach macOS: the guest's own mouse interface gives macOS the
//! same motion, at the host's pointer. Every other attribute, the mouse's
//! battery and vendor reports among them, still reaches macOS as sent.
//!
//! Off (`--bluetooth-mouse-host off`, [`set_on`]), or before the discovery
//! told a pointer report, the mouse is macOS's as before. A notification
//! the controller sent in fragments is never taken: its first fragments
//! have already reached macOS.
//!
//! Evidence: Bluetooth Core v5.4 Vol 3 Part F 3.4 (ATT PDUs) and Part G
//! 3.3.1 (characteristic declaration); HID over GATT Profile 1.0 3.1 and
//! HID Service 1.0 2.6 (Report Map), 2.5 (Report and its Report Reference
//! descriptor, report ID then type, 1 for input); the MX Master 2S's own
//! discovery in boot 15 of Antonio's log (Report Map with report ID 2 a
//! mouse: 16 buttons, 12-bit relative X and Y, wheel and AC Pan, notified
//! as 7 bytes on attribute 0x0031, its Report Reference 0x0033 = 02 01).
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use stela_drivers::input::Input;
use stela_drivers::usb::hid::Translator;

/// The GATT declarations and descriptors (Assigned Numbers 3.6-3.8).
const CHARACTERISTIC: u16 = 0x2803;
const REPORT_MAP: u16 = 0x2a4b;
const REPORT: u16 = 0x2a4d;
const REPORT_REFERENCE: u16 = 0x2908;
/// A Report Reference's type for an input report.
const INPUT: u8 = 1;
/// The ATT PDUs this reads (3.4.8).
const ERROR: u8 = 0x01;
const FIND_INFORMATION_REQUEST: u8 = 0x04;
const FIND_INFORMATION_RESPONSE: u8 = 0x05;
const READ_BY_TYPE_REQUEST: u8 = 0x08;
const READ_BY_TYPE_RESPONSE: u8 = 0x09;
const READ_REQUEST: u8 = 0x0a;
const READ_RESPONSE: u8 = 0x0b;
const READ_BLOB_REQUEST: u8 = 0x0c;
const READ_BLOB_RESPONSE: u8 = 0x0d;
const NOTIFICATION: u8 = 0x1b;
/// The longest Report Map kept (HID Service 1.0 2.6.1 allows 512 bytes).
const LONGEST_MAP: usize = 512;
/// Declarations and descriptors kept per connection.
const KEPT: usize = 64;

/// Whether a lent mouse is read on the host: on unless
/// `--bluetooth-mouse-host off`.
static ON: AtomicBool = AtomicBool::new(true);

/// Read a lent mouse on the host (`true`) or leave it macOS's.
pub fn set_on(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The inputs the lent mice gave, until the host's input takes them: one
/// writer (the bridge) and one reader (the host's input), a ring of
/// encoded inputs. A full ring drops the newest and counts it.
pub struct Ring {
    slots: [AtomicU64; SLOTS],
    /// Inputs written and read, ever; their difference is what waits.
    written: AtomicUsize,
    read: AtomicUsize,
    dropped: AtomicU64,
    taken: AtomicU64,
}

const SLOTS: usize = 256;

impl Ring {
    pub const fn new() -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; SLOTS],
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            dropped: AtomicU64::new(0),
            taken: AtomicU64::new(0),
        }
    }

    fn push(&self, input: Input) {
        let Some(code) = encode(input) else {
            return;
        };
        let written = self.written.load(Ordering::Relaxed);
        if written.wrapping_sub(self.read.load(Ordering::Acquire)) >= SLOTS {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.slots[written % SLOTS].store(code, Ordering::Relaxed);
        self.written
            .store(written.wrapping_add(1), Ordering::Release);
    }

    /// Append what waits to `inputs`, oldest first.
    pub fn take(&self, inputs: &mut Vec<Input>) {
        let written = self.written.load(Ordering::Acquire);
        let mut read = self.read.load(Ordering::Relaxed);
        while read != written {
            if let Some(input) = decode(self.slots[read % SLOTS].load(Ordering::Relaxed)) {
                inputs.push(input);
            }
            read = read.wrapping_add(1);
        }
        self.read.store(read, Ordering::Release);
    }

    /// Notifications taken from macOS and inputs dropped for a full ring.
    pub fn counts(&self) -> (u64, u64) {
        (
            self.taken.load(Ordering::Relaxed),
            self.dropped.load(Ordering::Relaxed),
        )
    }
}

impl Default for Ring {
    fn default() -> Self {
        Self::new()
    }
}

/// The lent mice's inputs ([`Ring`]).
pub static LENT_POINTER: Ring = Ring::new();

/// Append the lent mice's inputs to `inputs`, as a host mouse's.
pub fn take(inputs: &mut Vec<Input>) {
    LENT_POINTER.take(inputs);
}

/// An input as one word: its kind in the top byte, its values below.
fn encode(input: Input) -> Option<u64> {
    Some(match input {
        Input::Motion { dx, dy } => 1 << 56 | u64::from(dx as u16) << 16 | u64::from(dy as u16),
        Input::MouseButtons(buttons) => 2 << 56 | u64::from(buttons),
        Input::MouseWheel(detents) => 3 << 56 | u64::from(detents as u8),
        Input::MouseHWheel(detents) => 4 << 56 | u64::from(detents as u8),
        _ => return None,
    })
}

fn decode(code: u64) -> Option<Input> {
    Some(match code >> 56 {
        1 => Input::Motion {
            dx: (code >> 16) as u16 as i16,
            dy: code as u16 as i16,
        },
        2 => Input::MouseButtons(code as u8),
        3 => Input::MouseWheel(code as u8 as i8),
        4 => Input::MouseHWheel(code as u8 as i8),
        _ => return None,
    })
}

fn u16_at(p: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*p.get(at)?, *p.get(at + 1)?]))
}

/// What one connection's discovery told.
#[derive(Default)]
struct Peer {
    handle: u16,
    /// The guest's outstanding request: its opcode, the attribute it names
    /// (the first of a range) and, for Read By Type, the type.
    asked: Option<(u8, u16, u16)>,
    /// Characteristic value handles and their UUIDs, in handle order.
    values: Vec<(u16, u16)>,
    /// Report Reference descriptors and the value handle each follows.
    references: Vec<(u16, u16)>,
    /// Each Report's value handle, report ID and type.
    reports: Vec<(u16, u8, u8)>,
    map: Vec<u8>,
    /// The translator of the Report Map as last read, and the pointer's
    /// Report value handle and report ID.
    translator: Option<Translator>,
    pointer: Option<(u16, u8)>,
    /// The map changed since the translator was made.
    stale: bool,
    /// A pointer report was read on the host on this connection.
    read_any: bool,
}

/// A copy makes its translator again from the map when it next needs one
/// (`stela_drivers::usb::hid::Translator` is not `Clone`).
impl Clone for Peer {
    fn clone(&self) -> Self {
        Self {
            handle: self.handle,
            asked: self.asked,
            values: self.values.clone(),
            references: self.references.clone(),
            reports: self.reports.clone(),
            map: self.map.clone(),
            translator: None,
            pointer: None,
            stale: true,
            read_any: self.read_any,
        }
    }
}

impl core::fmt::Debug for Hogp {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Hogp")
            .field(
                "peers",
                &self
                    .peers
                    .iter()
                    .map(|p| (p.handle, p.values.len(), p.map.len(), p.pointer))
                    .collect::<Vec<_>>(),
            )
            .field("announced", &self.announced)
            .finish()
    }
}

impl Peer {
    fn uuid(&self, value: u16) -> Option<u16> {
        self.values.iter().find(|v| v.0 == value).map(|v| v.1)
    }

    /// The characteristic value a descriptor at `handle` follows.
    fn owner(&self, handle: u16) -> Option<u16> {
        self.values
            .iter()
            .filter(|v| v.0 < handle)
            .map(|v| v.0)
            .max()
    }

    fn guest(&mut self, pdu: &[u8]) {
        let Some((&opcode, p)) = pdu.split_first() else {
            return;
        };
        self.asked = match opcode {
            READ_BY_TYPE_REQUEST => u16_at(p, 0)
                .zip(u16_at(p, 4))
                .filter(|_| p.len() == 6)
                .map(|(start, kind)| (opcode, start, kind)),
            FIND_INFORMATION_REQUEST | READ_REQUEST => u16_at(p, 0).map(|h| (opcode, h, 0)),
            // The offset rides as the third value.
            READ_BLOB_REQUEST => u16_at(p, 0)
                .zip(u16_at(p, 2))
                .map(|(h, offset)| (opcode, h, offset)),
            // Writes, MTU exchange and the other requests are answered too,
            // by a response this does not read; commands (bit 6) and the
            // confirmation are not answered.
            _ if opcode & 0x40 == 0 && opcode % 2 == 0 && opcode != 0x1e => None,
            _ => return,
        };
    }

    fn response(&mut self, opcode: u8, p: &[u8]) {
        let Some((asked, at, kind)) = self.asked else {
            return;
        };
        if opcode == ERROR || opcode != asked + 1 {
            self.asked = None;
            return;
        }
        self.asked = None;
        match opcode {
            READ_BY_TYPE_RESPONSE if kind == CHARACTERISTIC => {
                // Each entry: declaration handle, properties, value handle,
                // UUID; only 16-bit UUIDs (entries of 7) name a HID one.
                let Some((&length, entries)) = p.split_first() else {
                    return;
                };
                if length != 7 {
                    return;
                }
                for entry in entries.chunks_exact(7) {
                    if let (Some(value), Some(uuid)) = (u16_at(entry, 3), u16_at(entry, 5))
                        && self.values.len() < KEPT
                        && !self.values.iter().any(|v| v.0 == value)
                    {
                        self.values.push((value, uuid));
                    }
                }
                self.values.sort_unstable();
            }
            FIND_INFORMATION_RESPONSE => {
                // Format 1: handle and 16-bit UUID pairs.
                let Some((&1, pairs)) = p.split_first() else {
                    return;
                };
                for pair in pairs.chunks_exact(4) {
                    if let (Some(handle), Some(REPORT_REFERENCE)) =
                        (u16_at(pair, 0), u16_at(pair, 2))
                        && let Some(owner) = self.owner(handle)
                        && self.references.len() < KEPT
                        && !self.references.iter().any(|r| r.0 == handle)
                    {
                        self.references.push((handle, owner));
                    }
                }
            }
            READ_RESPONSE => {
                if let Some(&(_, owner)) = self.references.iter().find(|r| r.0 == at) {
                    if let [id, kind, ..] = *p
                        && self.uuid(owner) == Some(REPORT)
                    {
                        self.reports.retain(|r| r.0 != owner);
                        self.reports.push((owner, id, kind));
                        self.pointer = None;
                    }
                } else if self.uuid(at) == Some(REPORT_MAP) {
                    self.map.clear();
                    self.map.extend_from_slice(&p[..p.len().min(LONGEST_MAP)]);
                    self.stale = true;
                }
            }
            READ_BLOB_RESPONSE
                if self.uuid(at) == Some(REPORT_MAP) && usize::from(kind) == self.map.len() =>
            {
                // A blob continues the map at the offset it was asked for;
                // one asked elsewhere changes nothing.
                let room = LONGEST_MAP.saturating_sub(self.map.len());
                self.map.extend_from_slice(&p[..p.len().min(room)]);
                self.stale = true;
            }
            _ => {}
        }
    }

    /// The pointer Report's value handle and report ID, once the map and
    /// the references tell one.
    fn pointer(&mut self) -> Option<(u16, u8)> {
        if self.stale || self.translator.is_none() {
            self.stale = false;
            self.pointer = None;
            self.translator = Translator::describe(&self.map).ok();
        }
        if self.pointer.is_none() {
            let id = self.translator.as_ref()?.pointer_report()??;
            self.pointer = self
                .reports
                .iter()
                .find(|r| r.1 == id && r.2 == INPUT)
                .map(|r| (r.0, id));
        }
        self.pointer
    }

    /// Whether the notification `p` of attribute `attribute` is the
    /// pointer's, decoded onto the ring.
    fn notification(&mut self, attribute: u16, value: &[u8]) -> bool {
        let Some((report, id)) = self.pointer() else {
            return false;
        };
        if attribute != report {
            return false;
        }
        let Some(translator) = &mut self.translator else {
            return false;
        };
        let mut bytes = Vec::with_capacity(value.len() + 1);
        bytes.push(id);
        bytes.extend_from_slice(value);
        let (mut events, mut inputs) = (Vec::new(), Vec::new());
        translator.translate(&bytes, &mut events, &mut inputs);
        for input in inputs {
            LENT_POINTER.push(input);
        }
        LENT_POINTER.taken.fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// The lent LE connections' HID discovery.
#[derive(Default, Clone)]
pub struct Hogp {
    peers: Vec<Peer>,
    /// A connection whose pointer report was first read on the host, for
    /// the log: connection, attribute and report ID.
    announced: Option<(u16, u16, u8)>,
}

impl Hogp {
    pub fn opened_le(&mut self, handle: u16) {
        self.closed(handle);
        self.peers.push(Peer {
            handle,
            ..Peer::default()
        });
    }

    pub fn closed(&mut self, handle: u16) {
        self.peers.retain(|p| p.handle != handle);
    }

    /// The line for a pointer report first read on the host, once.
    pub fn take_announcement(&mut self) -> Option<super::notes::Note> {
        let (handle, attribute, id) = self.announced.take()?;
        Some(super::notes::Note(alloc::format!(
            "hogp: handle={handle:#06x} the mouse's pointer report (report ID {id}, attribute \
             {attribute:#06x}) is read on the host from now on, its motion and buttons given \
             to the guest's USB mouse"
        )))
    }

    pub fn forget(&mut self) {
        self.peers.clear();
    }

    /// Follow one whole ATT `pdu` of connection `handle`, sent by the guest
    /// (`from_guest`) or the peer; `whole` when it came in one packet.
    /// Whether the bridge keeps it from the guest: a pointer report read
    /// on the host.
    pub fn pdu(&mut self, from_guest: bool, handle: u16, pdu: &[u8], whole: bool) -> bool {
        let Some(peer) = self.peers.iter_mut().find(|p| p.handle == handle) else {
            return false;
        };
        if from_guest {
            peer.guest(pdu);
            return false;
        }
        let Some((&opcode, p)) = pdu.split_first() else {
            return false;
        };
        if opcode == NOTIFICATION {
            let Some(attribute) = u16_at(p, 0) else {
                return false;
            };
            let taken = whole && on() && peer.notification(attribute, &p[2..]);
            if taken && !peer.read_any {
                peer.read_any = true;
                self.announced = peer.pointer.map(|(report, id)| (handle, report, id));
            }
            return taken;
        }
        peer.response(opcode, p);
        false
    }
}

#[cfg(test)]
mod tests;
