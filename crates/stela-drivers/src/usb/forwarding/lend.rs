// SPDX-License-Identifier: GPL-2.0-only
//! A forwarded device lent to a guest's USB function, one service turn at a
//! time (`--usb-forward`).
//!
//! The guest's function (`stela_soc::usb::forwarded`) answers its bus at
//! once and keeps what the guest asked; a turn takes that ([`Turn`]), runs
//! it on the device here ([`Lender::serve`]) and hands the answers back. A
//! control request runs to its end within the turn, as the controller's
//! EP0 operation waits for it; an interrupt or bulk transfer is submitted
//! and polled in later turns, one in flight per endpoint, as this owner
//! allows. A transfer whose endpoint was retired by a configuration or
//! alternate setting change completes as cancelled and is dropped; one
//! that completes after such a change carries the epoch it was asked at,
//! which the function compares with its own.
//!
//! Buffers: the claim configures the device once ([`Lender::claim`]) so its
//! first configuration's endpoint buffers are allocated while the probe's
//! DMA pages are at hand; a turn has none, and an operation needing more
//! (an alternate setting with endpoints the first configuration lacks)
//! fails as a request error.
use super::*;
use alloc::{collections::VecDeque, string::String};

/// What the guest asked of the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// A control request the device answers itself, with its OUT data.
    Control {
        id: u64,
        setup: [u8; 8],
        data: Vec<u8>,
    },
    /// SET_CONFIGURATION, as this owner's managed operation.
    Configure { id: u64, value: u8 },
    /// SET_INTERFACE, as this owner's managed operation.
    Interface { id: u64, number: u8, alternate: u8 },
    /// CLEAR_FEATURE(ENDPOINT_HALT), as this owner's managed operation.
    ClearHalt { id: u64, endpoint: u8 },
    /// One OUT packet for an interrupt or bulk endpoint.
    Out { endpoint: u8, data: Vec<u8> },
}

/// What the device answered, for the guest's function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The answer to the request `id`: its IN data (empty for one without),
    /// or `None` for a request error, which STALLs.
    Control { id: u64, data: Option<Vec<u8>> },
    /// One IN transfer's data from `endpoint`, asked at `epoch`.
    In {
        epoch: u64,
        endpoint: u8,
        data: Vec<u8>,
        /// The length asked for: shorter data ended with a short packet.
        requested: usize,
    },
    /// The endpoint stalled or failed, at `epoch`.
    Halted { epoch: u64, endpoint: u8 },
    /// The device is gone.
    Gone,
}

/// An IN endpoint to read, and how much.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub endpoint: u8,
    pub length: usize,
}

/// One turn's work: the requests in order, then the IN endpoints with
/// room, at the function's `epoch`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Turn {
    pub asks: Vec<Ask>,
    pub epoch: u64,
    pub wanted: Vec<Wanted>,
}

/// The device operations a lender runs: [`Device`]'s, and a test's.
pub trait Port {
    fn control(&mut self, setup: [u8; 8], out: &[u8]) -> Result<Vec<u8>, BlockError>;
    fn configure(&mut self, value: u8) -> Result<(), BlockError>;
    fn set_interface(&mut self, number: u8, alternate: u8) -> Result<(), BlockError>;
    fn clear_halt(&mut self, endpoint: u8) -> Result<(), BlockError>;
    fn cancel(&mut self, endpoint: u8) -> Result<(), BlockError>;
    fn submit(&mut self, endpoint: u8, length: usize, out: &[u8]) -> Result<Request, BlockError>;
    fn poll(&mut self, request: Request) -> Result<Option<Completion>, BlockError>;
    /// Whether the device can take nothing more: fenced, or no longer the
    /// device the claim took.
    fn gone(&self) -> bool;
}

/// A turn has no DMA pages: every buffer was allocated at the claim.
struct NoDma;
impl DmaAllocator for NoDma {
    fn allocate(&mut self, _: usize, _: usize) -> Result<DmaBuffer, BlockError> {
        Err(BlockError::NoDmaMemory)
    }
}

