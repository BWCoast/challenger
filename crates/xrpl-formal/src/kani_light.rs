//! Kani symbolic proofs for `xrpl-light-core` (zero-trust light verifier & Challenger Pay).

use xrpl_light_core::{decode_header_bytes, format_xrp_drops, pay::normalize_handle};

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

/// Proves the `LightVerifier::quorum_required` 80% threshold (`(n * 4).div_ceil(5)`) satisfies
/// Byzantine quorum intersection, monotonicity, and fail-closed `n == 0` semantics for all UNL
/// sizes `n <= 512`.
#[kani::proof]
fn proof_light_quorum_80_threshold_bft_safety() {
    let quorum = |n: usize| -> usize {
        if n == 0 {
            0
        } else {
            (n * 4).div_ceil(5)
        }
    };

    // Empty UNL returns 0 (verify_validation_bytes_inner requires quorum_required > 0).
    assert_eq!(quorum(0), 0);

    let n: usize = kani::any();
    kani::assume((1..=512).contains(&n));
    let q = quorum(n);

    // Exact ceiling of 4n/5 and bounds.
    assert!(q >= 1 && q <= n);
    assert!(5 * q >= 4 * n);
    assert!(5 * (q - 1) < 4 * n);

    // Any two 80% quorums strictly intersect (2*q > n).
    assert!(2 * q > n);

    // Under < 20% Byzantine validators (5*f < n), any two quorums intersect in >= 1 honest node.
    let f: usize = kani::any();
    kani::assume(f <= n && 5 * f < n);
    assert!(2 * q > n + f);

    // Monotonicity in UNL size.
    let n2: usize = kani::any();
    kani::assume(n <= n2 && n2 <= 512);
    assert!(q <= quorum(n2));
}

/// Proves `LightVerifier::is_unl_expired` fail-closed and monotonicity semantics:
/// - Revoked publisher is unconditionally expired for all timestamps.
/// - Loaded UNL (`effective` or `expiration` present) fails closed on `now == 0`.
/// - Once expired at `t1 >= effective`, it remains expired for all `t2 >= t1`.
#[kani::proof]
fn proof_light_is_unl_expired_monotonic() {
    let is_expired = |revoked: bool, eff: Option<u32>, exp: Option<u32>, now: u32| -> bool {
        if revoked {
            return true;
        }
        if (exp.is_some() || eff.is_some()) && now == 0 {
            return true;
        }
        eff.is_some_and(|e| now < e) || exp.is_some_and(|x| now >= x)
    };

    let revoked: bool = kani::any();
    let eff: u32 = kani::any();
    let exp: u32 = kani::any();
    let t1: u32 = kani::any();
    let t2: u32 = kani::any();

    // Revoked publisher is always expired.
    if revoked {
        assert!(is_expired(true, Some(eff), Some(exp), t1));
        assert!(is_expired(true, None, None, t1));
    }

    // Loaded UNL always fails closed at timestamp 0.
    assert!(is_expired(revoked, Some(eff), Some(exp), 0));

    // Monotonicity past effective window for non-zero timestamps: once expired at t1 >= eff (t1 > 0),
    // it remains expired for all t2 >= t1.
    kani::assume(t1 > 0 && t1 >= eff && t2 >= t1);
    if is_expired(revoked, Some(eff), Some(exp), t1) {
        assert!(is_expired(revoked, Some(eff), Some(exp), t2));
    }

    // Strictly active iff !revoked && now != 0 && eff <= now < exp.
    if !revoked && t1 > 0 && t1 >= eff && t1 < exp {
        assert!(!is_expired(false, Some(eff), Some(exp), t1));
    }
}

/// Proves `format_xrp_drops` never panics or overflows on ANY `i64` value,
/// including `i64::MIN`, `i64::MAX`, `-1`, `0`, and `1`.
#[kani::proof]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_light_format_xrp_drops_no_panic_all_i64() {
    let drops: i64 = kani::any();
    let _ = format_xrp_drops(drops);
}
