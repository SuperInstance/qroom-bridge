//! The MessagePack-RPC client that speaks the `arduino-router` wire
//! protocol over a unix domain socket.
//!
//! The wire protocol is pinned by the router's own sources (read-only, never
//! copied - see the crate README for the licence boundary):
//!
//! `REQUEST:      [0, msgid, method, params]`
//! `RESPONSE:     [1, msgid, error, result]`
//! `NOTIFICATION: [2, method, params]`
//!
//! `msgid` is a u32 sequence number. `error` is `nil` on success or
//! `[code, message]` on failure.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::health::{HealthReceipt, PinPermit};
use crate::msgpack::{decode, encode, CodecError, Value};
use crate::plane::McuPlane;

/// The maximum size, in bytes, of one serialized outbound frame.
///
/// # What is counted
///
/// The **entire serialized REQUEST frame** the client would write to the
/// socket: the array header, the message-type byte, the `msgid`, the
/// method name and the encoded parameters. A NOTIFICATION frame is counted
/// the same way.
///
/// # The ambiguity this constant resolves
///
/// The hardware measurement recorded in QRoom's `docs/THOR.md` says that
/// "after reset, a Bridge request of 254 bytes succeeded and 255 bytes wedged
/// the MCU until `arduino-reset`". It does **not** say whether the 254
/// bytes counted the whole serialized frame or only the parameter payload.
///
/// This crate counts the **whole serialized frame**, which is the conservative
/// reading: the parameter bytes are a subset of the frame bytes, so a frame of
/// at most 254 bytes can never carry more than 254 bytes of parameters. Under
/// a parameters-only reading of the hardware fact this limit is stricter than
/// the hardware needs to be, which is the safe direction. Under a whole-frame
/// reading it is exactly the measured budget.
///
/// The residual uncertainty is documented in the crate README as an open
/// question about the hardware measurement; it is not settled here.
pub const MAX_REQUEST_BYTES: usize = 254;

/// The router method a client uses to expose one of its own methods.
pub const ROUTER_REGISTER_METHOD: &str = "$/register";

/// The health-check method name used by QRoom's leave-behind probe.
pub const HEALTH_METHOD: &str = "grok/ping";

/// The method name used by the router handshake probe.
///
/// The router answers an unregistered method with a coded error
/// (`[2, "method X not available"]`). No router registers this name, so
/// the probe is side-effect free: it drives no pin and changes no route.
pub const HANDSHAKE_PROBE_METHOD: &str = "qroom-bridge/__handshake_probe__";

/// Everything that can go wrong while talking to a router.
#[derive(Debug)]
pub enum BridgeError {
    /// The socket failed.
    Io(io::Error),
    /// The peer sent bytes that are not a valid MessagePack value.
    Codec(CodecError),
    /// The peer did not answer before the read deadline.
    Timeout,
    /// The router reported a method-level error.
    Remote {
        /// The router's numeric error code, when it sent one.
        code: Option<i64>,
        /// The router's error message.
        message: String,
    },
    /// The peer sent a well-formed frame that does not fit the protocol.
    Malformed(String),
    /// The request was refused locally because it does not fit the byte
    /// budget. It was never written to the socket.
    RequestTooLarge {
        /// The size the frame would have had.
        bytes: usize,
        /// The budget that was exceeded.
        limit: usize,
    },
    /// The permit does not cover the pin that was asked for.
    PinNotPermitted {
        /// The pin that was refused.
        pin: u8,
    },
    /// The router handshake did not prove the peer is an arduino-router.
    Handshake {
        /// What the peer said instead.
        detail: String,
    },
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeError::Io(e) => write!(f, "socket error: {e}"),
            BridgeError::Codec(e) => write!(f, "codec error: {e}"),
            BridgeError::Timeout => write!(f, "the router did not answer before the deadline"),
            BridgeError::Remote { code, message } => match code {
                Some(code) => write!(f, "router error {code}: {message}"),
                None => write!(f, "router error: {message}"),
            },
            BridgeError::Malformed(detail) => write!(f, "malformed frame: {detail}"),
            BridgeError::RequestTooLarge { bytes, limit } => {
                write!(
                    f,
                    "request of {bytes} bytes exceeds the {limit} byte budget"
                )
            }
            BridgeError::PinNotPermitted { pin } => {
                write!(f, "the permit does not cover pin {pin}")
            }
            BridgeError::Handshake { detail } => {
                write!(f, "the peer is not an arduino-router: {detail}")
            }
        }
    }
}

impl From<io::Error> for BridgeError {
    fn from(e: io::Error) -> Self {
        BridgeError::Io(e)
    }
}

impl std::error::Error for BridgeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BridgeError::Io(e) => Some(e),
            BridgeError::Codec(e) => Some(e),
            _ => None,
        }
    }
}

/// Serializes one REQUEST frame exactly as the client would write it.
///
/// This is public so a caller can measure a request against
/// `MAX_REQUEST_BYTES` before sending it.
pub fn encode_request(msgid: u32, method: &str, params: &[Value]) -> Result<Vec<u8>, CodecError> {
    encode(&Value::Array(vec![
        Value::Uint(0),
        Value::Uint(u64::from(msgid)),
        Value::Str(method.to_owned()),
        Value::Array(params.to_vec()),
    ]))
}

