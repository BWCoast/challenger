//! Writes differential-test cases for `xrpl-codec-rattle`, and what `crates/xrpl-codec` answers.
//!
//! usage: codec_cases <fixtures-dir> <out-dir>     (writes cases.txt and expected.txt)
//!
//! Line formats are those of `xrpl-codec-rattle/cli/src/main.rs`. For `SC` (scan), a blob that
//! the reference refuses is answered `REJ <Variant>`; `compare.py` knows which refusals the
//! framing kernel must share.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use xrpl_codec::{
    canonicalize_iou, decode_header, decode_vl_len, deserialize, encode_raw_header, encode_vl_len,
    serialize, signing_bytes, CodecError, Currency, IouValue, STAmount, STObject, ALL_FIELDS,
};
use xrpl_crypto::{AccountId, HashPrefix};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn hex_of(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "-".to_owned()
    } else {
        hex::encode_upper(bytes)
    }
}

fn class(e: &CodecError) -> &'static str {
    match e {
        CodecError::UnexpectedEof => "EOF",
        CodecError::VlLengthTooLarge(_) => "VLBIG",
        CodecError::InvalidVlLength => "VLBAD",
        CodecError::InvalidFieldHeader { .. } => "HDR",
        CodecError::NonCanonicalFieldOrder => "ORDER",
        CodecError::UnexpectedTerminator => "TERM",
        CodecError::MissingTerminator => "NOTERM",
        CodecError::MaxDepthExceeded => "DEPTH",
        CodecError::InvalidAmount(_) => "AMOUNT",
        CodecError::AmountOverflow => "OVERFLOW",
        _ => "OTHER",
    }
}

fn variant(e: &CodecError) -> String {
    let text = format!("{e:?}");
    text.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("").to_owned()
}

struct Out {
    cases: String,
    expected: String,
    count: usize,
}

impl Out {
    fn add(&mut self, case: String, expected: String) {
        self.cases.push_str(&case);
        self.cases.push('\n');
        self.expected.push_str(&expected);
        self.expected.push('\n');
        self.count += 1;
    }
}

fn vl_encode(out: &mut Out, len: usize) {
    let mut bytes = Vec::new();
    let expected = match encode_vl_len(len, &mut bytes) {
        Ok(()) => format!("OK {}", hex_of(&bytes)),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("VE {len}"), expected);
}

fn vl_decode(out: &mut Out, bytes: &[u8]) {
    let mut slice = bytes;
    let expected = match decode_vl_len(&mut slice) {
        Ok(len) => format!("OK {len} {}", bytes.len() - slice.len()),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("VD {}", hex_of(bytes)), expected);
}

fn field_encode(out: &mut Out, t: u8, f: u8) {
    let mut bytes = Vec::new();
    let expected = match encode_raw_header(t, f, &mut bytes) {
        Ok(()) => format!("OK {}", hex_of(&bytes)),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("FE {t} {f}"), expected);
}

fn field_decode(out: &mut Out, bytes: &[u8]) {
    let mut slice = bytes;
    let expected = match decode_header(&mut slice) {
        Ok((t, f)) => format!("OK {t} {f} {}", bytes.len() - slice.len()),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("FD {}", hex_of(bytes)), expected);
}

/// The reference's view of a blob's top-level fields: each field's extent is the length of an
/// object that holds it alone, since the canonical encoding is unique.
fn spans_of(obj: &STObject) -> Option<String> {
    let mut text = format!("OK {}", obj.len());
    let mut at = 0usize;
    for (field, value) in obj.iter() {
        let mut single = STObject::new();
        single.insert(*field, value.clone()).ok()?;
        let bytes = serialize(&single).ok()?;
        let t = field.st_type as u16;
        let f = field.field_code;
        let header = match (t < 16, f < 16) {
            (true, true) => 1,
            (false, false) => 3,
            _ => 2,
        };
        write!(text, " {t}.{f}:{at}:{}:{}", at + header, at + bytes.len()).ok()?;
        at += bytes.len();
    }
    Some(text)
}

fn scan(out: &mut Out, bytes: &[u8]) -> Option<STObject> {
    let (expected, obj) = match deserialize(bytes) {
        Ok(obj) => (spans_of(&obj).unwrap_or_else(|| "REJ Reserialize".to_owned()), Some(obj)),
        Err(e) => (format!("REJ {}", variant(&e)), None),
    };
    out.add(format!("SC {}", hex_of(bytes)), expected);
    obj
}

