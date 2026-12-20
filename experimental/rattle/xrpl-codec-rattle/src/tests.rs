//! Run-time tests (Rust dialect: indices and arithmetic are checked at run time, so no proofs here).
//! Vectors are those of `crates/xrpl-codec/src/{vl,field}.rs`'s own unit tests.

use crate::CodecError;
use crate::amount::{IouValue, decode_iou, decode_xrp, encode_iou, encode_xrp, normalize_iou};
use crate::field::{decode_field_id, encode_field_id, sort_key};
use crate::ser::{WireField, leaf_len, scan_object, serialize_fields, signing_bytes, skip_container};
use crate::vl::{MAX_VL_LEN, decode_vl, encode_vl};

fn same(got: &Vec<u8>, want: &[u8]) -> bool {
    if got.len() != want.len() {
        return false;
    }
    let mut i = 0;
    while i < want.len() {
        if got[i] != want[i] {
            return false;
        }
        i += 1;
    }
    true
}

fn vl_case(len: usize, want: &[u8]) {
    let mut buf = Vec::new();
    assert!(matches!(encode_vl(len, &mut buf), Ok(())));
    assert!(same(&buf, want));
    match decode_vl(&buf, 0) {
        Ok((decoded, used)) => {
            assert!(decoded == len);
            assert!(used == want.len());
        }
        Err(_) => panic!(),
    }
}

#[test]
fn vl_prefix_boundaries_roundtrip() {
    vl_case(0, &[0x00]);
    vl_case(1, &[0x01]);
    vl_case(192, &[192]);
    vl_case(193, &[193, 0]);
    vl_case(194, &[193, 1]);
    vl_case(12_480, &[240, 255]);
    vl_case(12_481, &[241, 0, 0]);
    vl_case(918_744, &[254, 212, 23]);
}

#[test]
fn vl_roundtrip_every_length() {
    let mut len = 0;
    while len <= MAX_VL_LEN {
        let mut buf = Vec::new();
        assert!(matches!(encode_vl(len, &mut buf), Ok(())));
        buf.push(0xAA);
        match decode_vl(&buf, 0) {
            Ok((decoded, used)) => {
                assert!(decoded == len);
                assert!(used + 1 == buf.len());
            }
            Err(_) => panic!(),
        }
        len += 1;
    }
}

#[test]
fn vl_rejects_overflow_and_illegal_bytes() {
    let mut buf = Vec::new();
    assert!(matches!(encode_vl(MAX_VL_LEN + 1, &mut buf), Err(CodecError::VlLengthTooLarge)));
    assert!(buf.len() == 0);
    assert!(matches!(decode_vl(&[0xFF], 0), Err(CodecError::InvalidVlLength)));
    // [254, 255, 255] -> 12481 + 13*65536 + 255*256 + 255 = 929984 > 918744
    assert!(matches!(decode_vl(&[0xFE, 0xFF, 0xFF], 0), Err(CodecError::VlLengthTooLarge)));
    assert!(matches!(decode_vl(&[], 0), Err(CodecError::UnexpectedEof)));
    assert!(matches!(decode_vl(&[193], 0), Err(CodecError::UnexpectedEof)));
    assert!(matches!(decode_vl(&[241, 0], 0), Err(CodecError::UnexpectedEof)));
    // Any offset is safe, also one far past the end.
    assert!(matches!(decode_vl(&[5, 1], 2), Err(CodecError::UnexpectedEof)));
    assert!(matches!(decode_vl(&[5, 1], usize::MAX), Err(CodecError::UnexpectedEof)));
    assert!(matches!(decode_vl(&[0, 193, 7], 1), Ok((200, 2))));
}

fn header_case(type_code: u8, field_code: u8, want: &[u8]) {
    let mut out = Vec::new();
    assert!(matches!(encode_field_id(type_code, field_code, &mut out), Ok(())));
    assert!(same(&out, want));
    match decode_field_id(&out, 0) {
        Ok((t, f, used)) => {
            assert!(t == type_code as u16);
            assert!(f == field_code as u16);
            assert!(used == want.len());
        }
        Err(_) => panic!(),
    }
}

