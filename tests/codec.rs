//! Codec tests: every supported type round-trips, and malformed input is a
//! typed error rather than a panic.

use qroom_bridge::msgpack::{decode, encode, CodecError, Value};

fn round_trip(value: Value) {
    let bytes = encode(&value).expect("a well formed value encodes");
    let (decoded, used) = decode(&bytes).expect("a well formed value decodes");
    assert_eq!(decoded, value, "round trip changed the value");
    assert_eq!(
        used,
        bytes.len(),
        "the decoder consumed the wrong number of bytes"
    );
}

#[test]
fn nil_round_trips() {
    round_trip(Value::Nil);
    assert_eq!(encode(&Value::Nil).unwrap(), vec![0xc0]);
}

#[test]
fn bool_round_trips() {
    round_trip(Value::Bool(true));
    round_trip(Value::Bool(false));
    assert_eq!(encode(&Value::Bool(false)).unwrap(), vec![0xc2]);
    assert_eq!(encode(&Value::Bool(true)).unwrap(), vec![0xc3]);
}

#[test]
fn positive_fixint_round_trips() {
    for v in [0u64, 1, 42, 126, 127] {
        round_trip(Value::Uint(v));
    }
    assert_eq!(encode(&Value::Uint(0)).unwrap(), vec![0x00]);
    assert_eq!(encode(&Value::Uint(127)).unwrap(), vec![0x7f]);
}

#[test]
fn negative_fixint_round_trips() {
    for v in [-1i64, -2, -31, -32] {
        round_trip(Value::Int(v));
    }
    assert_eq!(encode(&Value::Int(-1)).unwrap(), vec![0xff]);
    assert_eq!(encode(&Value::Int(-32)).unwrap(), vec![0xe0]);
}

#[test]
fn unsigned_widths_round_trip() {
    round_trip(Value::Uint(128));
    round_trip(Value::Uint(255));
    round_trip(Value::Uint(256));
    round_trip(Value::Uint(65535));
    round_trip(Value::Uint(65536));
    round_trip(Value::Uint(u32::MAX as u64));
    round_trip(Value::Uint(u64::from(u32::MAX) + 1));
    round_trip(Value::Uint(u64::MAX));
}

#[test]
fn signed_widths_round_trip() {
    round_trip(Value::Int(-33));
    round_trip(Value::Int(-128));
    round_trip(Value::Int(-129));
    round_trip(Value::Int(-32768));
    round_trip(Value::Int(-32769));
    round_trip(Value::Int(i32::MIN as i64));
    round_trip(Value::Int(i32::MIN as i64 - 1));
    round_trip(Value::Int(i64::MIN));
    round_trip(Value::Int(i64::MAX));
}

#[test]
fn signed_and_unsigned_families_do_not_cross() {
    // 5 as a signed int must not decode as an unsigned int, and the other
    // way round: the two families are distinct on the wire.
    let signed = encode(&Value::Int(5)).unwrap();
    let unsigned = encode(&Value::Uint(5)).unwrap();
    assert_ne!(signed, unsigned);
    assert_eq!(decode(&signed).unwrap().0, Value::Int(5));
    assert_eq!(decode(&unsigned).unwrap().0, Value::Uint(5));
}

#[test]
fn float64_round_trips() {
    round_trip(Value::F64(0.0));
    round_trip(Value::F64(-0.0));
    round_trip(Value::F64(1.5));
    round_trip(Value::F64(-1.0 / 3.0));
    round_trip(Value::F64(f64::MAX));
    round_trip(Value::F64(f64::MIN));
    let bytes = encode(&Value::F64(1.5)).unwrap();
    assert_eq!(bytes[0], 0xcb, "float64 uses the 0xcb header");
    assert_eq!(bytes.len(), 9);
}

#[test]
fn string_widths_round_trip() {
    round_trip(Value::Str(String::new()));
    round_trip(Value::Str("a".repeat(31)));
    round_trip(Value::Str("a".repeat(32)));
    round_trip(Value::Str("a".repeat(255)));
    round_trip(Value::Str("a".repeat(256)));
    round_trip(Value::Str("a".repeat(65535)));
    round_trip(Value::Str("a".repeat(65536)));
}

#[test]
fn string_uses_the_narrowest_header() {
    assert_eq!(encode(&Value::Str("hi".into())).unwrap()[0], 0xa2, "fixstr");
    assert_eq!(
        encode(&Value::Str("a".repeat(32))).unwrap()[0],
        0xd9,
        "str8"
    );
    assert_eq!(
        encode(&Value::Str("a".repeat(256))).unwrap()[0],
        0xda,
        "str16"
    );
    assert_eq!(
        encode(&Value::Str("a".repeat(65536))).unwrap()[0],
        0xdb,
        "str32"
    );
}

