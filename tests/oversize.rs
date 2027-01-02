//! THE GATE: the oversize refuse test.
//!
//! The measured fact from QRoom's `docs/THOR.md` is that after a reset a
//! Bridge request of 254 bytes succeeded and 255 bytes wedged the MCU until
//! `arduino-reset`. The bridge therefore refuses an oversize request
//! **locally**, before a single byte reaches the socket.
//!
//! This file proves both halves of that:
//!
//! 1. a request of exactly 254 bytes IS sent, and
//! 2. a request of 255 bytes is refused locally and NEVER reaches the socket.
//!
//! The proof that the refusal was local is the fake router's frame log: it
//! records every frame it received, and after the refusal the log still holds
//! only the 254-byte frame.

mod common;

use std::time::Duration;

use common::{Behavior, FakeRouter};
use qroom_bridge::rpc::encode_request;
use qroom_bridge::{BridgeError, RouterClient, Value, MAX_REQUEST_BYTES};

/// Builds a request whose serialized frame is exactly `target` bytes.
///
/// The frame is the whole REQUEST array, so the padding goes into a parameter
/// and the size is measured with the same encoder the client uses.
fn request_of_size(target: usize, msgid: u32) -> (String, Vec<Value>) {
    let method = "grok/ping".to_owned();
    // The frame is [0, msgid, method, params]; the params carry the padding.
    let base = encode_request(msgid, &method, &[])
        .expect("it encodes")
        .len();
    for pad in 0..4096usize {
        let params = vec![Value::Str("x".repeat(pad))];
        let len = encode_request(msgid, &method, &params)
            .expect("it encodes")
            .len();
        if len == target {
            return (method, params);
        }
        if len > target && base > target {
            break;
        }
    }
    panic!("could not build a request of exactly {target} bytes");
}

#[test]
fn the_budget_is_the_measured_254_bytes() {
    assert_eq!(MAX_REQUEST_BYTES, 254);
}

#[test]
fn a_request_of_exactly_254_bytes_is_sent() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");
    let (method, params) = request_of_size(MAX_REQUEST_BYTES, 1);
    let answer = c.call(&method, &params).expect("the fake answers");
    assert_eq!(answer, Value::Bool(true));

    let frames = router.received();
    assert_eq!(frames.len(), 1, "the request reached the socket");
    assert_eq!(
        frames[0].raw.len(),
        MAX_REQUEST_BYTES,
        "the frame on the wire is exactly the budget"
    );
}

#[test]
fn a_request_of_255_bytes_is_refused_locally_and_never_reaches_the_socket() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");
    let (method, params) = request_of_size(MAX_REQUEST_BYTES + 1, 1);

    let err = c
        .call(&method, &params)
        .expect_err("the oversize request must be refused");
    match err {
        BridgeError::RequestTooLarge { bytes, limit } => {
            assert_eq!(bytes, MAX_REQUEST_BYTES + 1, "the refusal names the size");
            assert_eq!(limit, MAX_REQUEST_BYTES, "the refusal names the budget");
        }
        other => panic!("expected an oversize refusal, got {other:?}"),
    }

    // THE PROOF OF LOCALITY: the fake router's frame log. It records every
    // frame it received, and it received nothing at all.
    assert_eq!(
        router.received_count(),
        0,
        "the refused request must never reach the socket"
    );
    assert!(
        router.received_raw_lengths().is_empty(),
        "no frame of any size may have arrived"
    );
}

#[test]
fn the_254_byte_request_is_sent_and_the_255_byte_request_is_not() {
    // Both halves in one socket, so the contrast is direct: the log holds the
    // 254-byte frame and nothing else.
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");

    let (ok_method, ok_params) = request_of_size(MAX_REQUEST_BYTES, 1);
    c.call(&ok_method, &ok_params)
        .expect("the 254 byte request is sent");

    let (big_method, big_params) = request_of_size(MAX_REQUEST_BYTES + 1, 2);
    let err = c
        .call(&big_method, &big_params)
        .expect_err("the 255 byte request is refused");
    assert!(
        matches!(err, BridgeError::RequestTooLarge { .. }),
        "got {err:?}"
    );

    let frames = router.received();
    assert_eq!(frames.len(), 1, "only the 254 byte request arrived");
    assert_eq!(frames[0].raw.len(), MAX_REQUEST_BYTES);
    assert!(
        !router
            .received_raw_lengths()
            .contains(&(MAX_REQUEST_BYTES + 1)),
        "the 255 byte request was never delivered"
    );
}

#[test]
fn a_refused_request_does_not_consume_a_message_id() {
    // The refusal happens before the socket write, so the id counter is
    // untouched: the next request still carries the id it would have carried.
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");
    let before = c.next_msgid();
    let (method, params) = request_of_size(MAX_REQUEST_BYTES + 1, before);
    let _ = c.send_request(&method, &params).expect_err("it is refused");
    assert_eq!(c.next_msgid(), before, "a refused request consumes nothing");
}

#[test]
fn a_refused_request_leaves_the_connection_usable() {
    // The refusal is local, so the connection is untouched and still works.
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");
    let (big_method, big_params) = request_of_size(MAX_REQUEST_BYTES + 1, 1);
    let _ = c
        .send_request(&big_method, &big_params)
        .expect_err("it is refused");
    let answer = c
        .call("grok/ping", &[])
        .expect("the connection still works");
    assert_eq!(answer, Value::Bool(true));
}

#[test]
fn a_notification_is_held_to_the_same_budget() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = RouterClient::connect(router.path(), Duration::from_secs(5))
        .expect("the fake socket accepts");
    let padding = "x".repeat(4096);
    let err = c
        .send_notification("grok/log", &[Value::Str(padding)])
        .expect_err("the oversize notification is refused");
    assert!(
        matches!(err, BridgeError::RequestTooLarge { .. }),
        "got {err:?}"
    );
    assert_eq!(router.received_count(), 0);
}