#[test]
fn header_encoding_and_canonical_decoding() {
    header_case(1, 2, &[0x12]); // TransactionType
    header_case(2, 2, &[0x22]); // Flags
    header_case(8, 1, &[0x81]); // Account
    header_case(16, 1, &[0x01, 0x10]); // CloseResolution
    header_case(16, 16, &[0x00, 0x10, 0x10]); // TickSize
    header_case(7, 18, &[0x70, 0x12]); // MasterSignature
    header_case(26, 1, &[0x01, 0x1A]); // BaseAsset

    // Reject (0, 0) and uncommon < 16
    assert!(matches!(decode_field_id(&[0x00, 0x00, 0x01], 0), Err(CodecError::InvalidFieldHeader)));
    assert!(matches!(decode_field_id(&[0x00, 0x05, 0x01], 0), Err(CodecError::InvalidFieldHeader)));
    assert!(matches!(decode_field_id(&[0x10, 0x05], 0), Err(CodecError::InvalidFieldHeader)));
    assert!(matches!(decode_field_id(&[0x00, 0x10], 0), Err(CodecError::UnexpectedEof)));
    assert!(matches!(decode_field_id(&[], 0), Err(CodecError::UnexpectedEof)));
    let mut out = Vec::new();
    assert!(matches!(encode_field_id(0, 1, &mut out), Err(CodecError::InvalidFieldHeader)));
    assert!(matches!(encode_field_id(1, 0, &mut out), Err(CodecError::InvalidFieldHeader)));
    assert!(out.len() == 0);
}

#[test]
fn header_roundtrip_every_pair() {
    let mut t: u16 = 1;
    while t <= 255 {
        let mut f: u16 = 1;
        while f <= 255 {
            let mut out = Vec::new();
            assert!(matches!(encode_field_id(t as u8, f as u8, &mut out), Ok(())));
            out.push(0x55);
            match decode_field_id(&out, 0) {
                Ok((dt, df, used)) => {
                    assert!(dt == t && df == f && used + 1 == out.len());
                }
                Err(_) => panic!(),
            }
            f += 1;
        }
        t += 1;
    }
}

#[test]
fn sort_key_is_type_then_field() {
    assert!(sort_key(1, 2) == 0x0001_0002);
    assert!(sort_key(1, 255) < sort_key(2, 1));
    assert!(sort_key(7, 3) < sort_key(7, 4));
    assert!(sort_key(65535, 65535) == 0xFFFF_FFFF);
}

fn field(type_code: u8, field_code: u8, signing: bool, value: &[u8]) -> WireField {
    let mut owned = Vec::new();
    owned.extend_from_slice(value);
    WireField { type_code, field_code, signing, value: owned }
}

fn sample_tx() -> Vec<WireField> {
    let mut fields = Vec::new();
    fields.push(field(1, 2, true, &[0x00, 0x00])); // TransactionType = Payment
    fields.push(field(2, 2, true, &[0x80, 0x00, 0x00, 0x00])); // Flags
    fields.push(field(6, 8, true, &[0x40, 0, 0, 0, 0, 0, 0, 0x0A])); // Fee = 10 drops
    fields.push(field(7, 3, true, &[0x02, 0xAB, 0xCD])); // SigningPubKey (VL)
    fields.push(field(7, 4, false, &[0x01, 0xEE])); // TxnSignature (VL, not signed)
    // Memos: [ Memo { MemoData: 0xBEEF } ]
    fields.push(field(15, 9, true, &[0xEA, 0x7D, 0x02, 0xBE, 0xEF, 0xE1, 0xF1]));
    fields
}

