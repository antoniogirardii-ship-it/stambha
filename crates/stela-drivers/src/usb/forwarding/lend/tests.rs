use super::*;
use alloc::vec;

/// A device answering as scripted, recording what it was asked.
#[derive(Default)]
struct Fake {
    log: Vec<String>,
    next: u64,
    /// Transfers in flight: request, endpoint, length.
    flying: Vec<(Request, u8, usize)>,
    /// What each endpoint's next transfer completes with.
    results: BTreeMap<u8, VecDeque<Status>>,
    data: BTreeMap<u8, Vec<u8>>,
    stall_controls: bool,
    gone: bool,
}

impl Port for Fake {
    fn control(&mut self, setup: [u8; 8], out: &[u8]) -> Result<Vec<u8>, BlockError> {
        self.log
            .push(alloc::format!("control {setup:02x?} {out:02x?}"));
        if self.stall_controls {
            return Err(BlockError::Device { status: 6 });
        }
        Ok(if setup[0] & 0x80 != 0 {
            vec![0xab; usize::from(setup[6])]
        } else {
            Vec::new()
        })
    }
    fn configure(&mut self, value: u8) -> Result<(), BlockError> {
        self.log.push(alloc::format!("configure {value}"));
        // Every endpoint retires: its transfer completes as cancelled.
        for (request, endpoint, _) in core::mem::take(&mut self.flying) {
            self.flying.push((request, endpoint, usize::MAX));
        }
        Ok(())
    }
    fn set_interface(&mut self, number: u8, alternate: u8) -> Result<(), BlockError> {
        self.log
            .push(alloc::format!("interface {number} {alternate}"));
        Err(BlockError::NoDmaMemory)
    }
    fn clear_halt(&mut self, endpoint: u8) -> Result<(), BlockError> {
        self.log.push(alloc::format!("clear {endpoint:02x}"));
        Ok(())
    }
    fn cancel(&mut self, endpoint: u8) -> Result<(), BlockError> {
        self.log.push(alloc::format!("cancel {endpoint:02x}"));
        for flight in &mut self.flying {
            if flight.1 == endpoint {
                flight.2 = usize::MAX;
            }
        }
        Ok(())
    }
    fn submit(&mut self, endpoint: u8, length: usize, out: &[u8]) -> Result<Request, BlockError> {
        self.log
            .push(alloc::format!("submit {endpoint:02x} {length} {out:02x?}"));
        self.next += 1;
        let request = Request(self.next);
        self.flying.push((request, endpoint, length));
        Ok(request)
    }
    fn poll(&mut self, request: Request) -> Result<Option<Completion>, BlockError> {
        let Some(index) = self.flying.iter().position(|f| f.0 == request) else {
            return Err(BlockError::Unsupported("unknown request"));
        };
        let (_, endpoint, length) = self.flying[index];
        let status = if length == usize::MAX {
            Status::Cancelled
        } else {
            match self
                .results
                .get_mut(&endpoint)
                .and_then(VecDeque::pop_front)
            {
                Some(status) => status,
                None => return Ok(None),
            }
        };
        self.flying.remove(index);
        let data = match status {
            Status::Complete if endpoint & 0x80 != 0 => {
                self.data.get(&endpoint).cloned().unwrap_or_default()
            }
            _ => Vec::new(),
        };
        Ok(Some(Completion {
            request,
            endpoint,
            status,
            actual: Some(data.len()),
            data,
            packets: Vec::new(),
        }))
    }
    fn gone(&self) -> bool {
        self.gone
    }
}

fn turn(asks: Vec<Ask>, epoch: u64, wanted: &[(u8, usize)]) -> Turn {
    Turn {
        asks,
        epoch,
        wanted: wanted
            .iter()
            .map(|&(endpoint, length)| Wanted { endpoint, length })
            .collect(),
    }
}

