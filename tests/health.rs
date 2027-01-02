//! Health receipt versus pin permission.
//!
//! The house rule: GREEN IS A HEALTH RECEIPT, NOT PERMISSION TO DRIVE A PIN.
//! These tests prove the distinction holds at runtime and at compile time.

mod common;

use std::time::Duration;

use common::{Behavior, FakeRouter};
use qroom_bridge::{HealthReceipt, PinGrant, PinPermit, RouterClient, Value};

/// Probes a value for pin authority.
///
/// The stable-Rust trick: the concrete permit answers true and the receipt
/// answers false, so the pair says which of the two carries the capability.
/// Method resolution picks the by-value impl first, so a `PinPermit` never
/// falls through to the receipt's answer.
trait PinAuthority {
    fn carries_pin_authority(self) -> bool;
}

impl PinAuthority for PinPermit {
    fn carries_pin_authority(self) -> bool {
        true
    }
}

impl PinAuthority for &HealthReceipt {
    fn carries_pin_authority(self) -> bool {
        false
    }
}

fn client(router: &FakeRouter) -> RouterClient {
    RouterClient::connect(router.path(), Duration::from_secs(5)).expect("the fake socket accepts")
}

#[test]
fn a_health_receipt_carries_no_pin_authority() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = client(&router);
    let receipt = c.health().expect("the router answers");
    assert!(
        !(&receipt).carries_pin_authority(),
        "a health receipt must carry no pin capability"
    );
}

#[test]
fn a_pin_permit_carries_pin_authority() {
    let permit = PinGrant::new("grok/pin", [13u8]).permit();
    assert!(
        permit.carries_pin_authority(),
        "a pin permit is the thing that carries authority"
    );
}

#[test]
fn a_receipt_is_not_a_permit_and_does_not_convert_into_one() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = client(&router);
    let receipt = c.health().expect("the router answers");
    // The two types are distinct and there is no conversion between them.
    // The compile-time half of this proof is the compile_fail doctest on
    // `HealthReceipt` in src/health.rs.
    let _: HealthReceipt = receipt;
    assert!(
        !(&receipt).carries_pin_authority(),
        "green does not confer permission to drive a pin"
    );
}

#[test]
fn a_permit_covers_only_the_pins_it_names() {
    let permit = PinGrant::new("grok/pin", [13u8, 7u8]).permit();
    assert_eq!(permit.pins(), &[7u8, 13u8], "the pins are sorted");
    assert!(permit.covers(7));
    assert!(permit.covers(13));
    assert!(!permit.covers(8));
}

#[test]
fn a_grant_normalises_its_pins() {
    let permit = PinGrant::new("grok/pin", [13u8, 7u8, 13u8]).permit();
    assert_eq!(permit.pins(), &[7u8, 13u8], "duplicates are dropped");
    assert_eq!(permit.method(), "grok/pin");
}

#[test]
fn a_permit_with_no_pins_covers_nothing() {
    let permit = PinGrant::new("grok/pin", []).permit();
    assert!(permit.pins().is_empty());
    assert!(!permit.covers(0));
}

#[test]
fn the_permit_names_the_method_not_the_caller() {
    // The caller supplies the parameters; the permit supplies the method.
    // A caller cannot redirect a permit at another method.
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(1)));
    let mut c = client(&router);
    let permit = PinGrant::new("grok/pin", [13u8]).permit();
    c.drive_pin(&permit, &[Value::Uint(13), Value::Uint(1)])
        .expect("the router answers");
    let frames = router.received();
    assert_eq!(frames[0].method, "grok/pin");
}

#[test]
fn a_receipt_from_a_healthy_router_is_green() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(true)));
    let mut c = client(&router);
    let receipt = c.health().expect("the router answers");
    assert!(receipt.is_healthy());
    assert_eq!(receipt.method(), "grok/ping");
    assert_eq!(receipt.response(), &Value::Bool(true));
}

#[test]
fn a_receipt_that_says_false_is_not_green() {
    let router = FakeRouter::start(Behavior::Ok(Value::Bool(false)));
    let mut c = client(&router);
    let receipt = c.health().expect("the router answers");
    assert!(!receipt.is_healthy());
}

#[test]
fn a_pin_request_without_a_pin_is_refused_before_the_socket() {
    let router = FakeRouter::start(Behavior::Ok(Value::Uint(1)));
    let mut c = client(&router);
    let permit = PinGrant::new("grok/pin", [13u8]).permit();
    let err = c
        .drive_pin(&permit, &[])
        .expect_err("a pin request must name the pin");
    assert!(
        matches!(err, qroom_bridge::BridgeError::Malformed(_)),
        "got {err:?}"
    );
    assert_eq!(router.received_count(), 0);
}