#[test]
fn binary_widths_round_trip() {
    round_trip(Value::Bin(Vec::new()));
    round_trip(Value::Bin(vec![0u8; 255]));
    round_trip(Value::Bin(vec![0u8; 256]));
    round_trip(Value::Bin(vec![0u8; 65535]));
    round_trip(Value::Bin(vec![0u8; 65536]));
    assert_eq!(encode(&Value::Bin(vec![1, 2, 3])).unwrap()[0], 0xc4, "bin8");
    assert_eq!(
        encode(&Value::Bin(vec![0u8; 256])).unwrap()[0],
        0xc5,
        "bin16"
    );
    assert_eq!(
        encode(&Value::Bin(vec![0u8; 65536])).unwrap()[0],
        0xc6,
        "bin32"
    );
}

#[test]
fn array_widths_round_trip() {
    round_trip(Value::Array(Vec::new()));
    round_trip(Value::Array(vec![Value::Uint(1); 15]));
    round_trip(Value::Array(vec![Value::Uint(1); 16]));
    round_trip(Value::Array(vec![Value::Uint(1); 65535]));
    round_trip(Value::Array(vec![Value::Uint(1); 65536]));
    assert_eq!(
        encode(&Value::Array(vec![Value::Uint(1); 15])).unwrap()[0],
        0x9f
    );
    assert_eq!(
        encode(&Value::Array(vec![Value::Uint(1); 16])).unwrap()[0],
        0xdc
    );
    assert_eq!(
        encode(&Value::Array(vec![Value::Uint(1); 65536])).unwrap()[0],
        0xdd
    );
}

#[test]
fn map_widths_round_trip() {
    let map = |n: usize| {
        Value::Map(
            (0..n)
                .map(|i| (Value::Uint(i as u64), Value::Str(format!("v{i}"))))
                .collect(),
        )
    };
    round_trip(map(0));
    round_trip(map(15));
    round_trip(map(16));
    round_trip(map(65535));
    round_trip(map(65536));
    assert_eq!(encode(&map(15)).unwrap()[0], 0x8f, "fixmap");
    assert_eq!(encode(&map(16)).unwrap()[0], 0xde, "map16");
    assert_eq!(encode(&map(65536)).unwrap()[0], 0xdf, "map32");
}

#[test]
fn nested_values_round_trip() {
    round_trip(Value::Array(vec![
        Value::Array(vec![Value::Nil, Value::Bool(true)]),
        Value::Map(vec![(Value::Str("k".into()), Value::Uint(7))]),
        Value::Bin(vec![0xde, 0xad]),
    ]));
}

#[test]
fn a_truncated_frame_is_a_typed_error() {
    let bytes = encode(&Value::Str("hello".into())).unwrap();
    for cut in 0..bytes.len() {
        let err = decode(&bytes[..cut]).expect_err("a truncated frame must not decode");
        assert!(
            matches!(err, CodecError::Truncated { .. }),
            "cut {cut} gave {err:?}"
        );
    }
}

#[test]
fn a_truncated_nested_frame_is_a_typed_error() {
    let bytes = encode(&Value::Array(vec![Value::Str("hello".into())])).unwrap();
    for cut in 0..bytes.len() {
        let err = decode(&bytes[..cut]).expect_err("a truncated frame must not decode");
        assert!(
            matches!(err, CodecError::Truncated { .. }),
            "cut {cut} gave {err:?}"
        );
    }
}

#[test]
fn the_reserved_byte_is_refused() {
    let err = decode(&[0xc1]).expect_err("0xc1 must be refused");
    assert_eq!(err, CodecError::ReservedType(0xc1));
}

#[test]
fn unsupported_types_are_refused() {
    // float32, and the extension type family.
    for tag in [0xc7u8, 0xc8, 0xc9, 0xca, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8] {
        let err = decode(&[tag]).expect_err("an unsupported tag must be refused");
        assert_eq!(err, CodecError::UnsupportedType(tag));
    }
}

#[test]
fn invalid_utf8_is_refused() {
    // fixstr of length 2 carrying bytes that are not UTF-8.
    let err = decode(&[0xa2, 0xff, 0xfe]).expect_err("invalid UTF-8 must be refused");
    assert_eq!(err, CodecError::InvalidUtf8);
}

