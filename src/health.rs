//! Health receipts and pin permissions.
//!
//! The house rule this module enforces is structural, not documentary:
//!
//! > GREEN IS A HEALTH RECEIPT, NOT PERMISSION TO DRIVE A PIN.
//!
//! A `HealthReceipt` and a `PinPermit` are different types with no
//! conversion between them. A receipt cannot be passed where a permit is
//! required, and the compile-fail doctest on `HealthReceipt` pins that.
//! A permit is minted only by naming the pins it covers, so no green result
//! can silently confer the authority to drive a pin.

use crate::msgpack::Value;

/// Evidence that a router answered a health check.
///
/// A receipt says the link is alive. It carries no authority over any pin and
/// cannot be turned into one.
///
/// The receipt deliberately holds no pin capability of any kind: the only
/// thing it carries is the method that was probed and the value the router
/// answered with.
///
/// A receipt cannot be used where a pin permit is needed:
///
/// ```compile_fail
/// use qroom_bridge::{HealthReceipt, PinPermit};
///
/// fn needs_a_permit(_: &PinPermit) {}
///
/// fn green_is_not_a_permit(receipt: &HealthReceipt) {
///     // ERROR: a HealthReceipt is not a PinPermit, and there is no
///     // conversion between the two.
///     needs_a_permit(receipt);
/// }
/// ```
pub struct HealthReceipt {
    method: String,
    response: Value,
}

impl HealthReceipt {
    /// Builds a receipt. Only the crate's own health check builds one.
    pub(crate) fn new(method: impl Into<String>, response: Value) -> Self {
        HealthReceipt {
            method: method.into(),
            response,
        }
    }

    /// The method that was probed.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The value the router answered with.
    pub fn response(&self) -> &Value {
        &self.response
    }

    /// Whether the health check came back green.
    ///
    /// A receipt exists only when the method answered without a router error.
    /// The one thing that makes it not green is an explicit `false`.
    pub fn is_healthy(&self) -> bool {
        !matches!(self.response, Value::Bool(false))
    }
}

impl std::fmt::Debug for HealthReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HealthReceipt")
            .field("method", &self.method)
            .field("response", &self.response)
            .finish()
    }
}

/// The explicit authority that names which pins may be driven.
///
/// A grant is constructed by the caller, on purpose: the act of naming the
/// pins is the act of granting permission. Nothing in this crate derives a
/// grant from a health receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinGrant {
    method: String,
    pins: Vec<u8>,
}

impl PinGrant {
    /// Names the router method and the pins that method may drive.
    pub fn new(method: impl Into<String>, pins: impl IntoIterator<Item = u8>) -> Self {
        let mut pins: Vec<u8> = pins.into_iter().collect();
        pins.sort_unstable();
        pins.dedup();
        PinGrant {
            method: method.into(),
            pins,
        }
    }

    /// Mints the permit this grant describes.
    pub fn permit(&self) -> PinPermit {
        PinPermit {
            method: self.method.clone(),
            pins: self.pins.clone(),
        }
    }
}

/// Permission to drive specific pins through one router method.
///
/// A permit is minted by a `PinGrant`, which names the pins. A
/// `HealthReceipt` cannot be turned into a permit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinPermit {
    method: String,
    pins: Vec<u8>,
}

impl PinPermit {
    /// The router method this permit allows.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The pins this permit allows, in ascending order.
    pub fn pins(&self) -> &[u8] {
        &self.pins
    }

    /// Whether this permit covers a pin.
    pub fn covers(&self, pin: u8) -> bool {
        self.pins.contains(&pin)
    }
}
