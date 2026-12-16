//! A host USB device lent whole to the guest (`--usb-forward`), as a port
//! of the native hub: macOS sees the device's own descriptors, vendor and
//! product, and its own class and vendor requests reach it, so its own
//! drivers and applications (a keyboard's maker's utility, say) find the
//! device they know instead of the generic keyboard the host's input is
//! otherwise given as.
//!
//! The function answers on the bus at once, as every function here must;
//! the host's device answers in the engine's service turns. So the
//! function keeps what the guest asked in a queue ([`Forwarded::take`]),
//! NAKs the data or status stage of a control transfer until the host's
//! answer comes back ([`Forwarded::deliver`]), and gives the guest the IN
//! packets the host's device sent as they arrive. A host controller retries
//! a NAKed control stage (USB 2.0 8.5.3.1), and polls an interrupt or bulk
//! IN endpoint until it has data, so the guest sees a device that answers a
//! little slowly, never a different one.
//!
//! Answered here, without the host's device: the device and configuration
//! descriptors read at the host's enumeration, SET_ADDRESS (the host
//! addressed the device already), GET_CONFIGURATION, GET_INTERFACE and the
//! GET_STATUS requests. The configuration says the device has no remote
//! wakeup, as it cannot signal one through this function; a guest's
//! SET_FEATURE or CLEAR_FEATURE of DEVICE_REMOTE_WAKEUP is acknowledged and
//! changes nothing. SET_CONFIGURATION, SET_INTERFACE and CLEAR_FEATURE
//! (ENDPOINT_HALT) are asked of the host as managed operations, which keep
//! its controller's contexts in step with the device. Everything else goes
//! to the device as it is: string and class descriptors, class and vendor
//! requests.
//!
//! Isochronous endpoints are not carried: a configuration with one in an
//! alternate setting the guest selects is refused by the host side, and its
//! transfers STALL here.
//!
//! An OUT packet on an interrupt or bulk endpoint is acknowledged when it
//! is queued for the host; the host's device takes it in a later turn. A
//! failure there cannot be told to the guest as that packet's handshake:
//! the endpoint STALLs its next transaction instead.
use super::{
    BusPeer, Function, Reply, Speed, Token,
    control::{
        CLEAR_FEATURE, CONFIGURATION, DEVICE, DEVICE_QUALIFIER, ENDPOINT, ENDPOINT_HALT,
        GET_CONFIGURATION, GET_DESCRIPTOR, GET_INTERFACE, GET_STATUS, INTERFACE,
        OTHER_SPEED_CONFIGURATION, RECIPIENT_DEVICE, RECIPIENT_ENDPOINT, RECIPIENT_INTERFACE,
        SET_ADDRESS, SET_CONFIGURATION, SET_FEATURE, SET_INTERFACE, STANDARD, Setup,
    },
};
use crate::Result;
use alloc::{collections::VecDeque, vec::Vec};
use stela_contracts::refuse;

/// DEVICE_REMOTE_WAKEUP (USB 2.0 table 9-6).
const REMOTE_WAKEUP: u16 = 1;
/// How many IN packets an endpoint holds for the guest.
pub const IN_PACKETS: usize = 32;
/// How many OUT packets an endpoint holds for the host's device.
pub const OUT_PACKETS: usize = 16;
/// How many requests wait for the host's turn; a full queue NAKs.
const ASKS: usize = 64;
/// The longest control data stage the host side carries.
pub const CONTROL_DATA: usize = 4096;

/// What the host's enumeration read of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub device: [u8; 18],
    /// The configuration the host selected, complete.
    pub configuration: Vec<u8>,
    pub speed: Speed,
}

impl Identity {
    /// The vendor and product IDs.
    pub fn ids(&self) -> (u16, u16) {
        (
            u16::from_le_bytes([self.device[8], self.device[9]]),
            u16::from_le_bytes([self.device[10], self.device[11]]),
        )
    }
}

/// An endpoint descriptor of the configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub interface: u8,
    pub alternate: u8,
    pub address: u8,
    /// bmAttributes' transfer type: 1 isochronous, 2 bulk, 3 interrupt.
    pub kind: u8,
    pub max_packet: u16,
}

impl Endpoint {
    pub fn is_in(&self) -> bool {
        self.address & 0x80 != 0
    }
}

