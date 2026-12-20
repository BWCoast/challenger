//! Differential-test driver for `xrpl_codec` (Rust dialect; it only parses lines and prints).
//!
//! Each input line is `OP ARG..`, and each gets one output line. The Rust harness in
//! `experimental/rattle/diff-harness` writes the same lines from `crates/xrpl-codec`.

use std::io::{Read, Write};

use xrpl_codec::CodecError;
use xrpl_codec::amount::{IouValue, decode_iou, decode_xrp, encode_iou, encode_xrp, normalize_iou};
use xrpl_codec::field::{decode_field_id, encode_field_id, sort_key};
use xrpl_codec::ser::{WireField, scan_object, serialize_fields, signing_bytes};
use xrpl_codec::vl::{decode_vl, encode_vl};

fn class(e: CodecError) -> &'static [u8] {
    match e {
        CodecError::UnexpectedEof => b"EOF",
        CodecError::VlLengthTooLarge => b"VLBIG",
        CodecError::InvalidVlLength => b"VLBAD",
        CodecError::InvalidFieldHeader => b"HDR",
        CodecError::NonCanonicalFieldOrder => b"ORDER",
        CodecError::UnexpectedTerminator => b"TERM",
        CodecError::MissingTerminator => b"NOTERM",
        CodecError::MaxDepthExceeded => b"DEPTH",
        CodecError::TypeMismatch => b"TYPE",
        CodecError::UnknownType => b"UNKNOWN",
        CodecError::InvalidValueLength => b"VALLEN",
        CodecError::InvalidPathSet => b"PATH",
        CodecError::InvalidAmount => b"AMOUNT",
        CodecError::AmountOverflow => b"OVERFLOW",
    }
}

fn push_all(out: &mut Vec<u8>, text: &[u8]) {
    out.extend_from_slice(text);
}

fn push_dec(out: &mut Vec<u8>, mut n: u64) {
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (n % 10) as u8;
        count += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    while count > 0 {
        count -= 1;
        out.push(digits[count]);
    }
}

fn push_signed(out: &mut Vec<u8>, n: i64) {
    if n < 0 {
        out.push(b'-');
        push_dec(out, (-n) as u64);
    } else {
        push_dec(out, n as u64);
    }
}

fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    let table = b"0123456789ABCDEF";
    let mut i = 0;
    while i < bytes.len() {
        out.push(table[(bytes[i] >> 4) as usize]);
        out.push(table[(bytes[i] & 15) as usize]);
        i += 1;
    }
    if bytes.len() == 0 {
        out.push(b'-');
    }
}

fn push_err(out: &mut Vec<u8>, e: CodecError) {
    push_all(out, b"ERR ");
    push_all(out, class(e));
}

fn nibble(c: u8) -> u8 {
    if c >= b'0' && c <= b'9' {
        c - b'0'
    } else if c >= b'A' && c <= b'F' {
        c - b'A' + 10
    } else if c >= b'a' && c <= b'f' {
        c - b'a' + 10
    } else {
        0
    }
}

/// `-` stands for the empty string.
fn parse_hex(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut i = 0;
    while i + 1 < text.len() {
        bytes.push(nibble(text[i]) * 16 + nibble(text[i + 1]));
        i += 2;
    }
    bytes
}

fn parse_dec(text: &[u8]) -> u64 {
    let mut n: u64 = 0;
    let mut i = 0;
    while i < text.len() {
        n = n * 10 + (text[i] - b'0') as u64;
        i += 1;
    }
    n
}

fn parse_signed(text: &[u8]) -> i64 {
    if text.len() > 0 && text[0] == b'-' {
        -(parse_dec(&text[1..]) as i64)
    } else {
        parse_dec(text) as i64
    }
}

/// The `index`th space-separated word of `line`, or an empty slice.
fn word(line: &[u8], index: usize) -> &[u8] {
    let mut start = 0;
    let mut seen = 0;
    let mut i = 0;
    while i <= line.len() {
        if i == line.len() || line[i] == b' ' {
            if seen == index {
                return &line[start..i];
            }
            seen += 1;
            start = i + 1;
        }
        i += 1;
    }
    &line[0..0]
}

fn is(op: &[u8], name: &[u8]) -> bool {
    op.len() == 2 && name.len() == 2 && op[0] == name[0] && op[1] == name[1]
}

