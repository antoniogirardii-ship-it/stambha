//! Host USB devices lent whole (`--usb-forward`): their ports, after every
//! other function's, at their own speed, and the host's turn through the
//! machine.
use super::trackpad::cabled;
use super::*;
use crate::usb::{
    Reply, Token,
    control::{
        GET_DESCRIPTOR, SET_ADDRESS, SET_CONFIGURATION,
        tests::{setup, transfer},
    },
    forwarded::{Answer, Ask, Identity},
    hub::Ports,
};

/// Logitech's G213 keyboard, as the host enumerated it.
fn g213() -> Identity {
    let device = [
        18, 1, 0x00, 0x02, 0, 0, 0, 64, 0x6d, 0x04, 0x36, 0xc3, 0x01, 0x09, 1, 2, 3, 1,
    ];
    let mut configuration = vec![9, 2, 34, 0, 1, 1, 4, 0xa0, 0xfa];
    configuration.extend([9, 4, 0, 0, 1, 3, 1, 1, 0]);
    configuration.extend([9, 0x21, 0x11, 0x01, 0, 1, 0x22, 0x41, 0]);
    configuration.extend([7, 5, 0x81, 3, 8, 0, 1]);
    Identity {
        device,
        configuration,
        speed: Speed::Full,
    }
}

fn hub(d: &mut AppleDevices) -> &mut Attachments {
    &mut d.usb_masters[0].peripheral.as_mut().unwrap().ports
}

#[test]
fn a_lent_device_takes_the_last_port_at_its_own_speed() {
    let mut d = cabled(UsbCables {
        audio: true,
        forwarded: vec![g213()],
        ..UsbCables::default()
    });
    let ports = hub(&mut d);
    assert_eq!(ports.count(), 3);
    assert_eq!(ports.speed(2), Speed::Full);
    // The speaker keeps its port.
    assert_eq!(ports.speed(1), Speed::High);
    let device = transfer(
        ports.function(2),
        setup(0x80, GET_DESCRIPTOR, 0x100, 0, 18),
        &[],
    )
    .unwrap();
    assert_eq!(&device[8..12], &[0x6d, 0x04, 0x36, 0xc3]);
    assert_eq!(d.forwarded_count(), 1);
}

#[test]
fn the_ports_left_for_lent_devices() {
    assert_eq!(UsbCables::forward_ports(true, true, false, true, 3), 0);
    assert_eq!(UsbCables::forward_ports(false, false, false, false, 0), 6);
}

#[test]
fn the_host_s_turn_goes_through_the_machine() {
    let mut d = cabled(UsbCables {
        forwarded: vec![g213()],
        ..UsbCables::default()
    });
    let keyboard = hub(&mut d).function(1);
    assert_eq!(
        keyboard.packet(0, Token::Setup, &mut setup(0, SET_ADDRESS, 3, 0, 0)),
        Ok(Reply::Ack(8))
    );
    assert_eq!(keyboard.packet(0, Token::In, &mut []), Ok(Reply::Ack(0)));
    assert_eq!(
        keyboard.packet(0, Token::Setup, &mut setup(0, SET_CONFIGURATION, 1, 0, 0)),
        Ok(Reply::Ack(8))
    );
    assert_eq!(keyboard.packet(0, Token::In, &mut []), Ok(Reply::Nak));
    let turn = d.forwarded_take(0).unwrap();
    assert_eq!(turn.asks, vec![Ask::Configure { id: 1, value: 1 }]);
    d.forwarded_deliver(
        0,
        vec![Answer::Control {
            id: 1,
            data: Some(Vec::new()),
        }],
    );
    let keyboard = hub(&mut d).function(1);
    assert_eq!(keyboard.packet(0, Token::In, &mut []), Ok(Reply::Ack(0)));
    let turn = d.forwarded_take(0).unwrap();
    assert_eq!(turn.wanted.len(), 1);
    d.forwarded_deliver(
        0,
        vec![Answer::In {
            epoch: turn.epoch,
            endpoint: 0x81,
            data: vec![0, 0, 4, 0, 0, 0, 0, 0],
            requested: 8,
        }],
    );
    let keyboard = hub(&mut d).function(1);
    let mut report = [0u8; 8];
    assert_eq!(
        keyboard.packet(0x81, Token::In, &mut report),
        Ok(Reply::Ack(8))
    );
    assert_eq!(report[2], 4);
    assert_eq!(d.forwarded_counters(0).unwrap().configured, 1);
}