impl Port for Device {
    fn control(&mut self, setup: [u8; 8], out: &[u8]) -> Result<Vec<u8>, BlockError> {
        Device::control(self, setup, out)
    }
    fn configure(&mut self, value: u8) -> Result<(), BlockError> {
        Device::configure(self, value, &mut NoDma)
    }
    fn set_interface(&mut self, number: u8, alternate: u8) -> Result<(), BlockError> {
        Device::set_interface(self, number, alternate, &mut NoDma)
    }
    fn clear_halt(&mut self, endpoint: u8) -> Result<(), BlockError> {
        Device::clear_halt(self, endpoint)
    }
    fn cancel(&mut self, endpoint: u8) -> Result<(), BlockError> {
        Device::cancel(self, endpoint)
    }
    fn submit(&mut self, endpoint: u8, length: usize, out: &[u8]) -> Result<Request, BlockError> {
        Device::submit(self, endpoint, 0, length, out)
    }
    fn poll(&mut self, request: Request) -> Result<Option<Completion>, BlockError> {
        Device::poll(self, request)
    }
    fn gone(&self) -> bool {
        self.fenced() || self.validate_identity().is_err()
    }
}

/// What the lender did, for the log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counters {
    pub control: u64,
    pub refused: u64,
    pub transfers: u64,
    pub halted: u64,
    pub dropped: u64,
    /// The last error a request or transfer met, for the log.
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Flight {
    request: Request,
    epoch: u64,
    length: usize,
}

pub struct Lender<P: Port = Device> {
    port: P,
    /// One transfer in flight per endpoint.
    flights: BTreeMap<u8, Flight>,
    /// OUT packets waiting for their endpoint's flight to end.
    out: BTreeMap<u8, VecDeque<Vec<u8>>>,
    gone_told: bool,
    counters: Counters,
}

impl Lender<Device> {
    /// Takes `device` for a guest: configuration `value`, the one the
    /// guest is shown, is set and cleared again, which allocates its
    /// endpoint buffers from `dma` now, as a turn has no DMA pages.
    pub fn claim(
        mut device: Device,
        value: u8,
        dma: &mut dyn DmaAllocator,
    ) -> Result<Self, BlockError> {
        if !device.inventory.iter().any(|c| c.value == value) {
            return Err(BlockError::Unsupported(
                "forwarded device lacks the configuration shown to the guest",
            ));
        }
        device.configure(value, dma)?;
        device.configure(0, dma)?;
        Ok(Self::new(device))
    }

    pub fn device(&self) -> &Device {
        &self.port
    }
}

impl<P: Port> Lender<P> {
    pub fn new(port: P) -> Self {
        Self {
            port,
            flights: BTreeMap::new(),
            out: BTreeMap::new(),
            gone_told: false,
            counters: Counters::default(),
        }
    }

    pub fn counters(&self) -> &Counters {
        &self.counters
    }

    /// Whether the guest was told the device is gone.
    pub fn gone(&self) -> bool {
        self.gone_told
    }

    fn failed(&mut self, error: &BlockError) {
        self.counters.last_error = Some(alloc::format!("{error:?}"));
    }

    /// Runs `turn` on the device; the answers, in order.
    pub fn serve(&mut self, turn: Turn) -> Vec<Answer> {
        let mut answers = Vec::new();
        if self.port.gone() {
            if !core::mem::replace(&mut self.gone_told, true) {
                answers.push(Answer::Gone);
            }
            return answers;
        }
        for ask in turn.asks {
            self.ask(ask, &mut answers);
        }
        self.land(&mut answers);
        self.launch(turn.epoch, &turn.wanted);
        if self.port.gone() && !core::mem::replace(&mut self.gone_told, true) {
            answers.push(Answer::Gone);
        }
        answers
    }