#[test]
fn serialize_orders_filters_and_prefixes() {
    let fields = sample_tx();
    let mut full = Vec::new();
    assert!(matches!(serialize_fields(&fields, false, &mut full), Ok(())));
    assert!(same(
        &full,
        &[
            0x12, 0x00, 0x00, 0x22, 0x80, 0x00, 0x00, 0x00, 0x68, 0x40, 0, 0, 0, 0, 0, 0, 0x0A, 0x73, 0x02,
            0xAB, 0xCD, 0x74, 0x01, 0xEE, 0xF9, 0xEA, 0x7D, 0x02, 0xBE, 0xEF, 0xE1, 0xF1,
        ]
    ));
    let mut signing = Vec::new();
    assert!(matches!(signing_bytes(&fields, &mut signing), Ok(())));
    assert!(same(
        &signing,
        &[
            0x53, 0x54, 0x58, 0x00, 0x12, 0x00, 0x00, 0x22, 0x80, 0x00, 0x00, 0x00, 0x68, 0x40, 0, 0, 0, 0, 0,
            0, 0x0A, 0x73, 0x02, 0xAB, 0xCD, 0xF9, 0xEA, 0x7D, 0x02, 0xBE, 0xEF, 0xE1, 0xF1,
        ]
    ));

    // Out of order, and duplicated, are both refused.
    let mut swapped = Vec::new();
    swapped.push(field(2, 2, true, &[0, 0, 0, 0]));
    swapped.push(field(1, 2, true, &[0, 0]));
    let mut out = Vec::new();
    assert!(matches!(serialize_fields(&swapped, false, &mut out), Err(CodecError::NonCanonicalFieldOrder)));
    let mut twice = Vec::new();
    twice.push(field(1, 2, true, &[0, 0]));
    twice.push(field(1, 2, true, &[0, 0]));
    let mut out = Vec::new();
    assert!(matches!(serialize_fields(&twice, false, &mut out), Err(CodecError::NonCanonicalFieldOrder)));
}

#[test]
fn scan_indexes_what_serialize_writes() {
    let fields = sample_tx();
    let mut full = Vec::new();
    assert!(matches!(serialize_fields(&fields, false, &mut full), Ok(())));
    match scan_object(&full) {
        Ok(spans) => {
            assert!(spans.len() == 6);
            let mut at = 0;
            let mut i = 0;
            while i < spans.len() {
                let span = spans[i];
                let field = &fields[i];
                assert!(span.start == at);
                assert!(span.type_code == field.type_code as u16);
                assert!(span.field_code == field.field_code as u16);
                assert!(span.end - span.value == field.value.len());
                at = span.end;
                i += 1;
            }
            assert!(at == full.len());
        }
        Err(_) => panic!(),
    }
}

#[test]
fn scan_rejects_malformed_framing() {
    // Valid field followed by a stray 0xE1 (xrpl-codec: reject_top_level_object_terminator...).
    assert!(matches!(scan_object(&[0x12, 0x00, 0x03, 0xE1]), Err(CodecError::UnexpectedTerminator)));
    assert!(matches!(scan_object(&[0x12, 0x00, 0x03, 0xF1]), Err(CodecError::UnexpectedTerminator)));
    // Flags before TransactionType.
    assert!(matches!(
        scan_object(&[0x22, 0, 0, 0, 0, 0x12, 0, 0]),
        Err(CodecError::NonCanonicalFieldOrder)
    ));
    // The same field twice.
    assert!(matches!(scan_object(&[0x12, 0, 0, 0x12, 0, 0]), Err(CodecError::NonCanonicalFieldOrder)));
    // Truncated value, truncated VL payload, unterminated array and object.
    assert!(matches!(scan_object(&[0x12, 0x00]), Err(CodecError::UnexpectedEof)));
    assert!(matches!(scan_object(&[0x73, 0x05, 1, 2, 3]), Err(CodecError::UnexpectedEof)));
    assert!(matches!(scan_object(&[0xF9, 0xEA, 0xE1]), Err(CodecError::MissingTerminator)));
    assert!(matches!(scan_object(&[0xEA, 0x7D, 0x00]), Err(CodecError::MissingTerminator)));
    // An array may hold only objects, and each container ends with its own marker.
    assert!(matches!(scan_object(&[0xF9, 0x12, 0, 0, 0xF1]), Err(CodecError::TypeMismatch)));
    assert!(matches!(scan_object(&[0xF9, 0xEA, 0xF1, 0xF1]), Err(CodecError::UnexpectedTerminator)));
    assert!(matches!(scan_object(&[0xF9, 0xE1]), Err(CodecError::UnexpectedTerminator)));
    // Fields inside a nested object must ascend too.
    assert!(matches!(
        scan_object(&[0xEA, 0x22, 0, 0, 0, 0, 0x12, 0, 0, 0xE1]),
        Err(CodecError::NonCanonicalFieldOrder)
    ));
    // The empty object is an object with no field.
    match scan_object(&[]) {
        Ok(spans) => assert!(spans.len() == 0),
        Err(_) => panic!(),
    }
}