fn reserialize(out: &mut Out, bytes: &[u8], obj: &STObject) {
    let flags: String = obj.iter().map(|(field, _)| if field.is_signing { '1' } else { '0' }).collect();
    let flags = if flags.is_empty() { "-".to_owned() } else { flags };
    if let Ok(full) = serialize(obj) {
        out.add(format!("SF {} {flags}", hex_of(bytes)), format!("OK {}", hex_of(&full)));
    }
    if let Ok(signing) = signing_bytes(obj, HashPrefix::TxSign) {
        out.add(format!("SS {} {flags}", hex_of(bytes)), format!("OK {}", hex_of(&signing)));
    }
}

fn normalize(out: &mut Out, negative: bool, mantissa: u64, exponent: i32) {
    let expected = match canonicalize_iou(negative, u128::from(mantissa), exponent) {
        Ok(v) => format!("OK {} {} {}", v.mantissa, v.exponent, u8::from(v.negative)),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("NI {} {mantissa} {exponent}", u8::from(negative)), expected);
}

fn xrp_encode(out: &mut Out, drops: u64, negative: bool) {
    let mut bytes = Vec::new();
    let expected = match (STAmount::Xrp { drops, negative }).encode(&mut bytes) {
        Ok(()) => format!("OK {}", u64::from_be_bytes(bytes[..8].try_into().unwrap())),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("XE {drops} {}", u8::from(negative)), expected);
}

/// `decode_xrp` reads the 8-byte XRP form only. A word with the MPT bit starts the 33-byte MPT
/// form in the reference (which then asks for more bytes), so here it is simply not an XRP word.
fn xrp_decode(out: &mut Out, word: u64) {
    let bytes = word.to_be_bytes();
    let mut slice = &bytes[..];
    if word & (1 << 61) != 0 && word & (1 << 63) == 0 {
        out.add(format!("XD {word}"), "ERR AMOUNT".to_owned());
        return;
    }
    let expected = match STAmount::decode(&mut slice) {
        Ok(STAmount::Xrp { drops, negative }) => format!("OK {drops} {}", u8::from(negative)),
        Ok(_) => "ERR AMOUNT".to_owned(),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("XD {word}"), expected);
}

fn currency_and_issuer() -> (Currency, AccountId) {
    (Currency::from_iso("USD").unwrap(), AccountId::from_bytes([0x22; 20]))
}

fn iou_encode(out: &mut Out, mantissa: u64, exponent: i16, negative: bool) {
    let (currency, issuer) = currency_and_issuer();
    let amount = STAmount::Iou { value: IouValue { mantissa, exponent, negative }, currency, issuer };
    let mut bytes = Vec::new();
    let expected = match amount.encode(&mut bytes) {
        Ok(()) => format!("OK {}", u64::from_be_bytes(bytes[..8].try_into().unwrap())),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("IE {mantissa} {exponent} {}", u8::from(negative)), expected);
}

/// Only for words with the IOU bit.
fn iou_decode(out: &mut Out, word: u64) {
    let (currency, issuer) = currency_and_issuer();
    let mut bytes = word.to_be_bytes().to_vec();
    bytes.extend_from_slice(currency.as_bytes());
    bytes.extend_from_slice(issuer.as_bytes());
    let mut slice = &bytes[..];
    let expected = match STAmount::decode(&mut slice) {
        Ok(STAmount::Iou { value, .. }) => {
            format!("OK {} {} {}", value.mantissa, value.exponent, u8::from(value.negative))
        }
        Ok(_) => "ERR AMOUNT".to_owned(),
        Err(e) => format!("ERR {}", class(&e)),
    };
    out.add(format!("ID {word}"), expected);
}

