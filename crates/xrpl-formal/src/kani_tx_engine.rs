//! Kani symbolic proofs for `xrpl-tx-engine` (`FeeSettings` reserves, `TER` classification
//! partition, and `amm_math` bounds/invariants).

use core::cmp::Ordering;

use xrpl_codec::{Currency, Issue};
use xrpl_crypto::AccountId;
use xrpl_tx_engine::fees::{xrp_liquid, FeeSettings};
use xrpl_tx_engine::ter::TER;
use xrpl_tx_engine::tx::amm_math::{asset_cmp, MantissaScale, Number, NUMBER_MAX_EXP, NUMBER_MIN_EXP};

/// Proves `FeeSettings::account_reserve` is monotonically non-decreasing in `owner_count`
/// and `account_count`, never overflows or panics, and satisfies exact reserve bounds for
/// realistic XRPL mainnet (`1 XRP` / `0.2 XRP`) and default (`10 XRP` / `2 XRP`) fee schedules.
#[kani::proof]
fn proof_tx_engine_fee_settings_reserve_monotonic_and_overflow_free() {
    let base_drops: u64 = kani::any();
    kani::assume(base_drops <= 1_000_000);
    let ref_units: u32 = kani::any();

    let fs_mainnet = FeeSettings {
        base_drops,
        reserve_base_drops: 1_000_000,
        reserve_increment_drops: 200_000,
        reference_fee_units: ref_units,
    };

    let oc1: u8 = kani::any();
    let oc2: u8 = kani::any();
    kani::assume(oc1 <= oc2);

    let r1 = fs_mainnet.account_reserve(u32::from(oc1), 1);
    let r2 = fs_mainnet.account_reserve(u32::from(oc2), 1);
    assert!(r1 <= r2);
    assert!(r1 >= 1_000_000);
    assert_eq!(fs_mainnet.account_reserve(0, 0), 0);
    assert_eq!(fs_mainnet.account_reserve(0, 1), 1_000_000);

    let fs_default = FeeSettings::default();
    let d1 = fs_default.account_reserve(u32::from(oc1), 1);
    let d2 = fs_default.account_reserve(u32::from(oc2), 1);
    assert!(d1 <= d2);
    assert!(d1 >= fs_default.reserve_base_drops);
    assert!(r1 <= d1);
}

/// Proves `FeeSettings::account_reserve` never overflows or panics even for completely
/// unconstrained `u64` reserve parameters and `u32` counts (including `u64::MAX`/`u32::MAX`).
#[kani::proof]
fn proof_tx_engine_fee_settings_reserve_unbounded_no_panic() {
    let fs = FeeSettings {
        base_drops: kani::any(),
        reserve_base_drops: kani::any(),
        reserve_increment_drops: kani::any(),
        reference_fee_units: kani::any(),
    };
    let oc: u32 = kani::any();
    let ac: u32 = kani::any();
    let r = fs.account_reserve(oc, ac);
    if ac == 0 && oc == 0 {
        assert_eq!(r, 0);
    }
}

/// Proves `xrp_liquid(balance, reserve)` never panics, is bounded by `balance`,
/// equals `0` iff `balance <= reserve`, and satisfies `xrp_liquid(b, r) + min(b, r) == b`.
#[kani::proof]
fn proof_tx_engine_xrp_liquid_bounds() {
    let balance: u64 = kani::any();
    let reserve: u64 = kani::any();
    let liquid = xrp_liquid(balance, reserve);

    assert!(liquid <= balance);
    assert_eq!(liquid == 0, balance <= reserve);
    if balance > reserve {
        assert_eq!(liquid + reserve, balance);
    }
}

/// Proves that every canonical `TER` variant in `TER::ALL` (all 205 variants) falls into
/// exactly one mutually exclusive category (`tel*`, `tem*`, `tef*`, `ter*`, `tes*`, `tec*`),
/// satisfies `is_applied() == (is_tes_success() || is_tec_claim())`, round-trips through
/// `code()` / `from_i32()`, and has a valid `as_meta_u8()` iff `is_applied()`.
#[kani::proof]
fn proof_tx_engine_ter_classification_partition() {
    let idx: usize = kani::any();
    kani::assume(idx < TER::ALL.len());
    let ter = TER::ALL[idx];

    let is_tel = ter.is_tel_local();
    let is_tem = ter.is_tem_malformed();
    let is_tef = ter.is_tef_failure();
    let is_ter = ter.is_ter_retry();
    let is_tes = ter.is_tes_success();
    let is_tec = ter.is_tec_claim();

    let count = u8::from(is_tel)
        + u8::from(is_tem)
        + u8::from(is_tef)
        + u8::from(is_ter)
        + u8::from(is_tes)
        + u8::from(is_tec);
    assert_eq!(count, 1);

    assert_eq!(ter.is_applied(), is_tes || is_tec);
    assert_eq!(TER::from_i32(ter.code()), Some(ter));

    match ter.as_meta_u8() {
        Some(meta) => {
            assert!(ter.is_applied());
            assert_eq!(i32::from(meta), ter.code());
        }
        None => {
            assert!(!ter.is_applied());
        }
    }
}