#[test]
fn nesting_stops_at_max_depth() {
    // k nested inner objects (0xEA ... 0xE1) inside a top-level Memo-like object field.
    let mut k = 1;
    while k <= 12 {
        let mut buf = Vec::new();
        let mut i = 0;
        while i < k {
            buf.push(0xEA);
            i += 1;
        }
        i = 0;
        while i < k {
            buf.push(0xE1);
            i += 1;
        }
        let accepted = matches!(scan_object(&buf), Ok(_));
        // Top-level body is depth 0; an object body at depth 10 may exist but must be empty.
        assert!(accepted == (k <= 10));
        k += 1;
    }
    assert!(matches!(skip_container(&[0xE1], 0, false), Ok(1)));
    assert!(matches!(skip_container(&[0xF1], 0, true), Ok(1)));
    assert!(matches!(skip_container(&[], 0, true), Err(CodecError::MissingTerminator)));
}

#[test]
fn leaf_lengths() {
    assert!(matches!(leaf_len(1, &[0, 0], 0), Ok(2)));
    assert!(matches!(leaf_len(5, &[0; 32], 0), Ok(32)));
    assert!(matches!(leaf_len(5, &[0; 31], 0), Err(CodecError::UnexpectedEof)));
    assert!(matches!(leaf_len(6, &[0x40, 0, 0, 0, 0, 0, 0, 1], 0), Ok(8)));
    assert!(matches!(leaf_len(6, &[0xD4; 48], 0), Ok(48)));
    assert!(matches!(leaf_len(6, &[0xD4; 47], 0), Err(CodecError::UnexpectedEof)));
    assert!(matches!(leaf_len(6, &[0x60; 33], 0), Ok(33)));
    assert!(matches!(leaf_len(8, &[0x14, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20], 0), Ok(21)));
    assert!(matches!(leaf_len(8, &[0x02, 1, 2], 0), Err(CodecError::InvalidValueLength)));
    assert!(matches!(leaf_len(19, &[0x01, 1], 0), Err(CodecError::InvalidValueLength)));
    assert!(matches!(leaf_len(18, &[0x00], 0), Ok(1)));
    assert!(matches!(leaf_len(18, &[0x02, 0x00], 0), Err(CodecError::InvalidPathSet)));
    assert!(matches!(leaf_len(24, &[0; 20], 0), Ok(20)));
    assert!(matches!(leaf_len(11, &[0; 20], 0), Err(CodecError::UnknownType)));
    assert!(matches!(leaf_len(1, &[0, 0], 9), Err(CodecError::UnexpectedEof)));
}

fn normal(negative: bool, mantissa: u64, exponent: i32) -> (u64, i32, bool) {
    match normalize_iou(negative, mantissa, exponent) {
        Ok(v) => (v.mantissa, v.exponent, v.negative),
        Err(_) => panic!(),
    }
}