    fn ask(&mut self, ask: Ask, answers: &mut Vec<Answer>) {
        let (id, result) = match ask {
            Ask::Out { endpoint, data } => {
                self.out.entry(endpoint).or_default().push_back(data);
                return;
            }
            Ask::Control { id, setup, data } => {
                self.counters.control += 1;
                (id, self.port.control(setup, &data))
            }
            Ask::Configure { id, value } => {
                // Every endpoint is retired: what waits for one is stale.
                self.out.clear();
                (id, self.port.configure(value).map(|()| Vec::new()))
            }
            Ask::Interface {
                id,
                number,
                alternate,
            } => (
                id,
                self.port
                    .set_interface(number, alternate)
                    .map(|()| Vec::new()),
            ),
            Ask::ClearHalt { id, endpoint } => {
                self.out.remove(&endpoint);
                // The halt clear needs an idle endpoint.
                if self.flights.contains_key(&endpoint) {
                    if let Err(error) = self.port.cancel(endpoint) {
                        self.failed(&error);
                    }
                    self.land(answers);
                    self.flights.remove(&endpoint);
                }
                (id, self.port.clear_halt(endpoint).map(|()| Vec::new()))
            }
        };
        let data = match result {
            Ok(data) => Some(data),
            Err(error) => {
                self.counters.refused += 1;
                self.failed(&error);
                None
            }
        };
        answers.push(Answer::Control { id, data });
    }

    /// The transfers that ended.
    fn land(&mut self, answers: &mut Vec<Answer>) {
        let flights: Vec<(u8, Flight)> = self.flights.iter().map(|(&e, &f)| (e, f)).collect();
        for (endpoint, flight) in flights {
            match self.port.poll(flight.request) {
                Ok(None) => {}
                Ok(Some(completion)) => {
                    self.flights.remove(&endpoint);
                    match completion.status {
                        Status::Complete => {
                            self.counters.transfers += 1;
                            if endpoint & 0x80 != 0 {
                                answers.push(Answer::In {
                                    epoch: flight.epoch,
                                    endpoint,
                                    data: completion.data,
                                    requested: flight.length,
                                });
                            }
                        }
                        Status::Failed(error) => {
                            self.counters.halted += 1;
                            self.failed(&error);
                            self.out.remove(&endpoint);
                            answers.push(Answer::Halted {
                                epoch: flight.epoch,
                                endpoint,
                            });
                        }
                        Status::Cancelled | Status::Isochronous(_) => {
                            self.counters.dropped += 1;
                        }
                    }
                }
                Err(error) => {
                    // Its request is no longer this owner's: forget it, as
                    // a retired endpoint's.
                    self.flights.remove(&endpoint);
                    self.counters.dropped += 1;
                    self.failed(&error);
                }
            }
        }
    }

    /// Submits what waits: OUT packets first, then the IN reads wanted.
    fn launch(&mut self, epoch: u64, wanted: &[Wanted]) {
        let endpoints: Vec<u8> = self.out.keys().copied().collect();
        for endpoint in endpoints {
            if self.flights.contains_key(&endpoint) {
                continue;
            }
            let Some(data) = self.out.get_mut(&endpoint).and_then(VecDeque::pop_front) else {
                continue;
            };
            match self.port.submit(endpoint, data.len(), &data) {
                Ok(request) => {
                    self.flights.insert(
                        endpoint,
                        Flight {
                            request,
                            epoch,
                            length: data.len(),
                        },
                    );
                }
                Err(error) => {
                    self.counters.dropped += 1;
                    self.failed(&error);
                }
            }
        }
        self.out.retain(|_, queue| !queue.is_empty());
        for want in wanted {
            if self.flights.contains_key(&want.endpoint) {
                continue;
            }
            match self.port.submit(want.endpoint, want.length, &[]) {
                Ok(request) => {
                    self.flights.insert(
                        want.endpoint,
                        Flight {
                            request,
                            epoch,
                            length: want.length,
                        },
                    );
                }
                Err(error) => self.failed(&error),
            }
        }
    }
}

#[cfg(test)]
mod tests;