#[test]
fn an_absurd_length_is_refused_without_allocating() {
    // str32 claiming four gigabytes.
    let err =
        decode(&[0xdb, 0xff, 0xff, 0xff, 0xff]).expect_err("an absurd length must be refused");
    assert!(matches!(err, CodecError::LengthOverflow { .. }), "{err:?}");
    // bin32 with the same trick.
    let err =
        decode(&[0xc6, 0xff, 0xff, 0xff, 0xff]).expect_err("an absurd length must be refused");
    assert!(matches!(err, CodecError::LengthOverflow { .. }), "{err:?}");
}

#[test]
fn absurd_array_and_map_lengths_are_refused() {
    let err =
        decode(&[0xdd, 0xff, 0xff, 0xff, 0xff]).expect_err("an absurd length must be refused");
    assert!(matches!(err, CodecError::LengthOverflow { .. }), "{err:?}");
    let err =
        decode(&[0xdf, 0xff, 0xff, 0xff, 0xff]).expect_err("an absurd length must be refused");
    assert!(matches!(err, CodecError::LengthOverflow { .. }), "{err:?}");
}

#[test]
fn deep_nesting_is_refused_rather_than_overflowing_the_stack() {
    // 200 nested single element arrays: past the depth limit, and deep enough
    // that a naive recursive decoder would blow the stack.
    // Built by hand: the encoder refuses to make this, which is the point of
    // the sibling test. 0x91 is a fixarray of one element.
    let mut bytes = vec![0x91u8; 200];
    bytes.push(0x01);
    let err = decode(&bytes).expect_err("deep nesting must be refused");
    assert!(matches!(err, CodecError::DepthExceeded { .. }), "{err:?}");
}

#[test]
fn encoding_refuses_to_exceed_the_depth_limit() {
    let mut value = Value::Uint(1);
    for _ in 0..200 {
        value = Value::Array(vec![value]);
    }
    let err = encode(&value).expect_err("encoding must refuse deep nesting");
    assert!(matches!(err, CodecError::DepthExceeded { .. }), "{err:?}");
}

#[test]
fn arbitrary_bytes_never_panic() {
    // Every one byte input is either decoded or refused with a typed error.
    for b in 0u16..=255 {
        let buf = [b as u8];
        let _ = decode(&buf);
    }
    // And a spread of longer random-ish inputs.
    let mut seed = 0x12345678u32;
    for _ in 0..2000 {
        let len = (seed % 64) as usize + 1;
        let mut buf = Vec::with_capacity(len);
        for _ in 0..len {
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            buf.push((seed >> 16) as u8);
        }
        let _ = decode(&buf);
    }
}

#[test]
fn decoding_leaves_trailing_bytes_alone() {
    let mut bytes = encode(&Value::Uint(1)).unwrap();
    bytes.extend_from_slice(&encode(&Value::Uint(2)).unwrap());
    let (first, used) = decode(&bytes).unwrap();
    assert_eq!(first, Value::Uint(1));
    assert_eq!(used, 1);
    let (second, used) = decode(&bytes[used..]).unwrap();
    assert_eq!(second, Value::Uint(2));
    assert_eq!(used, 1);
}

#[test]
fn accessors_read_the_values_they_claim() {
    assert_eq!(Value::Int(-3).as_i64(), Some(-3));
    assert_eq!(Value::Uint(3).as_u64(), Some(3));
    assert_eq!(Value::Int(3).as_u64(), Some(3));
    assert_eq!(Value::Int(-1).as_u64(), None);
    assert_eq!(Value::Str("s".into()).as_str(), Some("s"));
    assert_eq!(Value::Bool(true).as_bool(), Some(true));
    assert_eq!(
        Value::Array(vec![Value::Nil]).as_array().map(|a| a.len()),
        Some(1)
    );
    assert_eq!(
        Value::Map(vec![(Value::Nil, Value::Nil)])
            .as_map()
            .map(|m| m.len()),
        Some(1)
    );
    assert_eq!(Value::Nil.as_i64(), None);
    assert_eq!(Value::str("built").as_str(), Some("built"));
}

#[test]
fn errors_display_something_useful() {
    let err = CodecError::Truncated {
        needed: 5,
        available: 2,
    };
    assert!(err.to_string().contains("truncated"));
    let err = CodecError::ReservedType(0xc1);
    assert!(err.to_string().contains("reserved"));
    let err = CodecError::InvalidUtf8;
    assert!(err.to_string().contains("UTF-8"));
}