/// Serializes one NOTIFICATION frame exactly as the client would write it.
pub fn encode_notification(method: &str, params: &[Value]) -> Result<Vec<u8>, CodecError> {
    encode(&Value::Array(vec![
        Value::Uint(2),
        Value::Str(method.to_owned()),
        Value::Array(params.to_vec()),
    ]))
}

/// A client for the arduino-router MessagePack-RPC protocol.
///
/// The client is single threaded and synchronous: one call at a time, with a
/// read deadline so a hung router cannot wedge the caller.
pub struct RouterClient {
    stream: UnixStream,
    next_msgid: u32,
    timeout: Duration,
    buf: Vec<u8>,
    pending: Vec<(u32, Result<Value, BridgeError>)>,
    plane: McuPlane,
}

impl fmt::Debug for RouterClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouterClient")
            .field("next_msgid", &self.next_msgid)
            .field("timeout", &self.timeout)
            .field("plane", &self.plane)
            .finish_non_exhaustive()
    }
}

impl RouterClient {
    /// Connects to a router socket.
    ///
    /// `timeout` is the read deadline applied to every frame the client
    /// waits for. A router that stops answering produces
    /// `BridgeError::Timeout` rather than an indefinite hang.
    pub fn connect(path: &Path, timeout: Duration) -> Result<Self, BridgeError> {
        let stream = UnixStream::connect(path)?;
        let timeout = if timeout.is_zero() {
            Duration::from_millis(1)
        } else {
            timeout
        };
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(RouterClient {
            stream,
            next_msgid: 1,
            timeout,
            buf: Vec::new(),
            pending: Vec::new(),
            plane: McuPlane::simulator(),
        })
    }

    /// The message id the next request will carry.
    ///
    /// The id is part of the serialized frame, so a caller that wants to
    /// measure a request against `MAX_REQUEST_BYTES` needs it.
    pub fn next_msgid(&self) -> u32 {
        self.next_msgid
    }

    /// The read deadline applied to every frame this client waits for.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    /// The MCU plane this client has proven.
    ///
    /// It is `simulator` until a router handshake succeeds. See
    /// `RouterClient::handshake`.
    pub fn plane(&self) -> McuPlane {
        self.plane
    }

    /// Sends a request without waiting for the answer.
    ///
    /// The frame is measured against `MAX_REQUEST_BYTES` **before** it is
    /// written. A frame that is too large is refused locally: nothing reaches
    /// the socket, and the message id is not consumed.
    pub fn send_request(&mut self, method: &str, params: &[Value]) -> Result<u32, BridgeError> {
        let msgid = self.next_msgid;
        let frame = encode_request(msgid, method, params).map_err(BridgeError::Codec)?;
        if frame.len() > MAX_REQUEST_BYTES {
            return Err(BridgeError::RequestTooLarge {
                bytes: frame.len(),
                limit: MAX_REQUEST_BYTES,
            });
        }
        self.write_frame(&frame)?;
        self.next_msgid = self.next_msgid.wrapping_add(1).max(1);
        Ok(msgid)
    }

    /// Sends a notification. No answer is expected.
    pub fn send_notification(&mut self, method: &str, params: &[Value]) -> Result<(), BridgeError> {
        let frame = encode_notification(method, params).map_err(BridgeError::Codec)?;
        if frame.len() > MAX_REQUEST_BYTES {
            return Err(BridgeError::RequestTooLarge {
                bytes: frame.len(),
                limit: MAX_REQUEST_BYTES,
            });
        }
        self.write_frame(&frame)
    }

    /// Waits for the answer to a request sent earlier.
    ///
    /// Answers that arrive for other message ids are kept and handed out when
    /// their caller asks, so a router that answers out of order still works.
    pub fn recv_response(&mut self, msgid: u32) -> Result<Value, BridgeError> {
        if let Some(index) = self.pending.iter().position(|(id, _)| *id == msgid) {
            let (_, outcome) = self.pending.remove(index);
            return outcome;
        }
        let deadline = Instant::now() + self.timeout;
        loop {
            let frame = self.read_frame(deadline)?;
            let items = match frame {
                Value::Array(items) => items,
                other => {
                    return Err(BridgeError::Malformed(format!(
                        "expected an array frame, got {:?}",
                        other
                    )))
                }
            };
            if items.len() != 4 {
                return Err(BridgeError::Malformed(format!(
                    "expected a 4 element frame, got {} elements",
                    items.len()
                )));
            }
            let kind = items[0].as_u64().ok_or_else(|| {
                BridgeError::Malformed("the message type is not an integer".to_owned())
            })?;
            match kind {
                1 => {}
                other => {
                    return Err(BridgeError::Malformed(format!(
                        "expected a RESPONSE frame, got message type {other}"
                    )))
                }
            }
            let rid = items[1]
                .as_u64()
                .ok_or_else(|| BridgeError::Malformed("the msgid is not an integer".to_owned()))?
                as u32;
            let outcome = interpret_response(&items[2], &items[3]);
            if rid == msgid {
                return outcome;
            }
            self.pending.push((rid, outcome));
        }
    }

