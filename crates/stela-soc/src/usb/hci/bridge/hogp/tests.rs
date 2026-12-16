//! The MX Master 2S's discovery and reports as boot 15 of Antonio's log
//! shows them (`att:` lines), byte for byte.
use super::*;
use alloc::vec;

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

const HANDLE: u16 = 0x0040;

/// A request and its response, as macOS asked and the mouse answered.
fn ask(hogp: &mut Hogp, request: &str, response: &str) {
    assert!(!hogp.pdu(true, HANDLE, &bytes(request), true));
    assert!(!hogp.pdu(false, HANDLE, &bytes(response), true));
}

/// The HID service's discovery: declarations, the Report Map in a read and
/// five blobs, the descriptors and the Report References.
fn discovered() -> Hogp {
    let mut hogp = Hogp::default();
    hogp.opened_le(HANDLE);
    ask(
        &mut hogp,
        "081f003e000328",
        "090720000221004a2a2200122300222a25000e2600322a",
    );
    ask(
        &mut hogp,
        "0827003e000328",
        "09072700122800332a2a00022b004b2a2c00122d004d2a",
    );
    ask(
        &mut hogp,
        "082e003e000328",
        "090730001231004d2a34001235004d2a38000e39004d2a",
    );
    ask(
        &mut hogp,
        "083a003e000328",
        "09073b00043c004c2a3d00063e004e2a",
    );
    ask(
        &mut hogp,
        "0a2b00",
        "0b05010906a1018501050719e029e71500250175019508",
    );
    ask(
        &mut hogp,
        "0c2b001600",
        "0d810295067508150026a400050719002aa4008100c005",
    );
    ask(
        &mut hogp,
        "0c2b002c00",
        "0d010902a10185020901a1009510750115002501050919",
    );
    ask(
        &mut hogp,
        "0c2b004200",
        "0d012910810205011601f826ff07750c95020930093181",
    );
    ask(
        &mut hogp,
        "0c2b005800",
        "0d061581257f75089501093881069501050c0a38028106",
    );
    ask(
        &mut hogp,
        "0c2b006e00",
        "0dc0c00643ff0a0202a101851175089513150026ff0009",
    );
    ask(&mut hogp, "0c2b008400", "0d02810009029100c0");
    ask(&mut hogp, "042e002f00", "05012e0002292f000829");
    ask(&mut hogp, "0432003300", "05013200022933000829");
    ask(&mut hogp, "0436003700", "05013600022937000829");
    ask(&mut hogp, "043a003a00", "05013a000829");
    ask(&mut hogp, "0a2f00", "0b0101");
    ask(&mut hogp, "0a3300", "0b0201");
    ask(&mut hogp, "0a3700", "0b1101");
    ask(&mut hogp, "0a3a00", "0b1102");
    hogp
}

#[test]
fn the_discovery_finds_the_pointer_report_and_its_attribute() {
    let mut hogp = discovered();
    let peer = &mut hogp.peers[0];
    assert_eq!(peer.map.len(), 140);
    assert_eq!(peer.pointer(), Some((0x0031, 2)));
}

#[test]
fn the_mouses_reports_become_a_host_mouses_inputs_and_skip_macos() {
    let mut hogp = discovered();
    // Its HID++ report and a classic connection's data stay macOS's.
    assert!(!hogp.pdu(
        false,
        HANDLE,
        &bytes("1b3500ff040001010100000000000000000000000000"),
        true
    ));
    assert!(!hogp.pdu(false, 0x0041, &bytes("1b3100000004e0ff0000"), true));
    // A report the controller sent in fragments has partly reached macOS.
    assert!(!hogp.pdu(false, HANDLE, &bytes("1b3100000004e0ff0000"), false));
    let mut drained = Vec::new();
    take(&mut drained);
    // 4 right and 2 up; then the left button with no motion; then its
    // release and a wheel detent towards the user.
    for report in [
        "1b3100000004e0ff0000",
        "1b310001000000000000",
        "1b31000000000000ff00",
    ] {
        assert!(hogp.pdu(false, HANDLE, &bytes(report), true));
    }
    let mut inputs = Vec::new();
    take(&mut inputs);
    assert_eq!(
        inputs,
        vec![
            Input::Motion { dx: 4, dy: -2 },
            Input::MouseButtons(1),
            Input::MouseButtons(0),
            Input::MouseWheel(-1),
        ]
    );
    let note = hogp.take_announcement().expect("announced").0;
    assert!(note.contains("report ID 2, attribute 0x0031"), "{note}");
    assert!(hogp.take_announcement().is_none());
}

#[test]
fn a_closed_connection_forgets_its_discovery() {
    let mut hogp = discovered();
    hogp.closed(HANDLE);
    assert!(!hogp.pdu(false, HANDLE, &bytes("1b3100000004e0ff0000"), true));
}

#[test]
fn an_error_answer_or_a_blob_out_of_place_changes_nothing() {
    let mut hogp = discovered();
    // An error to a blob request, then a blob at an offset already read.
    ask(&mut hogp, "0c2b008c00", "010c2b000b");
    ask(
        &mut hogp,
        "0c2b001600",
        "0d810295067508150026a400050719002aa4008100c005",
    );
    assert_eq!(hogp.peers[0].map.len(), 140);
}

#[test]
fn inputs_round_trip_through_a_word() {
    for input in [
        Input::Motion {
            dx: -2047,
            dy: 2047,
        },
        Input::Motion { dx: 0, dy: -1 },
        Input::MouseButtons(0x1f),
        Input::MouseWheel(-128),
        Input::MouseHWheel(127),
    ] {
        assert_eq!(decode(encode(input).unwrap()), Some(input));
    }
    assert_eq!(
        encode(Input::Key {
            usage: 4,
            pressed: true
        }),
        None
    );
}
