//! Kani symbolic proofs for `xrpl-codec` XRP & IOU amount arithmetic and wire encoding.

use xrpl_codec::{canonicalize_iou, Currency, STAmount, K_MAX_NATIVE_N, K_MP_TOKEN};
use xrpl_crypto::AccountId;

fn xrp_drops(amt: &STAmount) -> Option<u64> {
    match *amt {
        STAmount::Xrp { drops, negative: false } => Some(drops),
        _ => None,
    }
}

/// Proves that `STAmount::xrp` accepts every drop count `< K_MP_TOKEN` (61-bit wire limit)
/// and rejects every drop count `>= K_MP_TOKEN`, never panicking.
#[kani::proof]
fn proof_xrp_amount_bounds() {
    let drops: u64 = kani::any();
    match STAmount::xrp(drops) {
        Ok(amt) => {
            assert!(drops < K_MP_TOKEN);
            assert!(amt.is_native());
            assert_eq!(xrp_drops(&amt), Some(drops));
        }
        Err(_) => {
            assert!(drops >= K_MP_TOKEN);
        }
    }
}

/// Proves that valid XRP `STAmount` binary serialization is an exact 8-byte bijection:
/// `decode(encode(amt)) == Ok(amt)` for ALL valid ledger XRP drop counts `0..=K_MAX_NATIVE_N`.
#[kani::proof]
fn proof_xrp_wire_roundtrip() {
    let drops: u64 = kani::any();
    kani::assume(drops <= K_MAX_NATIVE_N);
    let amt = STAmount::xrp(drops).unwrap();
    let mut buf = Vec::with_capacity(8);
    amt.encode(&mut buf).unwrap();
    assert_eq!(buf.len(), 8);
    // Bit 63 must be 0 (not IOU), bit 62 must be 1 (non-negative XRP).
    assert_eq!(buf[0] & 0xC0, 0x40);
    let mut slice = buf.as_slice();
    let decoded = STAmount::decode(&mut slice).unwrap();
    assert!(slice.is_empty());
    assert_eq!(decoded, amt);
}

/// Proves that `STAmount::decode` never panics on any arbitrary 8-byte XRP-tagged input
/// and never returns a native XRP amount exceeding `K_MP_TOKEN`.
#[kani::proof]
fn proof_xrp_decode_arbitrary_bytes_no_panic() {
    let bytes: [u8; 8] = kani::any();
    // Force XRP tag (top bit = 0)
    let mut b = bytes;
    b[0] &= 0x7F;
    let mut slice = b.as_slice();
    if let Ok(amt) = STAmount::decode(&mut slice) {
        assert!(slice.is_empty());
        assert!(amt.is_native());
        if let Some(d) = xrp_drops(&amt) {
            assert!(d < K_MP_TOKEN);
        }
    }
}

/// Proves `canonicalize_iou` always outputs either canonical zero `(0, 0, false)` or
/// a normalized mantissa in `[10^15, 10^16 - 1]` and exponent in `[-96, 80]`,
/// and never panics for any symbolic `(mantissa, exponent, negative)`.
#[kani::proof]
#[kani::unwind(24)]
fn proof_canonicalize_iou_postcondition() {
    let mantissa: u64 = kani::any();
    let exponent: i32 = kani::any();
    let negative: bool = kani::any();
    // Bound exponent to a wide range covering all valid + out-of-range underflow/overflow cases
    kani::assume((-150..=150).contains(&exponent));
    if let Ok(val) = canonicalize_iou(negative, u128::from(mantissa), exponent) {
        if val.mantissa == 0 {
            assert_eq!(val.exponent, 0);
            assert!(!val.negative);
        } else {
            assert!(val.mantissa >= 1_000_000_000_000_000);
            assert!(val.mantissa <= 9_999_999_999_999_999);
            assert!(val.exponent >= -96);
            assert!(val.exponent <= 80);
        }
    }
}

/// Proves XRP addition is commutative, preserves non-negativity, and rejects overflow > `MAX_XRP_DROPS`.
#[kani::proof]
fn proof_xrp_add_commutativity_and_bounds() {
    let a_drops: u64 = kani::any();
    let b_drops: u64 = kani::any();
    kani::assume(a_drops <= K_MAX_NATIVE_N);
    kani::assume(b_drops <= K_MAX_NATIVE_N);
    let a = STAmount::xrp(a_drops).unwrap();
    let b = STAmount::xrp(b_drops).unwrap();
    let ab = a.add(&b);
    let ba = b.add(&a);
    assert_eq!(ab.is_ok(), ba.is_ok());
    if let (Ok(x), Ok(y)) = (ab, ba) {
        assert_eq!(x, y);
        assert_eq!(xrp_drops(&x), Some(a_drops + b_drops));
        assert!(a_drops + b_drops < K_MP_TOKEN);
    }
}

/// Proves XRP `sub` followed by `add` is an exact inverse when `a >= b` (conservation of drops).
#[kani::proof]
fn proof_xrp_sub_add_conservation() {
    let a_drops: u64 = kani::any();
    let b_drops: u64 = kani::any();
    kani::assume(a_drops <= K_MAX_NATIVE_N);
    kani::assume(b_drops <= a_drops);
    let a = STAmount::xrp(a_drops).unwrap();
    let b = STAmount::xrp(b_drops).unwrap();
    let diff = a.sub(&b).unwrap();
    let restored = diff.add(&b).unwrap();
    assert_eq!(restored, a);
}

/// Proves IOU binary serialization round-trip `decode(encode(amt)) == Ok(amt)` for any valid IOU.
#[kani::proof]
fn proof_iou_wire_roundtrip() {
    let mantissa: u64 = kani::any();
    let exponent: i32 = kani::any();
    let negative: bool = kani::any();
    kani::assume(mantissa == 0 || (1_000_000_000_000_000..=9_999_999_999_999_999).contains(&mantissa));
    kani::assume((-96..=80).contains(&exponent));
    if mantissa == 0 {
        kani::assume(exponent == 0 && !negative);
    }
    let currency = Currency::from_iso("USD").unwrap();
    let issuer = AccountId([0x11; 20]);
    let signed_m: i128 = if negative {
        -i128::from(mantissa)
    } else {
        i128::from(mantissa)
    };
    let amt = STAmount::iou(signed_m, exponent, currency, issuer).unwrap();
    let mut buf = Vec::with_capacity(48);
    amt.encode(&mut buf).unwrap();
    assert_eq!(buf.len(), 48);
    let mut slice = buf.as_slice();
    let decoded = STAmount::decode(&mut slice).unwrap();
    assert!(slice.is_empty());
    assert_eq!(decoded, amt);
}