#[test]
fn a_control_request_runs_within_its_turn() {
    let mut lender = Lender::new(Fake::default());
    let setup = [0x80, 6, 2, 3, 0x09, 0x04, 4, 0];
    let answers = lender.serve(turn(
        vec![Ask::Control {
            id: 7,
            setup,
            data: Vec::new(),
        }],
        0,
        &[],
    ));
    assert_eq!(
        answers,
        vec![Answer::Control {
            id: 7,
            data: Some(vec![0xab; 4])
        }]
    );
    assert_eq!(lender.counters().control, 1);
}

#[test]
fn a_stalled_request_is_a_request_error() {
    let mut lender = Lender::new(Fake {
        stall_controls: true,
        ..Fake::default()
    });
    let answers = lender.serve(turn(
        vec![Ask::Control {
            id: 1,
            setup: [0x21, 9, 0x11, 2, 1, 0, 1, 0],
            data: vec![0x11],
        }],
        0,
        &[],
    ));
    assert_eq!(answers, vec![Answer::Control { id: 1, data: None }]);
    assert_eq!(lender.counters().refused, 1);
    assert!(lender.counters().last_error.is_some());
}

#[test]
fn an_interrupt_endpoint_is_read_one_transfer_at_a_time() {
    let mut fake = Fake::default();
    fake.data.insert(0x81, vec![0, 0, 4, 0, 0, 0, 0, 0]);
    let mut lender = Lender::new(fake);
    let answers = lender.serve(turn(vec![], 3, &[(0x81, 8)]));
    assert!(answers.is_empty());
    // Wanted again while in flight: not submitted twice.
    lender.serve(turn(vec![], 3, &[(0x81, 8)]));
    assert_eq!(
        lender.port.log,
        vec![String::from("submit 81 8 []")],
        "one in flight"
    );
    lender
        .port
        .results
        .entry(0x81)
        .or_default()
        .push_back(Status::Complete);
    let answers = lender.serve(turn(vec![], 3, &[(0x81, 8)]));
    assert_eq!(
        answers,
        vec![Answer::In {
            epoch: 3,
            endpoint: 0x81,
            data: vec![0, 0, 4, 0, 0, 0, 0, 0],
            requested: 8,
        }]
    );
    assert_eq!(lender.port.log.len(), 2, "read again at once");
}

#[test]
fn a_configuration_cancels_what_was_in_flight() {
    let mut lender = Lender::new(Fake::default());
    lender.serve(turn(vec![], 0, &[(0x81, 8)]));
    let answers = lender.serve(turn(vec![Ask::Configure { id: 4, value: 1 }], 0, &[]));
    assert_eq!(
        answers,
        vec![Answer::Control {
            id: 4,
            data: Some(Vec::new())
        }]
    );
    assert_eq!(lender.counters().dropped, 1);
    assert!(lender.flights.is_empty());
}

#[test]
fn out_packets_go_in_order_one_at_a_time() {
    let mut lender = Lender::new(Fake::default());
    lender.serve(turn(
        vec![
            Ask::Out {
                endpoint: 2,
                data: vec![1],
            },
            Ask::Out {
                endpoint: 2,
                data: vec![2],
            },
        ],
        0,
        &[],
    ));
    assert_eq!(lender.port.log, vec![String::from("submit 02 1 [01]")]);
    lender
        .port
        .results
        .entry(2)
        .or_default()
        .push_back(Status::Complete);
    let answers = lender.serve(turn(vec![], 0, &[]));
    assert!(
        answers.is_empty(),
        "an OUT completion tells the guest nothing"
    );
    assert_eq!(lender.port.log[1], "submit 02 1 [02]");
}

#[test]
fn a_failed_transfer_halts_its_endpoint() {
    let mut lender = Lender::new(Fake::default());
    lender.serve(turn(vec![], 5, &[(0x82, 64)]));
    lender
        .port
        .results
        .entry(0x82)
        .or_default()
        .push_back(Status::Failed(BlockError::Device { status: 6 }));
    let answers = lender.serve(turn(vec![], 5, &[]));
    assert_eq!(
        answers,
        vec![Answer::Halted {
            epoch: 5,
            endpoint: 0x82
        }]
    );
    assert_eq!(lender.counters().halted, 1);
}

