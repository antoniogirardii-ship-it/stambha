use super::*;
use crate::usb::control::tests::setup;
use alloc::vec;

/// Logitech's G213 keyboard (046d:c336), as the host enumerated it: a
/// full-speed composite of a boot keyboard and a HID interface whose
/// vendor collection the maker's utility talks to.
fn g213() -> Identity {
    let device = [
        18, 1, 0x00, 0x02, 0, 0, 0, 64, 0x6d, 0x04, 0x36, 0xc3, 0x01, 0x09, 1, 2, 3, 1,
    ];
    let mut configuration = vec![9, 2, 59, 0, 2, 1, 4, 0xa0, 0xfa];
    configuration.extend([9, 4, 0, 0, 1, 3, 1, 1, 0]);
    configuration.extend([9, 0x21, 0x11, 0x01, 0, 1, 0x22, 0x41, 0]);
    configuration.extend([7, 5, 0x81, 3, 8, 0, 1]);
    configuration.extend([9, 4, 1, 0, 1, 3, 0, 0, 0]);
    configuration.extend([9, 0x21, 0x11, 0x01, 0, 1, 0x22, 0x77, 0]);
    configuration.extend([7, 5, 0x82, 3, 64, 0, 1]);
    assert_eq!(configuration.len(), 59);
    Identity {
        device,
        configuration,
        speed: Speed::Full,
    }
}

/// A control transfer packet by packet; a NAK runs `host` once, as a
/// service turn between the guest controller's retries would. `Err` is a
/// STALL.
fn transfer(
    f: &mut Forwarded,
    raw: [u8; 8],
    out: &[u8],
    host: &mut dyn FnMut(&mut Forwarded),
) -> core::result::Result<Vec<u8>, ()> {
    assert_eq!(
        f.packet(0, Token::Setup, &mut raw.clone()),
        Ok(Reply::Ack(8))
    );
    let length = usize::from(u16::from_le_bytes([raw[6], raw[7]]));
    let mut data = Vec::new();
    let mut naks = 0;
    let mut retry = |f: &mut Forwarded, reply: Reply| {
        if reply == Reply::Nak {
            naks += 1;
            assert!(naks < 8, "the host never answered");
            host(f);
            true
        } else {
            false
        }
    };
    if raw[0] & 0x80 != 0 {
        while data.len() < length {
            let mut packet = [0u8; 64];
            match f.packet(0, Token::In, &mut packet).unwrap() {
                Reply::Ack(n) => {
                    data.extend_from_slice(&packet[..n]);
                    if n < 64 {
                        break;
                    }
                }
                Reply::Stall => return Err(()),
                Reply::Nak => {
                    retry(f, Reply::Nak);
                }
            }
        }
        match f.packet(0, Token::Out, &mut []).unwrap() {
            Reply::Ack(0) => Ok(data),
            _ => Err(()),
        }
    } else {
        for chunk in out.chunks(64) {
            if f.packet(0, Token::Out, &mut chunk.to_vec()).unwrap() == Reply::Stall {
                return Err(());
            }
        }
        loop {
            match f.packet(0, Token::In, &mut []).unwrap() {
                Reply::Ack(0) => return Ok(data),
                Reply::Nak => {
                    retry(f, Reply::Nak);
                }
                _ => return Err(()),
            }
        }
    }
}

/// A host that answers every request as `answer` says, and records them.
fn host_answering<'a>(
    log: &'a mut Vec<Ask>,
    answer: impl Fn(&Ask) -> Option<Vec<u8>> + 'a,
) -> impl FnMut(&mut Forwarded) + 'a {
    move |f: &mut Forwarded| {
        let turn = f.take();
        let mut answers = Vec::new();
        for ask in turn.asks {
            let id = match &ask {
                Ask::Control { id, .. }
                | Ask::Configure { id, .. }
                | Ask::Interface { id, .. }
                | Ask::ClearHalt { id, .. } => Some(*id),
                Ask::Out { .. } => None,
            };
            if let Some(id) = id {
                answers.push(Answer::Control {
                    id,
                    data: answer(&ask),
                });
            }
            log.push(ask);
        }
        f.deliver(answers);
    }
}

fn configured() -> Forwarded {
    let mut f = Forwarded::new(g213()).unwrap();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    transfer(&mut f, setup(0, SET_ADDRESS, 5, 0, 0), &[], &mut host).unwrap();
    transfer(&mut f, setup(0, SET_CONFIGURATION, 1, 0, 0), &[], &mut host).unwrap();
    f
}

#[test]
fn enumeration_reads_the_devices_own_descriptors_without_its_remote_wakeup() {
    let mut f = Forwarded::new(g213()).unwrap();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| panic!("answered here"));
    let device = transfer(
        &mut f,
        setup(0x80, GET_DESCRIPTOR, 0x0100, 0, 18),
        &[],
        &mut host,
    );
    assert_eq!(device.unwrap(), g213().device.to_vec());
    let configuration = transfer(
        &mut f,
        setup(0x80, GET_DESCRIPTOR, 0x0200, 0, 255),
        &[],
        &mut host,
    )
    .unwrap();
    assert_eq!(configuration.len(), 59);
    assert_eq!(configuration[7], 0x80, "no remote wakeup");
    assert_eq!(&configuration[9..], &g213().configuration[9..]);
    // A full-speed device has no qualifier.
    assert!(
        transfer(
            &mut f,
            setup(0x80, GET_DESCRIPTOR, 0x0600, 0, 10),
            &[],
            &mut host
        )
        .is_err()
    );
    drop(host);
    assert!(log.is_empty());
}

