//! The MCU plane a bridge client is talking to.
//!
//! QRoom's banner field `mcu_plane` must be exactly `simulator` or
//! `arduino-router`, and it must never be implied. This module makes
//! that structural: the only way to obtain the `arduino-router` value is
//! through a client that has completed a router handshake, so the crate cannot
//! claim a router it never talked to.

use std::fmt;

/// Which MCU plane a client is talking to.
///
/// The value is deliberately not an enum with public variants: an
/// externally-constructible `arduino-router` would let a caller imply a
/// router it never reached. The router plane is minted only by the handshake
/// inside this crate.
///
/// It cannot be forged from outside the crate:
///
/// ```compile_fail
/// use qroom_bridge::McuPlane;
///
/// // ERROR: the router plane is not constructible from outside the crate.
/// let _claimed = McuPlane::arduino_router();
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct McuPlane {
    kind: PlaneKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaneKind {
    Simulator,
    ArduinoRouter,
}

impl McuPlane {
    /// The simulator plane: the conservative answer, and the default for a
    /// client that has not proven anything.
    pub fn simulator() -> Self {
        McuPlane {
            kind: PlaneKind::Simulator,
        }
    }

    /// The arduino-router plane.
    ///
    /// Crate-private on purpose: the only caller is the router handshake,
    /// which has just talked to a router.
    pub(crate) fn arduino_router() -> Self {
        McuPlane {
            kind: PlaneKind::ArduinoRouter,
        }
    }

    /// The banner value: exactly `simulator` or `arduino-router`.
    pub fn as_str(&self) -> &'static str {
        match self.kind {
            PlaneKind::Simulator => "simulator",
            PlaneKind::ArduinoRouter => "arduino-router",
        }
    }

    /// Whether this is the arduino-router plane.
    pub fn is_router(&self) -> bool {
        matches!(self.kind, PlaneKind::ArduinoRouter)
    }
}

impl Default for McuPlane {
    fn default() -> Self {
        McuPlane::simulator()
    }
}

impl fmt::Display for McuPlane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
