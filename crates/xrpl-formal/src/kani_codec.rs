//! Kani symbolic proofs for `xrpl-codec` variable-length (VL) framing, `Currency`, and `Issue`.

use xrpl_codec::{decode_vl_len, encode_vl_len, Currency, Issue};
use xrpl_crypto::AccountId;

/// Proves `decode_vl_len(encode_vl_len(n)) == Ok(n)` for ALL valid XRPL VL lengths `0..=918_744`.
#[kani::proof]
fn proof_vl_length_bijection() {
    let len: usize = kani::any();
    kani::assume(len <= 918_744);
    let mut buf = Vec::with_capacity(3);
    encode_vl_len(len, &mut buf).unwrap();
    assert!(!buf.is_empty() && buf.len() <= 3);
    let mut slice = buf.as_slice();
    let decoded = decode_vl_len(&mut slice).unwrap();
    assert!(slice.is_empty());
    assert_eq!(decoded, len);
}

/// Proves `encode_vl_len` rejects any length `> 918_744` without panicking.
#[kani::proof]
fn proof_vl_length_rejects_oversized() {
    let len: usize = kani::any();
    kani::assume(len > 918_744);
    let mut buf = Vec::new();
    assert!(encode_vl_len(len, &mut buf).is_err());
}

/// Proves `decode_vl_len` never panics on any arbitrary 0..=3 byte slice
/// and never returns a length exceeding the XRPL maximum `918_744`.
#[kani::proof]
fn proof_vl_decode_arbitrary_no_panic() {
    let raw: [u8; 3] = kani::any();
    let n: usize = kani::any();
    kani::assume(n <= 3);
    let mut slice = &raw[..n];
    if let Ok(len) = decode_vl_len(&mut slice) {
        assert!(len <= 918_744);
    }
}

/// Proves `Currency::is_xrp` and `Currency::is_bad_currency` are mutually exclusive
/// and `Issue::iou` rejects both XRP currency and bad currency (`0x00..00585250..`).
#[kani::proof]
fn proof_currency_and_issue_invariants() {
    let raw: [u8; 20] = kani::any();
    let cur = Currency(raw);
    // XRP (all zeros) and BAD ("XRP" ISO bytes) can never both be true.
    assert!(!(cur.is_xrp() && cur.is_bad_currency()));
    let issuer = AccountId([0x22; 20]);
    let res = Issue::iou(cur, issuer);
    if cur.is_xrp() || cur.is_bad_currency() {
        assert!(res.is_err());
    } else {
        let issue = res.unwrap();
        let mut buf = Vec::with_capacity(40);
        issue.encode(&mut buf).unwrap();
        assert_eq!(buf.len(), 40);
        let mut slice = buf.as_slice();
        let decoded = Issue::decode(&mut slice).unwrap();
        assert!(slice.is_empty());
        assert_eq!(decoded, issue);
    }
}