/// The endpoint descriptors of `configuration`, with their interfaces.
pub fn endpoints(configuration: &[u8]) -> Vec<Endpoint> {
    let mut found = Vec::new();
    let (mut interface, mut alternate) = (0, 0);
    let mut at = 0;
    while at + 2 <= configuration.len() {
        let length = usize::from(configuration[at]);
        if length < 2 || at + length > configuration.len() {
            break;
        }
        let descriptor = &configuration[at..at + length];
        match descriptor[1] {
            INTERFACE if length >= 9 => (interface, alternate) = (descriptor[2], descriptor[3]),
            ENDPOINT if length >= 7 => found.push(Endpoint {
                interface,
                alternate,
                address: descriptor[2],
                kind: descriptor[3] & 3,
                max_packet: u16::from_le_bytes([descriptor[4], descriptor[5]]) & 0x7ff,
            }),
            _ => {}
        }
        at += length;
    }
    found
}

/// The interface numbers of `configuration`, each once.
fn interface_numbers(configuration: &[u8]) -> Vec<u8> {
    let mut numbers = Vec::new();
    let mut at = 0;
    while at + 2 <= configuration.len() {
        let length = usize::from(configuration[at]);
        if length < 2 || at + length > configuration.len() {
            break;
        }
        if configuration[at + 1] == INTERFACE && length >= 9 {
            let number = configuration[at + 2];
            if !numbers.contains(&number) {
                numbers.push(number);
            }
        }
        at += length;
    }
    numbers
}

/// What the guest asked of the host's device, what it answered, and a
/// turn's work: the host side's own types, so the engine hands them over
/// unchanged.
pub use stela_drivers::usb::forwarding::lend::{Answer, Ask, Turn, Wanted};

/// What the function did, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    pub control: u64,
    pub stalled: u64,
    pub in_packets: u64,
    pub out_packets: u64,
    pub dropped: u64,
    pub configured: u8,
}

/// What a managed operation changes once the host has done it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    None,
    Configure(u8),
    Interface(u8, u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Idle,
    /// An OUT data stage still arriving.
    Out {
        setup: Setup,
        raw: [u8; 8],
        data: Vec<u8>,
    },
    /// Asked of the host; its data or status stage NAKs until the answer.
    Waiting {
        id: u64,
        setup: Setup,
        effect: Effect,
    },
    In {
        data: Vec<u8>,
        sent: usize,
        length: usize,
        done: bool,
    },
    Status,
    Stalled,
}

#[derive(Debug, Default)]
struct Pipe {
    packets: VecDeque<Vec<u8>>,
    halted: bool,
}

pub struct Forwarded {
    identity: Identity,
    /// The configuration as the guest sees it: no remote wakeup.
    configuration: Vec<u8>,
    endpoints: Vec<Endpoint>,
    ep0: usize,
    stage: Stage,
    configured: u8,
    /// Each interface's alternate setting, while configured.
    settings: Vec<(u8, u8)>,
    pipes: Vec<(u8, Pipe)>,
    asks: VecDeque<Ask>,
    next_id: u64,
    epoch: u64,
    gone: bool,
    counters: Counters,
}