#[test]
fn a_halt_clear_first_idles_its_endpoint() {
    let mut lender = Lender::new(Fake::default());
    lender.serve(turn(vec![], 0, &[(0x82, 64)]));
    let answers = lender.serve(turn(
        vec![Ask::ClearHalt {
            id: 9,
            endpoint: 0x82,
        }],
        0,
        &[],
    ));
    assert_eq!(
        answers,
        vec![Answer::Control {
            id: 9,
            data: Some(Vec::new())
        }]
    );
    assert_eq!(&lender.port.log[1..], ["cancel 82", "clear 82"]);
    assert!(lender.flights.is_empty());
}

#[test]
fn an_alternate_without_buffers_is_a_request_error() {
    let mut lender = Lender::new(Fake::default());
    let answers = lender.serve(turn(
        vec![Ask::Interface {
            id: 2,
            number: 1,
            alternate: 1,
        }],
        0,
        &[],
    ));
    assert_eq!(answers, vec![Answer::Control { id: 2, data: None }]);
}

#[test]
fn a_device_that_left_is_told_once() {
    let mut lender = Lender::new(Fake {
        gone: true,
        ..Fake::default()
    });
    assert_eq!(lender.serve(Turn::default()), vec![Answer::Gone]);
    assert!(lender.serve(turn(vec![], 0, &[(0x81, 8)])).is_empty());
    assert!(lender.port.log.is_empty());
}

/// The probe binds nothing to a device the boot lends whole and reports
/// it for the claim; with the reservation gone it is a keyboard again.
#[test]
fn a_reserved_keyboard_is_left_for_the_guest() {
    use crate::usb::xhci::{self, model::*};
    use alloc::rc::Rc;
    use core::cell::RefCell;
    let keyboard = |shared: &xhci::Shared| {
        let configuration = vec![
            9, 2, 34, 0, 1, 1, 0, 0xa0, 0xfa, 9, 4, 0, 0, 1, 3, 1, 1, 0, 9, 0x21, 0x11, 0x01, 0, 1,
            0x22, 0x41, 0, 7, 5, 0x81, 3, 8, 0, 1,
        ];
        xhci::Device {
            id: shared.borrow().test_device_id(1).unwrap(),
            vendor_ethernet_revision: None,
            vendor_ethernet_tcr: None,
            slot: 1,
            speed: 1,
            location: "modeled G213".into(),
            descriptor: [
                18, 1, 0, 2, 0, 0, 0, 64, 0x6d, 0x04, 0x36, 0xc3, 0x01, 0x09, 1, 2, 3, 1,
            ],
            configurations: vec![configuration.clone()],
            configuration,
            manufacturer: None,
            product: Some("Gaming Keyboard G213".into()),
            serial: None,
            language: None,
        }
    };
    let mut dma = crate::bus::dma::TestRegion::new(128 * 1024 * 8);
    let (controller, _model) = unconfigured_cancellation_controller(&mut dma);
    let shared: xhci::Shared = Rc::new(RefCell::new(controller));
    super::super::reserve(&[(0x046d, 0xc336)]);
    let mut found = xhci::Found::default();
    bind(&shared, keyboard(&shared), &mut dma, &mut found);
    super::super::reserve(&[]);
    assert_eq!(found.forwardable.len(), 1);
    assert!(found.inputs.is_empty());
    assert!(
        found
            .unused
            .iter()
            .any(|(what, why)| what.contains("G213") && *why == super::super::RESERVED_REASON)
    );
}

#[test]
fn reservations_name_vendor_and_product() {
    let g213 = [
        18, 1, 0, 2, 0, 0, 0, 64, 0x6d, 0x04, 0x36, 0xc3, 0x01, 0x09, 1, 2, 3, 1,
    ];
    let mut other = g213;
    other[10] = 0x37;
    super::super::reserve(&[(0x046d, 0xc336)]);
    let (yes, no) = (
        super::super::reserved(&g213),
        super::super::reserved(&other),
    );
    super::super::reserve(&[]);
    assert!(yes && !no);
    assert!(!super::super::reserved(&g213));
}
