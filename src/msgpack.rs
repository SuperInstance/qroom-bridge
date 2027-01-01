//! A zero-dependency MessagePack codec.
//!
//! The subset implemented here is exactly the subset the `arduino-router`
//! wire protocol uses:
//!
//! | family | formats |
//! |---|---|
//! | nil / bool | `nil`, `true`, `false` |
//! | integers | positive fixint, negative fixint, `uint8/16/32/64`, `int8/16/32/64` |
//! | float | `float64` |
//! | string | `fixstr`, `str8`, `str16`, `str32` |
//! | binary | `bin8`, `bin16`, `bin32` |
//! | array | `fixarray`, `array16`, `array32` |
//! | map | `fixmap`, `map16`, `map32` |
//!
//! Everything outside that subset (extension types, `float32`, the never-used
//! byte `0xc1`) is refused with a typed error, never a panic.

use std::fmt;

/// Maximum nesting depth accepted by the decoder and produced by the encoder.
///
/// A deeply nested payload is refused with `CodecError::DepthExceeded` instead
/// of overflowing the stack.
pub const MAX_DEPTH: usize = 64;

/// Maximum length, in bytes, that a single string, binary, array or map header
/// may claim before it is refused with `CodecError::LengthOverflow`.
///
/// This bounds the work a malformed frame can make the decoder do: a header that
/// claims four gigabytes is refused rather than believed.
pub const MAX_ALLOCATION: u64 = 16 * 1024 * 1024;

/// A decoded MessagePack value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `nil`.
    Nil,
    /// A boolean.
    Bool(bool),
    /// A signed integer (negative fixint, `int8`, `int16`, `int32`, `int64`).
    Int(i64),
    /// An unsigned integer (positive fixint, `uint8`, `uint16`, `uint32`, `uint64`).
    Uint(u64),
    /// A 64-bit IEEE-754 float.
    F64(f64),
    /// A UTF-8 string.
    Str(String),
    /// A binary blob.
    Bin(Vec<u8>),
    /// An array of values.
    Array(Vec<Value>),
    /// A map, kept in insertion order.
    Map(Vec<(Value, Value)>),
}

impl Value {
    /// Builds a string value.
    pub fn str(s: impl Into<String>) -> Self {
        Value::Str(s.into())
    }

    /// Returns the integer value if this is an integer of either sign.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Uint(u) => i64::try_from(*u).ok(),
            _ => None,
        }
    }

    /// Returns the unsigned value if this is an unsigned integer.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Uint(u) => Some(*u),
            Value::Int(i) => u64::try_from(*i).ok(),
            _ => None,
        }
    }

    /// Returns the string if this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns the boolean if this is a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns the elements if this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    /// Returns the entries if this is a map.
    pub fn as_map(&self) -> Option<&[(Value, Value)]> {
        match self {
            Value::Map(m) => Some(m.as_slice()),
            _ => None,
        }
    }
}

/// Everything that can go wrong while decoding a MessagePack frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodecError {
    /// The frame ended in the middle of a value: more bytes were needed.
    Truncated {
        /// How many bytes the decoder wanted.
        needed: usize,
        /// How many bytes it actually had.
        available: usize,
    },
    /// The byte `0xc1` is reserved by the specification and never valid.
    ReservedType(u8),
    /// A well-formed MessagePack type that this codec deliberately does not
    /// implement (extension types and `float32`).
    UnsupportedType(u8),
    /// A string header announced bytes that are not valid UTF-8.
    InvalidUtf8,
    /// A header announced a length beyond `MAX_ALLOCATION`.
    LengthOverflow {
        /// The length the header claimed.
        declared: u64,
        /// The limit that was applied.
        limit: u64,
    },
    /// The value nested deeper than `MAX_DEPTH`.
    DepthExceeded {
        /// The depth limit that was applied.
        limit: usize,
    },
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::Truncated { needed, available } => {
                write!(f, "truncated frame: needed {needed} bytes, had {available}")
            }
            CodecError::ReservedType(b) => write!(f, "reserved MessagePack type byte 0x{b:02x}"),
            CodecError::UnsupportedType(b) => {
                write!(f, "unsupported MessagePack type byte 0x{b:02x}")
            }
            CodecError::InvalidUtf8 => write!(f, "string payload is not valid UTF-8"),
            CodecError::LengthOverflow { declared, limit } => {
                write!(f, "length {declared} exceeds the limit of {limit}")
            }
            CodecError::DepthExceeded { limit } => {
                write!(f, "nesting deeper than the limit of {limit}")
            }
        }
    }
}