#[test]
fn iou_normalization() {
    assert!(normal(false, 0, 0) == (0, -100, false));
    assert!(normal(true, 0, 55) == (0, -100, false));
    assert!(normal(false, 1, 0) == (1_000_000_000_000_000, -15, false));
    assert!(normal(true, 25, -1) == (2_500_000_000_000_000, -15, true));
    assert!(normal(false, 1_000_000_000_000_000, -15) == (1_000_000_000_000_000, -15, false));
    assert!(normal(false, 9_999_999_999_999_999, 80) == (9_999_999_999_999_999, 80, false));
    // Round to nearest, ties to even.
    assert!(normal(false, 12_345_678_901_234_565, 0) == (1_234_567_890_123_456, 1, false));
    assert!(normal(false, 12_345_678_901_234_575, 0) == (1_234_567_890_123_458, 1, false));
    assert!(normal(false, 12_345_678_901_234_566, 0) == (1_234_567_890_123_457, 1, false));
    assert!(normal(false, 99_999_999_999_999_995, 0) == (1_000_000_000_000_000, 2, false));
    assert!(normal(false, u64::MAX, 0) == (1_844_674_407_370_955, 4, false));
    // Underflow flushes to zero, overflow is an error.
    assert!(normal(true, 1, -112) == (0, -100, false));
    assert!(normal(false, 1, -111) == (0, -100, false));
    assert!(normal(false, 1, -81) == (1_000_000_000_000_000, -96, false));
    assert!(normal(false, 1, -82) == (0, -100, false));
    assert!(matches!(normalize_iou(false, 1, 96), Err(CodecError::AmountOverflow)));
    assert!(normal(false, 1, 95) == (1_000_000_000_000_000, 80, false));
}

#[test]
fn amount_words() {
    assert!(matches!(encode_xrp(10, false), Ok(0x4000_0000_0000_000A)));
    assert!(matches!(encode_xrp(10, true), Ok(0x0000_0000_0000_000A)));
    assert!(matches!(encode_xrp(0, true), Ok(0x4000_0000_0000_0000)));
    assert!(matches!(encode_xrp(0x2000_0000_0000_0000, false), Err(CodecError::InvalidAmount)));
    assert!(matches!(decode_xrp(0x4000_0000_0000_000A), Ok((10, false))));
    assert!(matches!(decode_xrp(0x0000_0000_0000_000A), Ok((10, true))));
    assert!(matches!(decode_xrp(0), Err(CodecError::InvalidAmount)));
    assert!(matches!(decode_xrp(0x6000_0000_0000_0001), Err(CodecError::InvalidAmount)));
    assert!(matches!(decode_xrp(0x8000_0000_0000_0000), Err(CodecError::InvalidAmount)));

    // 1.0 = 10^15 × 10^-15
    let one = IouValue { mantissa: 1_000_000_000_000_000, exponent: -15, negative: false };
    assert!(matches!(encode_iou(one), Ok(0xD483_8D7E_A4C6_8000)));
    let minus_one = IouValue { mantissa: 1_000_000_000_000_000, exponent: -15, negative: true };
    assert!(matches!(encode_iou(minus_one), Ok(0x9483_8D7E_A4C6_8000)));
    let zero = IouValue { mantissa: 0, exponent: -100, negative: false };
    assert!(matches!(encode_iou(zero), Ok(0x8000_0000_0000_0000)));
    match decode_iou(0xD483_8D7E_A4C6_8000) {
        Ok(v) => assert!(v.mantissa == 1_000_000_000_000_000 && v.exponent == -15 && !v.negative),
        Err(_) => panic!(),
    }
    match decode_iou(0x8000_0000_0000_0000) {
        Ok(v) => assert!(v.mantissa == 0 && v.exponent == -100 && !v.negative),
        Err(_) => panic!(),
    }
    // Non-canonical: zero mantissa with other bits, short mantissa, XRP word.
    assert!(matches!(decode_iou(0xC000_0000_0000_0000), Err(CodecError::InvalidAmount)));
    assert!(matches!(decode_iou(0xD480_0000_0000_0001), Err(CodecError::InvalidAmount)));
    assert!(matches!(decode_iou(0x4000_0000_0000_000A), Err(CodecError::InvalidAmount)));
    let short = IouValue { mantissa: 5, exponent: 0, negative: false };
    assert!(matches!(encode_iou(short), Err(CodecError::InvalidAmount)));
}