fn fixture_blobs(dir: &Path) -> Vec<Vec<u8>> {
    let mut blobs = Vec::new();
    let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    for path in names {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let json: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        for key in ["tx_blob", "expected_meta_blob"] {
            if let Some(text) = json.get(key).and_then(|v| v.as_str()) {
                if let Ok(bytes) = hex::decode(text) {
                    blobs.push(bytes);
                }
            }
        }
        for key in ["pre_state", "expected_post_state"] {
            if let Some(map) = json.get(key).and_then(|v| v.as_object()) {
                for value in map.values() {
                    if let Some(bytes) = value.as_str().and_then(|t| hex::decode(t).ok()) {
                        blobs.push(bytes);
                    }
                }
            }
        }
    }
    blobs.sort();
    blobs.dedup();
    blobs
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let fixtures = Path::new(&args[1]);
    let out_dir = Path::new(&args[2]);
    fs::create_dir_all(out_dir).unwrap();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = Out { cases: String::new(), expected: String::new(), count: 0 };
    let mut summary = String::new();
    fn mark_in(summary: &mut String, out: &Out, name: &str, before: usize) {
        writeln!(summary, "{name}: {}", out.count - before).unwrap();
    }

    // VL encode: every length up to 13_000, the edges, and random ones up to 2^21.
    let before = out.count;
    for len in 0..=13_000usize {
        vl_encode(&mut out, len);
    }
    for len in [918_740usize, 918_743, 918_744, 918_745, 918_746, 1 << 20, 16_777_215, 16_777_216, usize::MAX] {
        vl_encode(&mut out, len);
    }
    for _ in 0..20_000 {
        vl_encode(&mut out, rng.below(1 << 21) as usize);
    }
    mark_in(&mut summary, &out, "vl_encode", before);

    // VL decode: every 1- and 2-byte string, and 3- and 4-byte strings over every first byte.
    let before = out.count;
    vl_decode(&mut out, &[]);
    for b0 in 0..=255u8 {
        vl_decode(&mut out, &[b0]);
        for b1 in 0..=255u8 {
            vl_decode(&mut out, &[b0, b1]);
        }
        for _ in 0..200 {
            vl_decode(&mut out, &[b0, rng.next() as u8, rng.next() as u8]);
            vl_decode(&mut out, &[b0, rng.next() as u8, rng.next() as u8, rng.next() as u8]);
        }
    }
    for b1 in 0..=255u8 {
        for b2 in [0u8, 1, 22, 23, 24, 127, 255] {
            vl_decode(&mut out, &[254, b1, b2]);
        }
    }
    mark_in(&mut summary, &out, "vl_decode", before);

    // Field header encode: every pair of codes.
    let before = out.count;
    for t in 0..=255u8 {
        for f in 0..=255u8 {
            field_encode(&mut out, t, f);
        }
    }
    mark_in(&mut summary, &out, "field_encode", before);

    // Field header decode: every 1- and 2-byte string, every 3-byte string that starts with
    // zero, and random longer ones.
    let before = out.count;
    field_decode(&mut out, &[]);
    for b0 in 0..=255u8 {
        field_decode(&mut out, &[b0]);
        for b1 in 0..=255u8 {
            field_decode(&mut out, &[b0, b1]);
            field_decode(&mut out, &[0, b0, b1]);
        }
    }
    for _ in 0..50_000 {
        let n = 3 + rng.below(3) as usize;
        let bytes: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        field_decode(&mut out, &bytes);
    }
    mark_in(&mut summary, &out, "field_decode", before);

    // Sort key: every field of the registry.
    let before = out.count;
    for field in ALL_FIELDS {
        out.add(format!("SK {} {}", field.st_type as u16, field.field_code), format!("OK {}", field.sort_key()));
    }
    mark_in(&mut summary, &out, "sort_key", before);

    // Objects: every blob of the golden fixtures, scanned, re-serialized in full and for signing.
    let blobs = fixture_blobs(fixtures);
    let before = out.count;
    let mut accepted = 0;
    for blob in &blobs {
        if let Some(obj) = scan(&mut out, blob) {
            accepted += 1;
            reserialize(&mut out, blob, &obj);
        }
    }
    mark_in(&mut summary, &out, "fixture_objects", before);
    writeln!(summary, "fixture_blobs: {} (reference accepts {accepted})", blobs.len()).unwrap();

    // Mutants of those blobs: truncations, byte flips, deletions, insertions and swaps.
    let before = out.count;
    for blob in &blobs {
        if blob.is_empty() {
            continue;
        }
        for _ in 0..12 {
            let cut = rng.below(blob.len() as u64) as usize;
            scan(&mut out, &blob[..cut]);
        }
        for _ in 0..30 {
            let mut mutant = blob.clone();
            let at = rng.below(mutant.len() as u64) as usize;
            match rng.below(5) {
                0 => mutant[at] ^= 1 << rng.below(8),
                1 => mutant[at] = rng.next() as u8,
                2 => {
                    mutant.remove(at);
                }
                3 => mutant.insert(at, rng.next() as u8),
                _ => {
                    let other = rng.below(mutant.len() as u64) as usize;
                    mutant.swap(at, other);
                }
            }
            scan(&mut out, &mutant);
        }
        // The object twice over: every field repeats, so it is out of order.
        let mut doubled = blob.clone();
        doubled.extend_from_slice(blob);
        scan(&mut out, &doubled);
    }
    for _ in 0..20_000 {
        let n = rng.below(40) as usize;
        let bytes: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
        scan(&mut out, &bytes);
    }
    mark_in(&mut summary, &out, "mutant_objects", before);

    // IOU normalization.
    let before = out.count;
    for mantissa in [0u64, 1, 9, 10, 999_999_999_999_999, 1_000_000_000_000_000, 9_999_999_999_999_999,
        10_000_000_000_000_000, 99_999_999_999_999_995, 99_999_999_999_999_994, 12_345_678_901_234_565,
        12_345_678_901_234_575, u64::MAX, u64::MAX - 1, 1 << 63] {
        for exponent in [-200, -113, -112, -111, -110, -97, -96, -95, -82, -81, -80, -16, -15, -1, 0, 1, 15, 64, 65,
            76, 77, 78, 79, 80, 81, 95, 96, 97, 200, i32::MIN, i32::MAX] {
            normalize(&mut out, false, mantissa, exponent);
            normalize(&mut out, true, mantissa, exponent);
        }
    }
    for _ in 0..200_000 {
        let digits = rng.below(20);
        let mantissa = if digits == 0 { 0 } else { rng.next() % 10u64.saturating_pow(digits as u32).max(1) };
        let mantissa = if rng.below(8) == 0 { rng.next() } else { mantissa };
        let exponent = rng.below(400) as i32 - 200;
        normalize(&mut out, rng.below(2) == 1, mantissa, exponent);
    }
    mark_in(&mut summary, &out, "iou_normalize", before);

    // Amount words.
    let before = out.count;
    for drops in [0u64, 1, 10, 100_000_000_000_000_000, (1 << 61) - 1, 1 << 61, (1 << 61) + 1, 1 << 62, 1 << 63, u64::MAX] {
        xrp_encode(&mut out, drops, false);
        xrp_encode(&mut out, drops, true);
    }
    for _ in 0..50_000 {
        let drops = rng.next() >> (2 + rng.below(40));
        xrp_encode(&mut out, drops, rng.below(2) == 1);
    }
    for word in [0u64, 1, 1 << 62, (1 << 62) + 1, (1 << 62) - 1, (1 << 61) - 1, (1 << 62) + (1 << 61) - 1] {
        xrp_decode(&mut out, word);
    }
    for _ in 0..50_000 {
        // Bits 63 and 61 clear.
        let word = (rng.next() >> rng.below(30)) & !(1 << 63) & !(1 << 61);
        xrp_decode(&mut out, word);
    }
    for _ in 0..100_000 {
        let canonical = rng.below(3) != 0;
        let mantissa = if canonical {
            1_000_000_000_000_000 + rng.below(9_000_000_000_000_000)
        } else {
            rng.next() >> rng.below(64)
        };
        let exponent = if canonical { rng.below(177) as i16 - 96 } else { rng.below(400) as i16 - 200 };
        iou_encode(&mut out, mantissa, exponent, rng.below(2) == 1);
    }
    for (mantissa, exponent) in [(0u64, -100i16), (0, 0), (1_000_000_000_000_000, -96), (1_000_000_000_000_000, -97),
        (9_999_999_999_999_999, 80), (9_999_999_999_999_999, 81), (999_999_999_999_999, 0), (10_000_000_000_000_000, 0)] {
        iou_encode(&mut out, mantissa, exponent, false);
        iou_encode(&mut out, mantissa, exponent, true);
    }
    for word in [1u64 << 63, (1 << 63) | 1, 3 << 62, u64::MAX, 0xD483_8D7E_A4C6_8000, 0x9483_8D7E_A4C6_8000] {
        iou_decode(&mut out, word);
    }
    for _ in 0..100_000 {
        let word = if rng.below(2) == 0 {
            // A plausible word: IOU bit, random sign and exponent, a mantissa near the range.
            let top = 512 | rng.below(512);
            let mantissa = 900_000_000_000_000 + rng.below(9_200_000_000_000_000);
            (top << 54) | (mantissa & ((1 << 54) - 1))
        } else {
            rng.next() | (1 << 63)
        };
        iou_decode(&mut out, word);
    }
    mark_in(&mut summary, &out, "amount_words", before);

    fs::write(out_dir.join("cases.txt"), &out.cases).unwrap();
    fs::write(out_dir.join("expected.txt"), &out.expected).unwrap();
    writeln!(summary, "total: {}", out.count).unwrap();
    fs::write(out_dir.join("summary.txt"), &summary).unwrap();
    print!("{summary}");
}
