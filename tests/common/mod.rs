//! A fake router, used only by this crate's tests.
//!
//! This is a test fixture, not a shipped router. The real router is the
//! separate GPL-3.0-or-later `arduino-router` process; nothing here is
//! copied from it, and this fixture never touches hardware.
//!
//! The fixture binds a unix socket in a temp directory, answers calls,
//! answers out of order, can answer with an error array, and records every
//! frame it received so a test can prove a frame was never delivered.

#![allow(dead_code)]

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use qroom_bridge::msgpack::{decode, encode, Value};

/// What the fake router should do with a call.
#[derive(Clone, Debug)]
pub enum Behavior {
    /// Answer with the given result value.
    Ok(Value),
    /// Answer with a router-style error array `[code, message]`.
    Err {
        /// The router error code.
        code: i64,
        /// The router error message.
        message: String,
    },
    /// Answer with the router's bare-string error form.
    ErrString(String),
    /// Answer `true` to `$/register` and the router-style
    /// `[2, "method X not available"]` to anything else.
    Router,
    /// Hold the first answer and release it only after the second request
    /// arrives, so the two answers come back in the opposite order.
    OutOfOrder(Value),
    /// Answer nothing at all, so the client's read deadline fires.
    Silent,
}

/// A frame the fake router received.
#[derive(Clone, Debug)]
pub struct Received {
    /// The message type: 0 request, 1 response, 2 notification.
    pub kind: u64,
    /// The message id, for requests and responses.
    pub msgid: u64,
    /// The method name, for requests and notifications.
    pub method: String,
    /// The parameters.
    pub params: Vec<Value>,
    /// The exact bytes of the frame as they arrived on the wire.
    pub raw: Vec<u8>,
}

/// A fake router bound to a unix socket in a temp directory.
pub struct FakeRouter {
    path: PathBuf,
    dir: PathBuf,
    received: Arc<Mutex<Vec<Received>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl FakeRouter {
    /// Starts a fake router with the given behavior.
    pub fn start(behavior: Behavior) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "qroom-bridge-fake-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp dir is creatable");
        let path = dir.join("router.sock");
        let listener = UnixListener::bind(&path).expect("the socket path is bindable");

        let received: Arc<Mutex<Vec<Received>>> = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));

        let worker = {
            let received = Arc::clone(&received);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let stream = match stream {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    let received = Arc::clone(&received);
                    let behavior = behavior.clone();
                    thread::spawn(move || serve(stream, behavior, received));
                }
            })
        };

        FakeRouter {
            path,
            dir,
            received,
            stop,
            worker: Some(worker),
        }
    }

    /// The socket path to connect to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every frame the fake router received, in arrival order.
    pub fn received(&self) -> Vec<Received> {
        self.received
            .lock()
            .expect("the frame log is not poisoned")
            .clone()
    }

    /// How many frames the fake router received.
    pub fn received_count(&self) -> usize {
        self.received
            .lock()
            .expect("the frame log is not poisoned")
            .len()
    }

    /// Whether the fake router saw a request for a method.
    pub fn saw_method(&self, method: &str) -> bool {
        self.received()
            .iter()
            .any(|frame| frame.kind == 0 && frame.method == method)
    }

    /// Waits until the fake router has received at least ~T~n~T~ frames.
    ///
    /// A notification gets no answer, so the client has no natural barrier
    /// to wait on: the test needs one.
    pub fn wait_for_frames(&self, n: usize) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if self.received_count() >= n {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// The byte length of every frame received, in arrival order.
    pub fn received_raw_lengths(&self) -> Vec<usize> {
        self.received()
            .iter()
            .map(|frame| frame.raw.len())
            .collect()
    }
}

