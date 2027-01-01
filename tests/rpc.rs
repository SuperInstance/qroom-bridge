//! RPC client tests, driven against the fake router fixture.
//!
//! The fake router is a test fixture. No test here touches hardware, a
//! serial port or a real router: `/var/run/arduino-router.sock` does not
//! exist on this machine and the fake socket IS the assignment.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{Behavior, FakeRouter};
use qroom_bridge::rpc::encode_request;
use qroom_bridge::{BridgeError, RouterClient, Value};

fn client(router: &FakeRouter) -> RouterClient {
    RouterClient::connect(router.path(), Duration::from_secs(5)).expect("the fake socket accepts")
}

#[test]
fn a_request_gets_its_answer() {
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(42)));
    let mut c = client(&router);
    let answer = c.call("grok/ping", &[]).expect("the fake answers");
    assert_eq!(answer, Value::Uint(42));
}

#[test]
fn the_request_frame_is_the_pinned_wire_shape() {
    let router = FakeRouter::start(Behavior::Ok(Value::Nil));
    let mut c = client(&router);
    c.call("grok/ping", &[Value::Uint(1), Value::Bool(true)])
        .expect("the fake answers");
    let frames = router.received();
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert_eq!(frame.kind, 0, "a request is message type 0");
    assert_eq!(frame.msgid, 1, "the first message id is 1");
    assert_eq!(frame.method, "grok/ping");
    assert_eq!(
        frame.params,
        vec![Value::Uint(1), Value::Bool(true)],
        "the parameters arrive as sent"
    );
}

#[test]
fn the_serialized_request_is_the_pinned_array() {
    // [0, msgid, method, params], exactly as the router's own protocol says.
    let bytes = encode_request(7, "ping", &[Value::Uint(1)]).expect("it encodes");
    let (value, _) = qroom_bridge::msgpack::decode(&bytes).expect("it decodes");
    let items = value.as_array().expect("a request is an array");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0], Value::Uint(0));
    assert_eq!(items[1], Value::Uint(7));
    assert_eq!(items[2], Value::Str("ping".into()));
    assert_eq!(items[3], Value::Array(vec![Value::Uint(1)]));
}

#[test]
fn message_ids_advance() {
    let router = FakeRouter::start(Behavior::Ok(Value::Nil));
    let mut c = client(&router);
    let first = c.send_request("a", &[]).expect("it sends");
    let second = c.send_request("b", &[]).expect("it sends");
    assert_eq!(first, 1);
    assert_eq!(second, 2);
    assert_eq!(c.next_msgid(), 3);
}

#[test]
fn a_router_error_array_is_a_typed_error() {
    let router = FakeRouter::start(Behavior::Err {
        code: 5,
        message: "route already exists: ping".to_owned(),
    });
    let mut c = client(&router);
    let err = c.call("ping", &[]).expect_err("the router refused");
    match err {
        BridgeError::Remote { code, message } => {
            assert_eq!(code, Some(5));
            assert_eq!(message, "route already exists: ping");
        }
        other => panic!("expected a remote error, got {other:?}"),
    }
}

#[test]
fn a_router_error_string_is_a_typed_error() {
    // The router README also shows a bare string error form.
    let router = FakeRouter::start(Behavior::ErrString("method xxxx not available".to_owned()));
    let mut c = client(&router);
    let err = c.call("xxxx", &[]).expect_err("the router refused");
    match err {
        BridgeError::Remote { code, message } => {
            assert_eq!(code, None);
            assert_eq!(message, "method xxxx not available");
        }
        other => panic!("expected a remote error, got {other:?}"),
    }
}

#[test]
fn register_answers_true() {
    let router = FakeRouter::start(Behavior::Router);
    let mut c = client(&router);
    c.register("ping").expect("the router registers the method");
    let frames = router.received();
    assert_eq!(frames[0].method, "$/register");
    assert_eq!(frames[0].params, vec![Value::Str("ping".into())]);
}

#[test]
fn registering_a_taken_name_reports_the_routers_error() {
    let router = FakeRouter::start(Behavior::Router);
    let mut c = client(&router);
    c.register("ping").expect("the first registration succeeds");
    let err = c.register("ping").expect_err("the second one is refused");
    match err {
        BridgeError::Remote { code, message } => {
            assert_eq!(code, Some(5));
            assert_eq!(message, "route already exists: ping");
        }
        other => panic!("expected a remote error, got {other:?}"),
    }
}

#[test]
fn a_notification_is_not_answered() {
    let router = FakeRouter::start(Behavior::Ok(Value::Nil));
    let mut c = client(&router);
    c.send_notification("grok/log", &[Value::Str("hello".into())])
        .expect("the notification goes out");
    assert!(
        router.wait_for_frames(1),
        "the fake router should have received the notification"
    );
    let frames = router.received();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].kind, 2, "a notification is message type 2");
    assert_eq!(frames[0].method, "grok/log");
    // No answer arrives for a notification.
    assert!(frames[0].msgid == 0);
}