#[test]
fn a_string_waits_for_the_host_s_device() {
    let mut f = Forwarded::new(g213()).unwrap();
    let mut log = Vec::new();
    let product: Vec<u8> = {
        let mut bytes = vec![0, 3];
        bytes.extend(
            "Gaming Keyboard G213"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        bytes[0] = bytes.len() as u8;
        bytes
    };
    let answer = product.clone();
    let mut host = host_answering(&mut log, move |_| Some(answer.clone()));
    let read = transfer(
        &mut f,
        setup(0x80, GET_DESCRIPTOR, 0x0302, 0x0409, 255),
        &[],
        &mut host,
    );
    assert_eq!(read.unwrap(), product);
    drop(host);
    assert_eq!(
        log,
        vec![Ask::Control {
            id: 1,
            setup: setup(0x80, GET_DESCRIPTOR, 0x0302, 0x0409, 255),
            data: Vec::new(),
        }]
    );
}

#[test]
fn set_configuration_is_the_host_s_managed_operation() {
    let mut f = Forwarded::new(g213()).unwrap();
    assert!(f.take().wanted.is_empty(), "unconfigured");
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    transfer(&mut f, setup(0, SET_ADDRESS, 5, 0, 0), &[], &mut host).unwrap();
    transfer(&mut f, setup(0, SET_CONFIGURATION, 1, 0, 0), &[], &mut host).unwrap();
    let got = transfer(
        &mut f,
        setup(0x80, GET_CONFIGURATION, 0, 0, 1),
        &[],
        &mut host,
    );
    assert_eq!(got.unwrap(), vec![1]);
    // Only the configuration it has.
    assert!(transfer(&mut f, setup(0, SET_CONFIGURATION, 2, 0, 0), &[], &mut host).is_err());
    drop(host);
    assert_eq!(log, vec![Ask::Configure { id: 1, value: 1 }]);
    let turn = f.take();
    assert_eq!(
        turn.wanted,
        vec![
            Wanted {
                endpoint: 0x81,
                length: 8
            },
            Wanted {
                endpoint: 0x82,
                length: 64
            }
        ]
    );
}

#[test]
fn a_refused_configuration_stalls_and_leaves_the_device_unconfigured() {
    let mut f = Forwarded::new(g213()).unwrap();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| None);
    assert!(transfer(&mut f, setup(0, SET_CONFIGURATION, 1, 0, 0), &[], &mut host).is_err());
    drop(host);
    assert_eq!(f.counters().configured, 0);
    assert!(f.take().wanted.is_empty());
}

#[test]
fn keys_arrive_as_the_host_s_interrupt_transfers() {
    let mut f = configured();
    assert_eq!(f.ready_at(0x81), None);
    let mut packet = [0u8; 8];
    assert_eq!(f.packet(0x81, Token::In, &mut packet), Ok(Reply::Nak));
    let epoch = f.take().epoch;
    let report = vec![0, 0, 4, 0, 0, 0, 0, 0];
    f.deliver([Answer::In {
        epoch,
        endpoint: 0x81,
        data: report.clone(),
        requested: 8,
    }]);
    assert_eq!(f.ready_at(0x81), Some(0));
    assert_eq!(f.packet(0x81, Token::In, &mut packet), Ok(Reply::Ack(8)));
    assert_eq!(packet.to_vec(), report);
    assert_eq!(f.ready_at(0x81), None);
    assert_eq!(f.counters().in_packets, 1);
}

#[test]
fn a_short_hid_report_ends_with_its_short_packet() {
    let mut f = configured();
    let epoch = f.take().epoch;
    // A 20-byte HID++ answer on the 64-byte endpoint.
    f.deliver([Answer::In {
        epoch,
        endpoint: 0x82,
        data: vec![0x11; 20],
        requested: 64,
    }]);
    let mut packet = [0u8; 64];
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Ack(20)));
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Nak));
}

#[test]
fn a_full_transfer_ended_early_gets_its_zero_length_packet() {
    let mut f = configured();
    let epoch = f.take().epoch;
    f.deliver([Answer::In {
        epoch,
        endpoint: 0x82,
        data: vec![0x22; 64],
        requested: 128,
    }]);
    let mut packet = [0u8; 64];
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Ack(64)));
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Ack(0)));
}