fn answer(line: &[u8], out: &mut Vec<u8>) {
    let op = word(line, 0);
    if is(op, b"VE") {
        let mut bytes = Vec::new();
        match encode_vl(parse_dec(word(line, 1)) as usize, &mut bytes) {
            Ok(()) => {
                push_all(out, b"OK ");
                push_hex(out, &bytes);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"VD") {
        let bytes = parse_hex(word(line, 1));
        match decode_vl(&bytes, 0) {
            Ok((len, used)) => {
                push_all(out, b"OK ");
                push_dec(out, len as u64);
                out.push(b' ');
                push_dec(out, used as u64);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"FE") {
        let mut bytes = Vec::new();
        let t = parse_dec(word(line, 1)) as u8;
        let f = parse_dec(word(line, 2)) as u8;
        match encode_field_id(t, f, &mut bytes) {
            Ok(()) => {
                push_all(out, b"OK ");
                push_hex(out, &bytes);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"FD") {
        let bytes = parse_hex(word(line, 1));
        match decode_field_id(&bytes, 0) {
            Ok((t, f, used)) => {
                push_all(out, b"OK ");
                push_dec(out, t as u64);
                out.push(b' ');
                push_dec(out, f as u64);
                out.push(b' ');
                push_dec(out, used as u64);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"SK") {
        let t = parse_dec(word(line, 1)) as u16;
        let f = parse_dec(word(line, 2)) as u16;
        push_all(out, b"OK ");
        push_dec(out, sort_key(t, f) as u64);
    } else if is(op, b"SC") {
        let bytes = parse_hex(word(line, 1));
        match scan_object(&bytes) {
            Ok(spans) => {
                push_all(out, b"OK ");
                push_dec(out, spans.len() as u64);
                let mut i = 0;
                while i < spans.len() {
                    let span = spans[i];
                    out.push(b' ');
                    push_dec(out, span.type_code as u64);
                    out.push(b'.');
                    push_dec(out, span.field_code as u64);
                    out.push(b':');
                    push_dec(out, span.start as u64);
                    out.push(b':');
                    push_dec(out, span.value as u64);
                    out.push(b':');
                    push_dec(out, span.end as u64);
                    i += 1;
                }
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"SS") || is(op, b"SF") {
        // Re-serialize a scanned object from its own spans: SF in full, SS as signing bytes.
        // The second word has one `1` (signing) or `0` (not signing) for each top-level field.
        let bytes = parse_hex(word(line, 1));
        let flags = word(line, 2);
        match scan_object(&bytes) {
            Ok(spans) => {
                let mut fields = Vec::new();
                let mut i = 0;
                while i < spans.len() {
                    let span = spans[i];
                    let mut value = Vec::new();
                    value.extend_from_slice(&bytes[span.value..span.end]);
                    fields.push(WireField {
                        type_code: span.type_code as u8,
                        field_code: span.field_code as u8,
                        signing: i < flags.len() && flags[i] == b'1',
                        value,
                    });
                    i += 1;
                }
                let mut written = Vec::new();
                let result = if is(op, b"SS") {
                    signing_bytes(&fields, &mut written)
                } else {
                    serialize_fields(&fields, false, &mut written)
                };
                match result {
                    Ok(()) => {
                        push_all(out, b"OK ");
                        push_hex(out, &written);
                    }
                    Err(e) => push_err(out, e),
                }
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"NI") {
        let negative = parse_dec(word(line, 1)) == 1;
        let mantissa = parse_dec(word(line, 2));
        let exponent = parse_signed(word(line, 3)) as i32;
        match normalize_iou(negative, mantissa, exponent) {
            Ok(v) => push_iou(out, v),
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"XE") {
        let drops = parse_dec(word(line, 1));
        let negative = parse_dec(word(line, 2)) == 1;
        match encode_xrp(drops, negative) {
            Ok(w) => {
                push_all(out, b"OK ");
                push_dec(out, w);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"XD") {
        match decode_xrp(parse_dec(word(line, 1))) {
            Ok((drops, negative)) => {
                push_all(out, b"OK ");
                push_dec(out, drops);
                out.push(b' ');
                out.push(if negative { b'1' } else { b'0' });
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"IE") {
        let v = IouValue {
            mantissa: parse_dec(word(line, 1)),
            exponent: parse_signed(word(line, 2)) as i32,
            negative: parse_dec(word(line, 3)) == 1,
        };
        match encode_iou(v) {
            Ok(w) => {
                push_all(out, b"OK ");
                push_dec(out, w);
            }
            Err(e) => push_err(out, e),
        }
    } else if is(op, b"ID") {
        match decode_iou(parse_dec(word(line, 1))) {
            Ok(v) => push_iou(out, v),
            Err(e) => push_err(out, e),
        }
    } else {
        push_all(out, b"?");
    }
    out.push(b'\n');
}

fn push_iou(out: &mut Vec<u8>, v: IouValue) {
    push_all(out, b"OK ");
    push_dec(out, v.mantissa);
    out.push(b' ');
    push_signed(out, v.exponent as i64);
    out.push(b' ');
    out.push(if v.negative { b'1' } else { b'0' });
}

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\n' {
            if i > start {
                answer(&input[start..i], &mut out);
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < input.len() {
        answer(&input[start..], &mut out);
    }
    std::io::stdout().write_all(&out).unwrap();
}
