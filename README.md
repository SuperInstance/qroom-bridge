# qroom-bridge

**A zero-dependency MessagePack-RPC client for the `arduino-router` wire
protocol, with the measured 254-byte request budget enforced locally.**

This crate speaks the router's protocol over a unix domain socket. It is the
client half of the QRoom bridge: a separate process that talks RPC to the
router and never touches the hardware itself.

## Why it exists

The negative space is the point. There is no MessagePack library in this
estate, and the obvious answer — reach for `rmp`, `rmp-serde` and `serde`,
or shell out to a Python process — is wrong on both counts:

- **The dependency is the problem, not the solution.** A bridge that drives
  pins on a UNO Q should have the smallest possible transitive surface. This
  crate has **zero** runtime dependencies: `cargo tree` lists `qroom-bridge`
  and nothing else. No `rmp`, no `rmp-serde`, no `serde`, no `tokio`, no
  `libc`. Just `std` and `std::os::unix::net::UnixStream`.
- **A bridge that can wedge an MCU needs a byte budget it controls.** The
  254-byte limit is enforced here, locally, before a byte reaches the socket.
  A limit enforced by the far end is a limit you learn about by wedging the
  board.

What this crate deliberately does **not** do: it does not flash anything, it
does not open `/dev/ttyACM0` or `/dev/ttyHS1`, it does not run
`arduino-reset`, and it does not talk to ADB. It is a client for one unix
socket.

## Prior art

Checked against crates.io with a User-Agent on **2027-01-01**:

| name | status |
|---|---|
| `qroom-bridge` | **FREE** — this crate's name |
| `qroom-router` | free |
| `arduino-bridge` | free |
| `arduino-router-bridge` | free |
| `qroom-mcu-bridge` | free |
| `qroom-core` | **TAKEN** (0.1.0) |
| `qroom-hal` | **TAKEN** (0.1.0) |

## Licence boundary

This crate is **MIT**. `arduino/arduino-router` is **GPL-3.0-or-later**.

**Linking the router into this crate is refused.** The router stays a separate
process, and this crate is a client that talks to it over a socket. Nothing
from the router appears here: not its code, not its files, not a vendored
snippet.

**Router files read for the wire protocol, and nothing else:**

- `README.md` — the router method surface and the `$/register` contract.
- `msgpackrpc/README.md` — the three message shapes.
- `msgpackrpc/connection.go` — how a frame is read and written.
- `msgpackrpc/type_conversion.go` — which integer types the router accepts.
- `msgpackrpc/limited_buffer.go` — the router's outgoing size limit.
- `internal/msgpackrouter/router.go` — the router method dispatch.
- `internal/msgpackrouter/errors.go` — the error codes.

What was taken from them is **fact, not code**: the array shapes, the error
codes, the method names. The codec, the client, the fake router and the
tests in this repository were all written from that specification. A
protocol is an interface; implementing an interface from its documentation is
not copying an implementation.

## Theory

### The wire protocol

Three message shapes, all msgpack arrays, all pinned by the router's own
sources:

```
REQUEST:      [0, msgid, method, params]    # msgid is a u32 sequence
RESPONSE:     [1, msgid, error, result]      # error is null | [code, message]
NOTIFICATION: [2, method, params]
```

The router implements one method of its own, `$/register`, which takes
`[method_name]` and answers `true`. A name another client already owns
comes back as the error array `[5, "route already exists: ping"]`. An
unregistered method comes back as `[2, "method X not available"]`. The
router also remaps message ids when it forwards a request, so a client must
match answers by id rather than by arrival order — this crate does.

One discrepancy is worth recording: the router's `README.md` shows one error
form as a bare string, while `internal/msgpackrouter/errors.go` and
`router.go` produce the `[code, message]` array. **The source wins**, so
this crate's handshake keys on the array form, and the client also accepts
the bare string so a peer that sends it is still understood.

### The 254-byte budget, and the ambiguity in it

QRoom's `docs/THOR.md` records the measured fact:

> After reset, a Bridge request of 254 bytes succeeded and 255 bytes wedged
> the MCU until `arduino-reset`.

**What is counted.** This crate counts the **entire serialized REQUEST
frame**: the array header, the message-type byte, the `msgid`, the method
name and the encoded parameters. Every byte that would be written to the
socket for that one request. The constant is
`qroom_bridge::MAX_REQUEST_BYTES = 254`.

**Why that reading.** It is the conservative one, and the two possible
readings of the measurement differ in which direction they can fail:

| the 254 bytes counted | this crate counts the whole frame | consequence |
|---|---|---|
| the whole serialized frame | the same | exact |
| only the parameter payload | strictly more than the payload | **stricter**, so never overshoots the hardware |

Because the parameter bytes are a subset of the frame bytes, a frame of at
most 254 bytes can never carry more than 254 bytes of parameters. Under
either reading of the hardware fact, this limit cannot let through a request
the hardware would have rejected. The opposite choice — counting only the
parameters — would be unsafe under the whole-frame reading.

**The open question, which this crate does not pretend to have settled.** The
hardware measurement does not say whether the 254 bytes were counted over the
whole serialized frame or over the parameter payload alone, and it does not
say how the frame was measured on the wire. Two things would close it, and
neither has been done:

1. Re-measure on hardware with a known payload, recording both numbers.
2. Read the router's own `$/setMaxMsgSize` accounting, which bounds a
   message in bytes.

Until then, the limit is the conservative intersection of both readings. If
the hardware number turns out to have been parameter-only, this crate is
stricter than necessary and can be relaxed; the reverse would be a safety
problem.

### Green is a receipt, not a permission

`grok/ping` is the leave-behind health check. The house rule is that
**GREEN IS A HEALTH RECEIPT, NOT PERMISSION TO DRIVE A PIN**, and this crate
makes that structural rather than documentary:

- `RouterClient::health()` returns a `HealthReceipt`. It carries the method
  that was probed and the value that came back. It carries **no pin
  capability of any kind**, and there is no conversion from it to a
  `PinPermit`.
- `RouterClient::drive_pin()` requires a `PinPermit`, which is minted only
  by a `PinGrant` that **names the pins it covers**. A caller cannot
  redirect a permit at a different method, and a permit that does not cover
  a pin is refused before the socket is touched.
- The types are distinct, so passing a receipt where a permit is required is
  a **compile error**, not a runtime surprise. The compile-fail doctest on
  `HealthReceipt` pins that, and `tests/health.rs` proves the runtime half:
  a receipt carries no authority while a permit does.

### The banner field `mcu_plane`

The banner field must be `simulator` or `arduino-router`, and it must never
be **implied**. `McuPlane` is therefore not an enum with public variants:
an externally-constructible `arduino-router` would let a caller claim a
router it never reached. The router plane is minted only by
`RouterClient::handshake()`, which has just talked to a router and got the
router's own "method not available" refusal. A peer that cannot prove itself
leaves the plane at `simulator`. The compile-fail doctest on `McuPlane`
pins that the router value cannot be forged from outside the crate.

## What is here

```
src/msgpack.rs   the codec: MessagePack, the router's subset, zero deps
src/rpc.rs       the client: framing, the byte budget, the read deadline
src/health.rs    HealthReceipt, PinGrant, PinPermit
src/plane.rs     McuPlane
tests/codec.rs   the codec suite: round trips, malformed input, truncation
tests/oversize.rs  THE GATE: the oversize refuse test
tests/rpc.rs     the client suite, against the fake router
tests/health.rs  the receipt-versus-permit suite
tests/common/    the fake router fixture (test-only)
```

### The codec

The type set, and every one of them round-trips:

| family | formats |
|---|---|
| nil, bool | `nil`, `true`, `false` |
| integers | positive fixint, negative fixint, `uint8/16/32/64`, `int8/16/32/64` |
| float | `float64` |
| string | `fixstr`, `str8`, `str16`, `str32` |
| binary | `bin8`, `bin16`, `bin32` |
| array | `fixarray`, `array16`, `array32` |
| map | `fixmap`, `map16`, `map32` |

Malformed input is a **typed error, never a panic**: a reserved type byte,
an unsupported type, invalid UTF-8, an absurd length, a frame that ends in
the middle of a value, and nesting past the depth limit each have their own
error. `tests/codec.rs` feeds the decoder two thousand pseudo-random byte
strings and every one byte value, and the suite asserts only that it returns
rather than panicking.

### The fake router

A test fixture in `tests/common/`, not a shipped router. It binds a unix
socket in a temp directory, answers calls, returns error arrays, answers out
of order, and **records every frame it received** — which is what lets the
gate test prove a refusal was local.

## The gate: the oversize refuse test

`tests/oversize.rs` is the gate. It proves both halves:

1. a request of **exactly 254 bytes is sent** — the fake router's log shows a
   frame whose raw length is 254; and
2. a request of **255 bytes is refused locally** — the client returns
   `BridgeError::RequestTooLarge { bytes: 255, limit: 254 }` and the fake
   router's log is **empty**. Nothing reached the socket.

The gate is load-bearing: disabling the refusal check in `src/rpc.rs` fails
four of its tests. The compile-fail doctest on `HealthReceipt` is
load-bearing in the same way — making the receipt convertible fails it.

## Honest limits

- **No hardware path was exercised.** This crate was built and tested against
  a fake router on a socket in a temp directory.
  `/var/run/arduino-router.sock` does not exist on this machine, and
  `arduino-reset` is not installed. **The fake socket is not a compromise
  here — it is the whole assignment.** No MCU was flashed, no serial port was
  opened, no pin was driven, and ADB was not used.
- **The 254-byte ambiguity is unresolved.** See above. The limit is the
  conservative intersection of both readings, not a settled measurement.
- **The handshake proves a protocol, not an identity.** `handshake()` shows
  that the peer speaks the router's error convention. It does not show the
  peer is genuine Arduino hardware.
- **The error-array convention is inferred.** The router's README and its
  source disagree about one error shape. This crate follows the source and
  accepts both.
- **The 254-byte budget covers requests and notifications only.** A response
  larger than the budget is not refused locally; the router's own
  `$/setMaxMsgSize` governs that direction.

## Corrections in the 0.1 line

None. This is the first release.

## Licence

MIT. See [LICENSE](LICENSE).