impl Forwarded {
    pub fn new(identity: Identity) -> Result<Self> {
        let configuration = identity.configuration.clone();
        if configuration.len() < 9 || configuration[1] != CONFIGURATION {
            return Err(refuse!(
                "a forwarded device needs its configuration descriptor"
            ));
        }
        if identity.device[0] != 18 || identity.device[1] != DEVICE {
            return Err(refuse!("a forwarded device needs its device descriptor"));
        }
        let ep0 = usize::from(identity.device[7]);
        if !matches!(ep0, 8 | 16 | 32 | 64) {
            return Err(refuse!(
                "a forwarded device's EP0 packet is 8, 16, 32 or 64 bytes"
            ));
        }
        let mut guest = configuration;
        // No remote wakeup: this function cannot signal one.
        guest[7] &= !0x20;
        Ok(Self {
            endpoints: endpoints(&guest),
            configuration: guest,
            identity,
            ep0,
            stage: Stage::Idle,
            configured: 0,
            settings: Vec::new(),
            pipes: Vec::new(),
            asks: VecDeque::new(),
            next_id: 1,
            epoch: 0,
            gone: false,
            counters: Counters::default(),
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Whether the host's device is on its port: its cable, as the hub
    /// sees it. A device that left the bus disconnects the port, so macOS
    /// lets it go; lent again ([`Self::reattach`]) it connects anew and
    /// macOS enumerates it as a device plugged in.
    pub fn attached(&self) -> bool {
        !self.gone
    }

    /// The host's device came back, the same one, lent again: the port
    /// connects, and the function starts as at its first connection.
    pub fn reattach(&mut self) {
        self.gone = false;
        self.asks.clear();
        self.stage = Stage::Idle;
        self.configured = 0;
        self.settings.clear();
        self.new_epoch();
    }

    pub fn speed(&self) -> Speed {
        self.identity.speed
    }

    pub fn counters(&self) -> Counters {
        Counters {
            configured: self.configured,
            ..self.counters
        }
    }

    /// The device descriptor the guest reads: the one configuration.
    fn device_descriptor(&self) -> [u8; 18] {
        let mut device = self.identity.device;
        device[17] = 1;
        device
    }

    fn value(&self) -> u8 {
        self.configuration[5]
    }

    /// The endpoint descriptor of `address` in the active settings.
    fn active(&self, address: u8) -> Option<Endpoint> {
        if self.configured == 0 {
            return None;
        }
        self.endpoints.iter().copied().find(|e| {
            e.address == address
                && self
                    .settings
                    .iter()
                    .any(|&(number, alternate)| (number, alternate) == (e.interface, e.alternate))
        })
    }

    fn pipe(&mut self, address: u8) -> &mut Pipe {
        if let Some(index) = self.pipes.iter().position(|(a, _)| *a == address) {
            return &mut self.pipes[index].1;
        }
        self.pipes.push((address, Pipe::default()));
        &mut self.pipes.last_mut().expect("just pushed").1
    }

    /// Everything the endpoints held belongs to the old settings.
    fn new_epoch(&mut self) {
        self.epoch += 1;
        let dropped: usize = self.pipes.iter().map(|(_, p)| p.packets.len()).sum();
        self.counters.dropped += dropped as u64;
        self.pipes.clear();
        self.asks.retain(|ask| !matches!(ask, Ask::Out { .. }));
    }

    fn ask(&mut self, make: impl FnOnce(u64) -> Ask) -> Option<u64> {
        if self.asks.len() >= ASKS {
            return None;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.asks.push_back(make(id));
        Some(id)
    }

    /// The requests and OUT packets for the host, and the IN endpoints it
    /// should read.
    pub fn take(&mut self) -> Turn {
        let asks: Vec<Ask> = self.asks.drain(..).collect();
        // A managed operation changes the endpoints: their reads wait for
        // the turn after its answer, at the new epoch.
        let managed = asks.iter().any(|ask| {
            matches!(
                ask,
                Ask::Configure { .. } | Ask::Interface { .. } | Ask::ClearHalt { .. }
            )
        });
        let mut wanted = Vec::new();
        if !self.gone && !managed {
            for endpoint in self.endpoints.clone() {
                if !endpoint.is_in()
                    || endpoint.kind == 1
                    || self.active(endpoint.address).is_none()
                {
                    continue;
                }
                let max = usize::from(endpoint.max_packet.max(1));
                let pipe = self.pipe(endpoint.address);
                if pipe.halted {
                    continue;
                }
                let room = IN_PACKETS.saturating_sub(pipe.packets.len());
                if room == 0 {
                    continue;
                }
                let packets = if endpoint.kind == 2 { room.min(8) } else { 1 };
                wanted.push(Wanted {
                    endpoint: endpoint.address,
                    length: max * packets,
                });
            }
        }
        Turn {
            asks,
            epoch: self.epoch,
            wanted,
        }
    }

    /// The host's answers.
    pub fn deliver(&mut self, answers: impl IntoIterator<Item = Answer>) {
        for answer in answers {
            match answer {
                Answer::Gone => {
                    self.gone = true;
                    self.asks.clear();
                    if matches!(self.stage, Stage::Waiting { .. }) {
                        self.stage = Stage::Stalled;
                    }
                }
                Answer::Control { id, data } => self.answered(id, data),
                Answer::In {
                    epoch,
                    endpoint,
                    data,
                    requested,
                } => {
                    if epoch != self.epoch || self.active(endpoint).is_none() {
                        self.counters.dropped += 1;
                        continue;
                    }
                    let max = self
                        .active(endpoint)
                        .map_or(64, |e| usize::from(e.max_packet.max(1)));
                    let pipe = self.pipe(endpoint);
                    for chunk in data.chunks(max) {
                        pipe.packets.push_back(chunk.to_vec());
                    }
                    // A transfer that ended early ended with a short
                    // packet: a zero-length one when the data filled its
                    // packets exactly.
                    if data.len() < requested && data.len() % max == 0 {
                        pipe.packets.push_back(Vec::new());
                    }
                }
                Answer::Halted { epoch, endpoint } => {
                    if epoch == self.epoch && self.active(endpoint).is_some() {
                        self.pipe(endpoint).halted = true;
                    }
                }
            }
        }
    }

    fn answered(&mut self, id: u64, data: Option<Vec<u8>>) {
        let Stage::Waiting {
            id: waiting,
            setup,
            effect,
        } = self.stage.clone()
        else {
            return;
        };
        if waiting != id {
            return;
        }
        let Some(mut data) = data else {
            self.counters.stalled += 1;
            self.stage = Stage::Stalled;
            return;
        };
        match effect {
            Effect::None => {}
            Effect::Configure(value) => {
                self.new_epoch();
                self.configured = value;
                self.settings = if value == 0 {
                    Vec::new()
                } else {
                    interface_numbers(&self.configuration)
                        .into_iter()
                        .map(|number| (number, 0))
                        .collect()
                };
            }
            Effect::Interface(number, alternate) => {
                self.new_epoch();
                if let Some(setting) = self.settings.iter_mut().find(|s| s.0 == number) {
                    setting.1 = alternate;
                }
            }
        }
        self.stage = if setup.device_to_host() {
            let length = usize::from(setup.length);
            data.truncate(length);
            Stage::In {
                done: length == 0,
                data,
                sent: 0,
                length,
            }
        } else {
            Stage::Status
        };
    }

    fn setup(&mut self, raw: [u8; 8]) {
        self.counters.control += 1;
        let setup = Setup::parse(raw);
        if self.gone {
            self.stage = Stage::Stalled;
            return;
        }
        if !setup.device_to_host() && setup.length != 0 {
            self.stage = if usize::from(setup.length) > CONTROL_DATA {
                Stage::Stalled
            } else {
                Stage::Out {
                    setup,
                    raw,
                    data: Vec::new(),
                }
            };
            return;
        }
        self.stage = self.request(setup, raw, Vec::new());
    }

    /// The stage after a request whose data stage, if any, is complete.
    fn request(&mut self, setup: Setup, raw: [u8; 8], data: Vec<u8>) -> Stage {
        let local = |bytes: &[u8]| {
            let length = usize::from(setup.length);
            let mut data = bytes.to_vec();
            data.truncate(length);
            Stage::In {
                done: length == 0,
                data,
                sent: 0,
                length,
            }
        };
        let forward =
            |this: &mut Self, effect: Effect, make: &dyn Fn(u64) -> Ask| match this.ask(make) {
                Some(id) => Stage::Waiting { id, setup, effect },
                None => Stage::Stalled,
            };
        if setup.kind() != STANDARD {
            return forward(self, Effect::None, &|id| Ask::Control {
                id,
                setup: raw,
                data: data.clone(),
            });
        }
        let index = setup.index;
        let stage = match (setup.recipient(), setup.request, setup.device_to_host()) {
            (RECIPIENT_DEVICE, GET_DESCRIPTOR, true) => {
                match ((setup.value >> 8) as u8, setup.value as u8) {
                    (DEVICE, 0) => local(&self.device_descriptor()),
                    (CONFIGURATION, 0) => local(&self.configuration.clone()),
                    (CONFIGURATION, _) => Stage::Stalled,
                    (DEVICE_QUALIFIER | OTHER_SPEED_CONFIGURATION, _)
                        if self.identity.speed != Speed::High =>
                    {
                        Stage::Stalled
                    }
                    _ => forward(self, Effect::None, &|id| Ask::Control {
                        id,
                        setup: raw,
                        data: Vec::new(),
                    }),
                }
            }
            (RECIPIENT_DEVICE, GET_STATUS, true) => local(&[(self.configuration[7] >> 6) & 1, 0]),
            (RECIPIENT_DEVICE, SET_ADDRESS, false) if setup.value <= 127 => Stage::Status,
            (RECIPIENT_DEVICE, GET_CONFIGURATION, true) => local(&[self.configured]),
            (RECIPIENT_DEVICE, SET_CONFIGURATION, false) => {
                let value = setup.value as u8;
                if setup.value > 255 || (value != 0 && value != self.value()) {
                    Stage::Stalled
                } else {
                    forward(self, Effect::Configure(value), &|id| Ask::Configure {
                        id,
                        value,
                    })
                }
            }
            (RECIPIENT_DEVICE, SET_FEATURE | CLEAR_FEATURE, false)
                if setup.value == REMOTE_WAKEUP =>
            {
                Stage::Status
            }
            (RECIPIENT_INTERFACE, GET_STATUS, true) if self.configured != 0 => local(&[0, 0]),
            (RECIPIENT_INTERFACE, GET_INTERFACE, true) => {
                match self.settings.iter().find(|s| u16::from(s.0) == index) {
                    Some(&(_, alternate)) => local(&[alternate]),
                    None => Stage::Stalled,
                }
            }
            (RECIPIENT_INTERFACE, SET_INTERFACE, false) => {
                let (number, alternate) = (index as u8, setup.value as u8);
                let known = self.settings.iter().any(|s| u16::from(s.0) == index)
                    && self.endpoints_of(number, alternate).all(|e| e.kind != 1)
                    && self.has_setting(number, alternate);
                if !known || setup.value > 255 {
                    Stage::Stalled
                } else {
                    forward(self, Effect::Interface(number, alternate), &|id| {
                        Ask::Interface {
                            id,
                            number,
                            alternate,
                        }
                    })
                }
            }
            // A class descriptor (a HID report descriptor, say).
            (RECIPIENT_INTERFACE, GET_DESCRIPTOR, true) if self.configured != 0 => {
                forward(self, Effect::None, &|id| Ask::Control {
                    id,
                    setup: raw,
                    data: Vec::new(),
                })
            }
            (RECIPIENT_ENDPOINT, GET_STATUS, true) => {
                let address = index as u8;
                if address & 0x7f == 0 {
                    local(&[0, 0])
                } else if self.active(address).is_some() {
                    let halted = self.pipes.iter().any(|(a, p)| *a == address && p.halted);
                    local(&[u8::from(halted), 0])
                } else {
                    Stage::Stalled
                }
            }
            (RECIPIENT_ENDPOINT, CLEAR_FEATURE, false) if setup.value == ENDPOINT_HALT => {
                let address = index as u8;
                if address & 0x7f == 0 {
                    Stage::Status
                } else if self.active(address).is_some_and(|e| e.kind != 1) {
                    // What the endpoint held is stale once its toggle resets.
                    let pipe = self.pipe(address);
                    let dropped = pipe.packets.len();
                    pipe.packets.clear();
                    pipe.halted = false;
                    self.counters.dropped += dropped as u64;
                    self.asks.retain(
                        |ask| !matches!(ask, Ask::Out { endpoint, .. } if *endpoint == address),
                    );
                    forward(self, Effect::None, &|id| Ask::ClearHalt {
                        id,
                        endpoint: address,
                    })
                } else {
                    Stage::Stalled
                }
            }
            _ => Stage::Stalled,
        };
        if stage == Stage::Stalled {
            self.counters.stalled += 1;
        }
        stage
    }

    fn endpoints_of(&self, number: u8, alternate: u8) -> impl Iterator<Item = &Endpoint> {
        self.endpoints
            .iter()
            .filter(move |e| (e.interface, e.alternate) == (number, alternate))
    }

    fn has_setting(&self, number: u8, alternate: u8) -> bool {
        let configuration = &self.configuration;
        let mut at = 0;
        while at + 2 <= configuration.len() {
            let length = usize::from(configuration[at]);
            if length < 2 || at + length > configuration.len() {
                return false;
            }
            if configuration[at + 1] == INTERFACE
                && length >= 9
                && (configuration[at + 2], configuration[at + 3]) == (number, alternate)
            {
                return true;
            }
            at += length;
        }
        false
    }

    fn control_in(&mut self, buffer: &mut [u8]) -> Reply {
        let ep0 = self.ep0;
        match &mut self.stage {
            Stage::Waiting { .. } => Reply::Nak,
            Stage::In {
                data,
                sent,
                length,
                done,
            } if !*done => {
                let n = (data.len() - *sent).min(ep0).min(buffer.len());
                buffer[..n].copy_from_slice(&data[*sent..*sent + n]);
                *sent += n;
                *done = n < ep0 || *sent == *length;
                Reply::Ack(n)
            }
            Stage::Status => {
                self.stage = Stage::Idle;
                Reply::Ack(0)
            }
            _ => {
                self.stage = Stage::Stalled;
                Reply::Stall
            }
        }
    }

    fn control_out(&mut self, data: &[u8]) -> Reply {
        match &mut self.stage {
            // The host's status stage, after all or part of the IN data.
            Stage::In { .. } if data.is_empty() => {
                self.stage = Stage::Idle;
                Reply::Ack(0)
            }
            Stage::Out {
                setup,
                raw,
                data: so_far,
            } => {
                so_far.extend_from_slice(data);
                let length = usize::from(setup.length);
                if so_far.len() > length {
                    self.stage = Stage::Stalled;
                    return Reply::Stall;
                }
                if so_far.len() < length && data.len() == self.ep0 {
                    return Reply::Ack(data.len());
                }
                let (setup, raw, so_far) = (*setup, *raw, core::mem::take(so_far));
                self.stage = if so_far.len() == length {
                    self.request(setup, raw, so_far)
                } else {
                    Stage::Stalled
                };
                Reply::Ack(data.len())
            }
            _ => {
                self.stage = Stage::Stalled;
                Reply::Stall
            }
        }
    }

    fn data_in(&mut self, endpoint: u8, buffer: &mut [u8]) -> Reply {
        if self.gone {
            return Reply::Stall;
        }
        match self.active(endpoint) {
            Some(e) if e.kind != 1 => {}
            _ => return Reply::Stall,
        }
        let pipe = self.pipe(endpoint);
        if pipe.halted {
            return Reply::Stall;
        }
        let Some(packet) = pipe.packets.pop_front() else {
            return Reply::Nak;
        };
        let n = packet.len().min(buffer.len());
        buffer[..n].copy_from_slice(&packet[..n]);
        self.counters.in_packets += 1;
        Reply::Ack(n)
    }

    fn data_out(&mut self, endpoint: u8, data: &[u8]) -> Reply {
        if self.gone {
            return Reply::Stall;
        }
        match self.active(endpoint) {
            Some(e) if e.kind != 1 => {}
            _ => return Reply::Stall,
        }
        if self.pipe(endpoint).halted {
            return Reply::Stall;
        }
        let queued = self
            .asks
            .iter()
            .filter(|ask| matches!(ask, Ask::Out { endpoint: e, .. } if *e == endpoint))
            .count();
        if queued >= OUT_PACKETS || self.asks.len() >= ASKS {
            return Reply::Nak;
        }
        self.asks.push_back(Ask::Out {
            endpoint,
            data: data.to_vec(),
        });
        self.counters.out_packets += 1;
        Reply::Ack(data.len())
    }
}

impl BusPeer for Forwarded {
    /// A bus reset: the Default state. The host's device keeps its
    /// configuration until the guest's next SET_CONFIGURATION, which the
    /// host sends again, resetting its interfaces and toggles.
    fn reset(&mut self) -> Result<()> {
        self.stage = Stage::Idle;
        if self.configured != 0 {
            self.configured = 0;
            self.settings.clear();
            self.new_epoch();
        }
        Ok(())
    }

    fn packet(&mut self, endpoint: u8, token: Token, data: &mut [u8]) -> Result<Reply> {
        Ok(match (endpoint & 0x7f, token) {
            (0, Token::Setup) => {
                let raw = <[u8; 8]>::try_from(&*data)
                    .map_err(|_| refuse!("a SETUP packet is 8 bytes"))?;
                self.setup(raw);
                Reply::Ack(8)
            }
            (_, Token::Setup) => return Err(refuse!("SETUP to a non-control endpoint")),
            (0, Token::In) => self.control_in(data),
            (0, Token::Out) => self.control_out(data),
            (_, Token::In) => self.data_in(endpoint | 0x80, data),
            (_, Token::Out) => self.data_out(endpoint & 0x7f, data),
        })
    }
}

impl Function for Forwarded {
    fn set_time(&mut self, _: u64) {}

    fn ready_at(&self, endpoint: u8) -> Option<u64> {
        if self.gone {
            return Some(0);
        }
        self.active(endpoint)?;
        let pipe = self.pipes.iter().find(|(a, _)| *a == endpoint)?;
        (pipe.1.halted || !pipe.1.packets.is_empty()).then_some(0)
    }
}

#[cfg(test)]
mod tests;