impl std::error::Error for CodecError {}

/// Encodes a value into a MessagePack frame.
///
/// The encoding is canonical: the shortest format that can carry the value is
/// used, so `Value::Uint(1)` becomes a positive fixint and
/// `Value::Int(-1)` becomes a negative fixint.
pub fn encode(value: &Value) -> Result<Vec<u8>, CodecError> {
    let mut enc = Encoder {
        buf: Vec::new(),
        depth: 0,
    };
    enc.value(value)?;
    Ok(enc.buf)
}

/// Decodes one value from the front of a frame, returning the value and the
/// number of bytes it consumed.
///
/// Trailing bytes are left alone: the returned count tells the caller where the
/// next value starts. A frame that ends in the middle of a value is
/// `CodecError::Truncated`, never a panic.
pub fn decode(bytes: &[u8]) -> Result<(Value, usize), CodecError> {
    let mut dec = Decoder {
        buf: bytes,
        pos: 0,
        depth: 0,
    };
    let value = dec.value()?;
    Ok((value, dec.pos))
}

struct Encoder {
    buf: Vec<u8>,
    depth: usize,
}

impl Encoder {
    fn value(&mut self, value: &Value) -> Result<(), CodecError> {
        match value {
            Value::Nil => self.buf.push(0xc0),
            Value::Bool(false) => self.buf.push(0xc2),
            Value::Bool(true) => self.buf.push(0xc3),
            Value::Int(i) => self.int(*i)?,
            Value::Uint(u) => self.uint(*u)?,
            Value::F64(f) => {
                self.buf.push(0xcb);
                self.buf.extend_from_slice(&f.to_be_bytes());
            }
            Value::Str(s) => {
                let bytes = s.as_bytes();
                self.str_header(bytes.len())?;
                self.buf.extend_from_slice(bytes);
            }
            Value::Bin(b) => {
                self.bin_header(b.len())?;
                self.buf.extend_from_slice(b);
            }
            Value::Array(items) => {
                self.array_header(items.len())?;
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(CodecError::DepthExceeded { limit: MAX_DEPTH });
                }
                for item in items {
                    self.value(item)?;
                }
                self.depth -= 1;
            }
            Value::Map(entries) => {
                self.map_header(entries.len())?;
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(CodecError::DepthExceeded { limit: MAX_DEPTH });
                }
                for (key, val) in entries {
                    self.value(key)?;
                    self.value(val)?;
                }
                self.depth -= 1;
            }
        }
        Ok(())
    }

    /// Signed integers use the signed family only, so that a signed value never
    /// decodes back as unsigned (and the other way round).
    fn int(&mut self, value: i64) -> Result<(), CodecError> {
        if (-32..0).contains(&value) {
            self.buf.push((value as i8) as u8);
        } else if (-128..=127).contains(&value) {
            self.buf.push(0xd0);
            self.buf.push((value as i8) as u8);
        } else if (-32768..=32767).contains(&value) {
            self.buf.push(0xd1);
            self.buf.extend_from_slice(&(value as i16).to_be_bytes());
        } else if (-2147483648..=2147483647).contains(&value) {
            self.buf.push(0xd2);
            self.buf.extend_from_slice(&(value as i32).to_be_bytes());
        } else {
            self.buf.push(0xd3);
            self.buf.extend_from_slice(&value.to_be_bytes());
        }
        Ok(())
    }

    /// Unsigned integers use the unsigned family only.
    fn uint(&mut self, value: u64) -> Result<(), CodecError> {
        if value <= 127 {
            self.buf.push(value as u8);
        } else if value <= u8::MAX as u64 {
            self.buf.push(0xcc);
            self.buf.push(value as u8);
        } else if value <= u16::MAX as u64 {
            self.buf.push(0xcd);
            self.buf.extend_from_slice(&(value as u16).to_be_bytes());
        } else if value <= u32::MAX as u64 {
            self.buf.push(0xce);
            self.buf.extend_from_slice(&(value as u32).to_be_bytes());
        } else {
            self.buf.push(0xcf);
            self.buf.extend_from_slice(&value.to_be_bytes());
        }
        Ok(())
    }

    fn str_header(&mut self, len: usize) -> Result<(), CodecError> {
        if len < 32 {
            self.buf.push(0xa0 | len as u8);
        } else if len <= u8::MAX as usize {
            self.buf.push(0xd9);
            self.buf.push(len as u8);
        } else if len <= u16::MAX as usize {
            self.buf.push(0xda);
            self.buf.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            self.buf.push(0xdb);
            self.buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
        Ok(())
    }

    fn bin_header(&mut self, len: usize) -> Result<(), CodecError> {
        if len <= u8::MAX as usize {
            self.buf.push(0xc4);
            self.buf.push(len as u8);
        } else if len <= u16::MAX as usize {
            self.buf.push(0xc5);
            self.buf.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            self.buf.push(0xc6);
            self.buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
        Ok(())
    }

    fn array_header(&mut self, len: usize) -> Result<(), CodecError> {
        if len < 16 {
            self.buf.push(0x90 | len as u8);
        } else if len <= u16::MAX as usize {
            self.buf.push(0xdc);
            self.buf.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            self.buf.push(0xdd);
            self.buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
        Ok(())
    }

    fn map_header(&mut self, len: usize) -> Result<(), CodecError> {
        if len < 16 {
            self.buf.push(0x80 | len as u8);
        } else if len <= u16::MAX as usize {
            self.buf.push(0xde);
            self.buf.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            self.buf.push(0xdf);
            self.buf.extend_from_slice(&(len as u32).to_be_bytes());
        }
        Ok(())
    }
}

struct Decoder<'a> {
    buf: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Decoder<'a> {
    fn byte(&mut self) -> Result<u8, CodecError> {
        match self.buf.get(self.pos) {
            Some(b) => {
                self.pos += 1;
                Ok(*b)
            }
            None => Err(self.truncated(1)),
        }
    }

    fn truncated(&self, needed: usize) -> CodecError {
        CodecError::Truncated {
            needed: self.pos + needed,
            available: self.buf.len(),
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
        if self.buf.len() - self.pos < len {
            return Err(self.truncated(len));
        }
        let slice = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn uint(&mut self, width: usize) -> Result<u64, CodecError> {
        let bytes = self.take(width)?;
        let mut value: u64 = 0;
        for b in bytes {
            value = (value << 8) | u64::from(*b);
        }
        Ok(value)
    }

    fn check_len(&self, declared: u64) -> Result<(), CodecError> {
        if declared > MAX_ALLOCATION {
            Err(CodecError::LengthOverflow {
                declared,
                limit: MAX_ALLOCATION,
            })
        } else {
            Ok(())
        }
    }

    fn value(&mut self) -> Result<Value, CodecError> {
        let tag = self.byte()?;
        match tag {
            0x00..=0x7f => Ok(Value::Uint(u64::from(tag))),
            0x80..=0x8f => self.map(usize::from(tag & 0x0f)),
            0x90..=0x9f => self.array(usize::from(tag & 0x0f)),
            0xa0..=0xbf => self.str(usize::from(tag & 0x1f)),
            0xc0 => Ok(Value::Nil),
            0xc1 => Err(CodecError::ReservedType(tag)),
            0xc2 => Ok(Value::Bool(false)),
            0xc3 => Ok(Value::Bool(true)),
            0xc4 => {
                let len = self.uint(1)?;
                self.check_len(len)?;
                let bytes = self.take(len as usize)?;
                Ok(Value::Bin(bytes.to_vec()))
            }
            0xc5 => {
                let len = self.uint(2)?;
                self.check_len(len)?;
                let bytes = self.take(len as usize)?;
                Ok(Value::Bin(bytes.to_vec()))
            }
            0xc6 => {
                let len = self.uint(4)?;
                self.check_len(len)?;
                let bytes = self.take(len as usize)?;
                Ok(Value::Bin(bytes.to_vec()))
            }
            0xc7..=0xc9 => Err(CodecError::UnsupportedType(tag)),
            0xca => Err(CodecError::UnsupportedType(tag)),
            0xcb => {
                let bytes = self.take(8)?;
                let mut bits = [0u8; 8];
                bits.copy_from_slice(bytes);
                Ok(Value::F64(f64::from_be_bytes(bits)))
            }
            0xcc => Ok(Value::Uint(self.uint(1)?)),
            0xcd => Ok(Value::Uint(self.uint(2)?)),
            0xce => Ok(Value::Uint(self.uint(4)?)),
            0xcf => Ok(Value::Uint(self.uint(8)?)),
            0xd0 => Ok(Value::Int(i64::from(self.uint(1)? as u8 as i8))),
            0xd1 => Ok(Value::Int(i64::from(self.uint(2)? as u16 as i16))),
            0xd2 => Ok(Value::Int(i64::from(self.uint(4)? as u32 as i32))),
            0xd3 => Ok(Value::Int(self.uint(8)? as i64)),
            0xd4..=0xd8 => Err(CodecError::UnsupportedType(tag)),
            0xd9 => {
                let len = self.uint(1)?;
                self.check_len(len)?;
                self.str_body(len as usize)
            }
            0xda => {
                let len = self.uint(2)?;
                self.check_len(len)?;
                self.str_body(len as usize)
            }
            0xdb => {
                let len = self.uint(4)?;
                self.check_len(len)?;
                self.str_body(len as usize)
            }
            0xdc => {
                let len = self.uint(2)?;
                self.check_len(len)?;
                self.array(len as usize)
            }
            0xdd => {
                let len = self.uint(4)?;
                self.check_len(len)?;
                self.array(len as usize)
            }
            0xde => {
                let len = self.uint(2)?;
                self.check_len(len)?;
                self.map(len as usize)
            }
            0xdf => {
                let len = self.uint(4)?;
                self.check_len(len)?;
                self.map(len as usize)
            }
            0xe0..=0xff => Ok(Value::Int(i64::from(tag as i8))),
        }
    }

    fn str(&mut self, len: usize) -> Result<Value, CodecError> {
        self.str_body(len)
    }

    fn str_body(&mut self, len: usize) -> Result<Value, CodecError> {
        let bytes = self.take(len)?;
        match std::str::from_utf8(bytes) {
            Ok(s) => Ok(Value::Str(s.to_owned())),
            Err(_) => Err(CodecError::InvalidUtf8),
        }
    }

    fn array(&mut self, len: usize) -> Result<Value, CodecError> {
        if len as u64 > MAX_ALLOCATION {
            return Err(CodecError::LengthOverflow {
                declared: len as u64,
                limit: MAX_ALLOCATION,
            });
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(CodecError::DepthExceeded { limit: MAX_DEPTH });
        }
        let mut items = Vec::new();
        for _ in 0..len {
            match self.value() {
                Ok(v) => items.push(v),
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            }
        }
        self.depth -= 1;
        Ok(Value::Array(items))
    }

    fn map(&mut self, len: usize) -> Result<Value, CodecError> {
        if len as u64 > MAX_ALLOCATION {
            return Err(CodecError::LengthOverflow {
                declared: len as u64,
                limit: MAX_ALLOCATION,
            });
        }
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.depth -= 1;
            return Err(CodecError::DepthExceeded { limit: MAX_DEPTH });
        }
        let mut entries = Vec::new();
        for _ in 0..len {
            let key = match self.value() {
                Ok(v) => v,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            let val = match self.value() {
                Ok(v) => v,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            entries.push((key, val));
        }
        self.depth -= 1;
        Ok(Value::Map(entries))
    }
}
