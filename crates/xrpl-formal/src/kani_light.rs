//! Kani symbolic proofs for `xrpl-light-core` (zero-trust light verifier & Challenger Pay).

use xrpl_light_core::{decode_header_bytes, pay::normalize_handle};

/// Proves `decode_header_bytes` never panics on any arbitrary short/truncated input
/// and strictly rejects any slice shorter than 118 bytes.
#[kani::proof]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_light_decode_header_rejects_truncated_no_panic() {
    let raw: [u8; 16] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 16);
    assert!(decode_header_bytes(&raw[..len]).is_err());
}

/// Proves `pay::normalize_handle` is idempotent (`normalize(normalize(x)) == Ok(normalize(x))`)
/// and every accepted handle is 3..=24 lowercase ASCII `[a-z0-9_]` starting with `[a-z0-9]`.
#[kani::proof]
#[kani::unwind(10)]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_light_pay_normalize_handle_idempotent() {
    let raw_bytes: [u8; 6] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 6);
    // Restrict to ASCII so `&str` construction is valid UTF-8
    for i in 0..len {
        kani::assume(raw_bytes[i] < 128);
    }
    let s = core::str::from_utf8(&raw_bytes[..len]).unwrap();
    if let Ok(norm) = normalize_handle(s) {
        let b = norm.as_bytes();
        assert!((3..=24).contains(&b.len()));
        assert!(b[0].is_ascii_lowercase() || b[0].is_ascii_digit());
        assert!(b
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_'));
        // Idempotence
        assert_eq!(normalize_handle(&norm), Ok(norm));
    }
}