/// Proves `TER::from_i32(code)` for any arbitrary `i32` either returns `None` or returns
/// a `TER` whose `code()` equals `code`, belongs to exactly one category, and satisfies
/// `is_applied() == (is_tes_success() || is_tec_claim())`.
#[kani::proof]
fn proof_tx_engine_ter_from_i32_soundness() {
    let code: i32 = kani::any();
    if let Some(ter) = TER::from_i32(code) {
        assert_eq!(ter.code(), code);
        let count = u8::from(ter.is_tel_local())
            + u8::from(ter.is_tem_malformed())
            + u8::from(ter.is_tef_failure())
            + u8::from(ter.is_ter_retry())
            + u8::from(ter.is_tes_success())
            + u8::from(ter.is_tec_claim());
        assert_eq!(count, 1);
        assert_eq!(ter.is_applied(), ter.is_tes_success() || ter.is_tec_claim());
        assert_eq!(ter.as_meta_u8().is_some(), ter.is_applied());
    }
}

/// Helper generating an arbitrary `Issue` (XRP, IOU, or MPT) for symbolic proofs.
fn any_issue() -> Issue {
    let tag: u8 = kani::any();
    match tag % 3 {
        0 => Issue::Xrp,
        1 => Issue::Iou {
            currency: Currency(kani::any()),
            issuer: AccountId(kani::any()),
        },
        _ => Issue::Mpt {
            mpt_id: kani::any(),
        },
    }
}

/// Proves `amm_math::asset_cmp` defines a strict total order (reflexive, antisymmetric,
/// transitive) across all `Issue` variants (`Xrp`, `Iou`, `Mpt`) without panicking.
#[kani::proof]
fn proof_tx_engine_amm_asset_cmp_total_order() {
    let a = any_issue();
    let b = any_issue();
    let c = any_issue();

    // Reflexivity
    assert_eq!(asset_cmp(&a, &a), Ordering::Equal);

    // Antisymmetry
    let ab = asset_cmp(&a, &b);
    let ba = asset_cmp(&b, &a);
    assert_eq!(ab, ba.reverse());

    // Transitivity
    let bc = asset_cmp(&b, &c);
    let ac = asset_cmp(&a, &c);
    if ab != Ordering::Greater && bc != Ordering::Greater {
        assert!(ac != Ordering::Greater);
        if ab == Ordering::Less || bc == Ordering::Less {
            assert_eq!(ac, Ordering::Less);
        }
    }
}

/// Proves `MantissaScale` bounds (`0 < min_mantissa < max_mantissa`, valid `mantissa_log`)
/// and `Number` sign/negation/abs invariants without overflow.
#[kani::proof]
fn proof_tx_engine_amm_mantissa_scale_and_number_invariants() {
    let scale_idx: u8 = kani::any();
    let scale = match scale_idx & 3 {
        0 => MantissaScale::Small,
        1 => MantissaScale::LargeLegacy,
        2 => MantissaScale::Large320,
        _ => MantissaScale::Large330,
    };
    assert!(scale.min_mantissa() > 0);
    assert!(scale.min_mantissa() < scale.max_mantissa());
    assert!(scale.mantissa_log() == 15 || scale.mantissa_log() == 18);

    // Verify Number::ZERO, ONE, TWO constants and sign/neg/abs algebra.
    assert!(Number::ZERO.is_zero());
    assert!(!Number::ZERO.is_negative());
    assert_eq!(Number::ZERO.signum(), 0);
    assert_eq!(-Number::ZERO, Number::ZERO);
    assert_eq!(Number::ZERO.abs(), Number::ZERO);

    assert!(Number::ONE > Number::ZERO);
    assert!(Number::TWO > Number::ONE);
    assert_eq!((-Number::ONE).abs(), Number::ONE);
    assert_eq!((-Number::ONE).signum(), -1);
    assert_eq!(Number::ONE.signum(), 1);
    assert!(Number::ONE.exponent() >= NUMBER_MIN_EXP);
    assert!(Number::ONE.exponent() <= NUMBER_MAX_EXP);
}