#[test]
fn hid_plus_plus_goes_out_as_a_set_report_with_its_data() {
    let mut f = configured();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    let message = [
        0x11, 0xff, 0x00, 0x1a, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let set_report = setup(0x21, 0x09, 0x0211, 1, 20);
    transfer(&mut f, set_report, &message, &mut host).unwrap();
    drop(host);
    assert_eq!(
        log,
        vec![Ask::Control {
            id: 2,
            setup: set_report,
            data: message.to_vec(),
        }]
    );
}

#[test]
fn a_report_descriptor_is_the_device_s_own() {
    let mut f = configured();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(vec![0x05, 0x01, 0x09, 0x06]));
    let read = transfer(
        &mut f,
        setup(0x81, GET_DESCRIPTOR, 0x2200, 0, 0x41),
        &[],
        &mut host,
    );
    assert_eq!(read.unwrap(), vec![0x05, 0x01, 0x09, 0x06]);
}

#[test]
fn reports_from_before_a_new_configuration_are_dropped() {
    let mut f = configured();
    let old = f.take().epoch;
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    transfer(&mut f, setup(0, SET_CONFIGURATION, 1, 0, 0), &[], &mut host).unwrap();
    drop(host);
    f.deliver([Answer::In {
        epoch: old,
        endpoint: 0x81,
        data: vec![0; 8],
        requested: 8,
    }]);
    assert_eq!(f.ready_at(0x81), None);
    assert_eq!(f.counters().dropped, 1);
}

#[test]
fn a_halted_endpoint_stalls_until_its_halt_is_cleared() {
    let mut f = configured();
    let epoch = f.take().epoch;
    f.deliver([Answer::Halted {
        epoch,
        endpoint: 0x82,
    }]);
    assert_eq!(f.ready_at(0x82), Some(0));
    let mut packet = [0u8; 64];
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Stall));
    assert!(f.take().wanted.iter().all(|w| w.endpoint != 0x82));
    let status = |f: &mut Forwarded| {
        let mut log = Vec::new();
        let mut host = host_answering(&mut log, |_| panic!("answered here"));
        transfer(f, setup(0x82, GET_STATUS, 0, 0x82, 2), &[], &mut host).unwrap()
    };
    assert_eq!(status(&mut f), vec![1, 0]);
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    transfer(&mut f, setup(2, CLEAR_FEATURE, 0, 0x82, 0), &[], &mut host).unwrap();
    drop(host);
    assert!(matches!(log[0], Ask::ClearHalt { endpoint: 0x82, .. }));
    assert_eq!(status(&mut f), vec![0, 0]);
    assert_eq!(f.packet(0x82, Token::In, &mut packet), Ok(Reply::Nak));
}

#[test]
fn a_device_that_left_stalls_everything() {
    let mut f = configured();
    f.deliver([Answer::Gone]);
    let mut packet = [0u8; 8];
    assert_eq!(f.packet(0x81, Token::In, &mut packet), Ok(Reply::Stall));
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| panic!("nothing asked"));
    assert!(
        transfer(
            &mut f,
            setup(0x80, GET_DESCRIPTOR, 0x0302, 0x0409, 255),
            &[],
            &mut host
        )
        .is_err()
    );
    drop(host);
    assert!(f.take().wanted.is_empty());
}

#[test]
fn a_device_that_left_disconnects_and_one_lent_again_enumerates_anew() {
    let mut f = configured();
    assert!(f.attached());
    f.deliver([Answer::Gone]);
    assert!(!f.attached());
    f.reattach();
    assert!(f.attached());
    assert_eq!(f.counters().configured, 0);
    // The guest enumerates it as plugged in: its descriptors are answered
    // here, and its configuration is the host's managed operation again.
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| Some(Vec::new()));
    let device = transfer(
        &mut f,
        setup(0x80, GET_DESCRIPTOR, 0x0100, 0, 18),
        &[],
        &mut host,
    );
    assert_eq!(device.unwrap(), g213().device);
    transfer(&mut f, setup(0, SET_ADDRESS, 7, 0, 0), &[], &mut host).unwrap();
    transfer(&mut f, setup(0, SET_CONFIGURATION, 1, 0, 0), &[], &mut host).unwrap();
    drop(host);
    assert_eq!(f.counters().configured, 1);
    assert!(
        log.iter().any(|ask| matches!(ask, Ask::Configure { .. })),
        "{log:?}"
    );
}

#[test]
fn a_bus_reset_forgets_the_configuration() {
    let mut f = configured();
    f.reset().unwrap();
    assert_eq!(f.counters().configured, 0);
    assert!(f.take().wanted.is_empty());
    let mut packet = [0u8; 8];
    assert_eq!(f.packet(0x81, Token::In, &mut packet), Ok(Reply::Stall));
}

#[test]
fn the_interface_settings_are_answered_here() {
    let mut f = configured();
    let mut log = Vec::new();
    let mut host = host_answering(&mut log, |_| panic!("answered here"));
    let got = transfer(&mut f, setup(0x81, GET_INTERFACE, 0, 1, 1), &[], &mut host);
    assert_eq!(got.unwrap(), vec![0]);
    // Interface 1 has no alternate 1.
    assert!(transfer(&mut f, setup(1, SET_INTERFACE, 1, 1, 0), &[], &mut host).is_err());
}

#[test]
fn identity_names_its_ids() {
    assert_eq!(g213().ids(), (0x046d, 0xc336));
}