static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Drop for FakeRouter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock the accept loop with a throwaway connection.
        if let Ok(stream) = UnixStream::connect(&self.path) {
            drop(stream);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn serve(mut stream: UnixStream, behavior: Behavior, received: Arc<Mutex<Vec<Received>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut held: Option<Vec<u8>> = None;
    let mut registered: HashMap<String, ()> = HashMap::new();

    loop {
        // Decode as many whole frames as the buffer holds.
        while let Ok((value, used)) = decode(&buf) {
            let raw: Vec<u8> = buf[..used].to_vec();
            buf.drain(..used);
            received
                .lock()
                .expect("the frame log is not poisoned")
                .push(describe(&value, raw));
            if let Some(response) = answer(&value, &behavior, &mut registered) {
                let response = match (&behavior, &held) {
                    (Behavior::OutOfOrder(_), None) => {
                        held = Some(response);
                        continue;
                    }
                    (Behavior::OutOfOrder(_), Some(earlier)) => {
                        let earlier = earlier.clone();
                        held = None;
                        let mut both = response;
                        both.extend_from_slice(&earlier);
                        both
                    }
                    _ => response,
                };
                if stream.write_all(&response).is_err() {
                    return;
                }
                let _ = stream.flush();
            }
        }

        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => return,
        }
    }
}

/// Describes a decoded frame for the log.
fn describe(value: &Value, raw: Vec<u8>) -> Received {
    let mut frame = Received {
        kind: 0,
        msgid: 0,
        method: String::new(),
        params: Vec::new(),
        raw,
    };
    if let Value::Array(items) = value {
        if let Some(kind) = items.first().and_then(Value::as_u64) {
            frame.kind = kind;
        }
        if frame.kind == 0 || frame.kind == 1 {
            frame.msgid = items.get(1).and_then(Value::as_u64).unwrap_or(0);
        }
        let method_index = if frame.kind == 2 { 1 } else { 2 };
        frame.method = items
            .get(method_index)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params_index = if frame.kind == 2 { 2 } else { 3 };
        if let Some(Value::Array(params)) = items.get(params_index) {
            frame.params = params.clone();
        }
    }
    frame
}

/// Produces the response bytes for a request, if any.
fn answer(
    value: &Value,
    behavior: &Behavior,
    registered: &mut HashMap<String, ()>,
) -> Option<Vec<u8>> {
    let items = match value {
        Value::Array(items) => items,
        _ => return None,
    };
    if items.first().and_then(Value::as_u64) != Some(0) {
        // Only requests are answered.
        return None;
    }
    let msgid = items.get(1).and_then(Value::as_u64).unwrap_or(0) as u32;
    let method = items.get(2).and_then(Value::as_str).unwrap_or_default();

    let (error, result): (Value, Value) = match behavior {
        Behavior::Ok(v) => (Value::Nil, v.clone()),
        Behavior::Err { code, message } => (
            Value::Array(vec![Value::Int(*code), Value::Str(message.clone())]),
            Value::Nil,
        ),
        Behavior::ErrString(message) => (Value::Str(message.clone()), Value::Nil),
        Behavior::Silent => return None,
        Behavior::OutOfOrder(_) => {
            // The method name comes back so the two answers are tellable apart.
            (Value::Nil, Value::Str(method.to_owned()))
        }
        Behavior::Router => {
            if method == "$/register" {
                let name = items
                    .get(3)
                    .and_then(Value::as_array)
                    .and_then(|params| params.first())
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                match registered.entry(name.clone()) {
                    Entry::Occupied(_) => (
                        Value::Array(vec![
                            Value::Int(5),
                            Value::Str(format!("route already exists: {name}")),
                        ]),
                        Value::Nil,
                    ),
                    Entry::Vacant(slot) => {
                        slot.insert(());
                        (Value::Nil, Value::Bool(true))
                    }
                }
            } else {
                (
                    Value::Array(vec![
                        Value::Int(2),
                        Value::Str(format!("method {method} not available")),
                    ]),
                    Value::Nil,
                )
            }
        }
    };

    let response = Value::Array(vec![
        Value::Uint(1),
        Value::Uint(u64::from(msgid)),
        error,
        result,
    ]);
    encode(&response).ok()
}
