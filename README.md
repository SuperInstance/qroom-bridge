# qroom-bridge

**The QRoom bridge client: a zero-dependency MessagePack-RPC client for the
`arduino-router` wire protocol, with the measured 254-byte request budget
enforced locally.**

The crate is under review. It arrives in this repository through a pull
request, so that the gate it carries - the oversize refuse test - is checked
before it lands.

The crate itself is MIT licensed and links nothing. `arduino/arduino-router`
is GPL-3.0-or-later and stays a separate process; the wire protocol was
implemented from its published specification and no code was copied from it.