    /// Sends a request and waits for its answer.
    pub fn call(&mut self, method: &str, params: &[Value]) -> Result<Value, BridgeError> {
        let msgid = self.send_request(method, params)?;
        self.recv_response(msgid)
    }

    /// Registers one of this client's methods with the router.
    ///
    /// The router answers `true` on success, or an error such as
    /// `[5, "route already exists: ping"]` when another client already
    /// owns the name.
    pub fn register(&mut self, method: &str) -> Result<(), BridgeError> {
        let result = self.call(ROUTER_REGISTER_METHOD, &[Value::Str(method.to_owned())])?;
        match result {
            Value::Bool(true) => Ok(()),
            other => Err(BridgeError::Malformed(format!(
                "$/register answered {other:?} instead of true"
            ))),
        }
    }

    /// Proves the peer is an arduino-router.
    ///
    /// The probe asks for a method name no router registers. An
    /// arduino-router answers with its coded "method not available" error,
    /// which is a property of the router protocol. A peer that answers
    /// anything else has not proven itself and the plane stays
    /// `simulator`.
    ///
    /// The probe drives no pin and registers no route.
    pub fn handshake(&mut self) -> Result<McuPlane, BridgeError> {
        let msgid = self.send_request(HANDSHAKE_PROBE_METHOD, &[])?;
        match self.recv_response(msgid) {
            Err(BridgeError::Remote {
                code: Some(2),
                message,
            }) if message.contains("not available") => {
                self.plane = McuPlane::arduino_router();
                Ok(self.plane)
            }
            Err(BridgeError::Remote { code, message }) => Err(BridgeError::Handshake {
                detail: match code {
                    Some(code) => format!("error {code}: {message}"),
                    None => message,
                },
            }),
            Ok(value) => Err(BridgeError::Handshake {
                detail: format!("the probe method answered {value:?} instead of refusing"),
            }),
            Err(other) => Err(other),
        }
    }

    /// Runs the leave-behind health check.
    ///
    /// The answer is a `HealthReceipt`, which is evidence that the link is
    /// alive and nothing more. It is not a permit to drive a pin, and it
    /// cannot be used as one: the type does not convert.
    pub fn health(&mut self) -> Result<HealthReceipt, BridgeError> {
        let response = self.call(HEALTH_METHOD, &[])?;
        Ok(HealthReceipt::new(HEALTH_METHOD, response))
    }

    /// Drives a pin through the method the permit names.
    ///
    /// The permit is the authority: the caller cannot name a different method
    /// or a pin the permit does not cover. The first parameter must be the
    /// pin id.
    ///
    /// A health receipt is not a permit and cannot be passed here.
    pub fn drive_pin(
        &mut self,
        permit: &PinPermit,
        params: &[Value],
    ) -> Result<Value, BridgeError> {
        let pin = match params.first().and_then(Value::as_u64) {
            Some(pin) if pin <= u64::from(u8::MAX) => pin as u8,
            Some(pin) => {
                return Err(BridgeError::Malformed(format!(
                    "pin id {pin} does not fit in a byte"
                )))
            }
            None => {
                return Err(BridgeError::Malformed(
                    "a pin request must name the pin as its first parameter".to_owned(),
                ))
            }
        };
        if !permit.covers(pin) {
            return Err(BridgeError::PinNotPermitted { pin });
        }
        self.call(permit.method(), params)
    }

    fn write_frame(&mut self, frame: &[u8]) -> Result<(), BridgeError> {
        self.stream.write_all(frame)?;
        self.stream.flush()?;
        Ok(())
    }

    fn read_frame(&mut self, deadline: Instant) -> Result<Value, BridgeError> {
        loop {
            match decode(&self.buf) {
                Ok((value, used)) => {
                    self.buf.drain(..used);
                    return Ok(value);
                }
                Err(CodecError::Truncated { .. }) => {}
                Err(other) => return Err(BridgeError::Codec(other)),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(BridgeError::Timeout);
            }
            self.stream.set_read_timeout(Some(remaining))?;
            let mut chunk = [0u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(BridgeError::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the router closed the connection",
                    )))
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::TimedOut =>
                {
                    return Err(BridgeError::Timeout)
                }
                Err(e) => return Err(BridgeError::Io(e)),
            }
        }
    }
}

fn interpret_response(error: &Value, result: &Value) -> Result<Value, BridgeError> {
    match error {
        Value::Nil => Ok(result.clone()),
        Value::Array(items) if items.len() == 2 => {
            let code = items[0].as_i64();
            let message = items[1]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{:?}", items[1]));
            Err(BridgeError::Remote { code, message })
        }
        Value::Str(message) => Err(BridgeError::Remote {
            code: None,
            message: message.clone(),
        }),
        other => Err(BridgeError::Malformed(format!(
            "the error field is not nil, [code, message] or a string: {other:?}"
        ))),
    }
}