#[test]
fn answers_that_come_back_out_of_order_are_matched_by_id() {
    let router = FakeRouter::start(Behavior::OutOfOrder(Value::Nil));
    let mut c = client(&router);
    let first = c.send_request("first", &[]).expect("it sends");
    let second = c.send_request("second", &[]).expect("it sends");
    // The fake answers the second request first.
    let second_answer = c.recv_response(second).expect("the second answer arrives");
    assert_eq!(second_answer, Value::Str("second".into()));
    let first_answer = c.recv_response(first).expect("the first answer arrives");
    assert_eq!(first_answer, Value::Str("first".into()));
}

#[test]
fn a_silent_router_hits_the_read_deadline() {
    let router = FakeRouter::start(Behavior::Silent);
    let mut c = RouterClient::connect(router.path(), Duration::from_millis(300))
        .expect("the fake socket accepts");
    let started = Instant::now();
    let err = c
        .call("grok/ping", &[])
        .expect_err("the router never answers");
    let elapsed = started.elapsed();
    assert!(
        matches!(err, BridgeError::Timeout),
        "expected a timeout, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the deadline must fire promptly, took {elapsed:?}"
    );
}

#[test]
fn connecting_to_a_missing_socket_is_an_error_not_a_panic() {
    let err = RouterClient::connect(
        Path::new("/tmp/qroom-bridge-does-not-exist-12345.sock"),
        Duration::from_millis(100),
    )
    .expect_err("there is no such socket");
    assert!(
        matches!(err, BridgeError::Io(_)),
        "expected an IO error, got {err:?}"
    );
}

#[test]
fn a_health_check_returns_a_receipt() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = client(&router);
    let receipt = c.health().expect("the router answers the health check");
    assert_eq!(receipt.method(), "grok/ping");
    assert!(receipt.is_healthy());
    assert!(router.saw_method("grok/ping"));
}

#[test]
fn a_health_check_that_is_refused_is_an_error() {
    let router = FakeRouter::start(Behavior::Err {
        code: 2,
        message: "method grok/ping not available".to_owned(),
    });
    let mut c = client(&router);
    let err = c.health().expect_err("the router refused the health check");
    assert!(matches!(err, BridgeError::Remote { .. }), "got {err:?}");
}

#[test]
fn a_pin_permit_drives_the_pin_it_covers() {
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(1)));
    let mut c = client(&router);
    let permit = qroom_bridge::PinGrant::new("grok/pin", [13u8]).permit();
    let answer = c
        .drive_pin(&permit, &[Value::Uint(13), Value::Uint(1)])
        .expect("the router answers");
    assert_eq!(answer, Value::Uint(1));
    let frames = router.received();
    assert_eq!(frames[0].method, "grok/pin");
}

#[test]
fn a_permit_does_not_cover_a_pin_it_did_not_name() {
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(1)));
    let mut c = client(&router);
    let permit = qroom_bridge::PinGrant::new("grok/pin", [13u8]).permit();
    let err = c
        .drive_pin(&permit, &[Value::Uint(12), Value::Uint(1)])
        .expect_err("pin 12 is not in the permit");
    match err {
        BridgeError::PinNotPermitted { pin } => assert_eq!(pin, 12),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(
        router.received_count(),
        0,
        "a refused pin must not reach the socket"
    );
}

#[test]
fn the_plane_starts_as_the_simulator() {
    let router = FakeRouter::start(Behavior::Router);
    let c = client(&router);
    assert_eq!(c.plane().as_str(), "simulator");
    assert!(!c.plane().is_router());
}

#[test]
fn a_router_handshake_proves_the_router_plane() {
    let router = FakeRouter::start(Behavior::Router);
    let mut c = client(&router);
    let plane = c.handshake().expect("the fake router answers the probe");
    assert_eq!(plane.as_str(), "arduino-router");
    assert!(plane.is_router());
    assert_eq!(c.plane().as_str(), "arduino-router");
}

#[test]
fn a_peer_that_is_not_a_router_does_not_get_the_router_plane() {
    // This peer answers every call with a result, so it never refuses the
    // probe method and never proves it is a router.
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(1)));
    let mut c = client(&router);
    let err = c.handshake().expect_err("the peer did not prove anything");
    assert!(matches!(err, BridgeError::Handshake { .. }), "got {err:?}");
    assert_eq!(
        c.plane().as_str(),
        "simulator",
        "a peer that never proved itself must not be reported as a router"
    );
}

#[test]
fn the_banner_value_is_one_of_the_two_allowed_strings() {
    let router = FakeRouter::start(Behavior::Router);
    let mut c = client(&router);
    assert_eq!(c.plane().as_str(), "simulator");
    c.handshake().expect("the fake router answers the probe");
    assert_eq!(c.plane().as_str(), "arduino-router");
    // The two values are exactly the two the banner law allows.
    let allowed = ["simulator", "arduino-router"];
    assert!(allowed.contains(&c.plane().as_str()));
    assert!(allowed.contains(&qroom_bridge::McuPlane::simulator().as_str()));
}
