//! A zero-dependency MessagePack-RPC client for the `arduino-router`
//! wire protocol.
//!
//! This crate talks to a router over a unix domain socket. It does not link
//! the router, does not flash anything, and drives no pin on its own. The
//! router is a separate GPL-3.0-or-later process; this crate is MIT and
//! shares no code with it.
//!
//! # What is here
//!
//! - `msgpack`: a MessagePack codec covering exactly the types the
//!   router protocol uses, with typed errors and no panics on bad input.
//! - `rpc`: the RPC client, with a read deadline and the measured
//!   254-byte request budget enforced **locally**, before anything is written
//!   to the socket.
//! - `health`: a `HealthReceipt` that cannot be used as a pin
//!   permission, and a `PinPermit` that can.
//! - `plane`: the explicit `mcu_plane` value, which can only be
//!   `arduino-router` after a router handshake.
//!
//! # Example
//!
//! ```no_run
//! use std::path::Path;
//! use std::time::Duration;
//! use qroom_bridge::{RouterClient, Value};
//!
//! let mut client = RouterClient::connect(
//!     Path::new("/var/run/arduino-router.sock"),
//!     Duration::from_secs(2),
//! )?;
//!
//! // A health check produces a receipt. It is not permission to drive a pin.
//! let receipt = client.health()?;
//! assert!(receipt.is_healthy());
//!
//! // A pin permit is a separate thing, minted by naming the pins.
//! let permit = qroom_bridge::PinGrant::new("grok/pin", [13u8]).permit();
//! client.drive_pin(&permit, &[Value::Uint(13), Value::Uint(1)])?;
//! # Ok::<(), qroom_bridge::BridgeError>(())
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod health;
pub mod msgpack;
pub mod plane;
pub mod rpc;

pub use health::{HealthReceipt, PinGrant, PinPermit};
pub use msgpack::{CodecError, Value};
pub use plane::McuPlane;
pub use rpc::{
    encode_notification, encode_request, BridgeError, RouterClient, HEALTH_METHOD,
    MAX_REQUEST_BYTES, ROUTER_REGISTER_METHOD,
};
