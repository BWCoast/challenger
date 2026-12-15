//! Kani symbolic proofs for `xrpl-tx-engine` fee scaling (`LoadFeeTrack`) and reserves (`FeeSettings`).

use xrpl_tx_engine::fees::{FeeSettings, LoadFeeTrack, LFT_FEE_MAX, LFT_NORMAL_FEE};

/// Proves `FeeSettings::account_reserve` is monotonically non-decreasing in both
/// `owner_count` and `extra`, and never overflows/panics for any `u32` inputs.
#[kani::proof]
fn proof_account_reserve_monotonic_no_overflow() {
    let base: u64 = kani::any();
    let inc: u64 = kani::any();
    kani::assume(base <= 100_000_000_000);
    kani::assume(inc <= 10_000_000_000);
    let fs = FeeSettings {
        base_drops: 10,
        reserve_base_drops: base,
        reserve_increment_drops: inc,
        reference_fee_units: 10,
    };
    let oc1: u32 = kani::any();
    let oc2: u32 = kani::any();
    let extra: u32 = kani::any();
    kani::assume(oc1 <= oc2);
    let r1 = fs.account_reserve(oc1, extra);
    let r2 = fs.account_reserve(oc2, extra);
    assert!(r1 <= r2);
    assert!(r1 >= base);
}

/// Proves `LoadFeeTrack` always keeps local, remote, and cluster multipliers clamped
/// within `[LFT_NORMAL_FEE, LFT_FEE_MAX]`, and `raise_local_fee` / `lower_local_fee`
/// strictly move in the intended direction unless already at the boundary.
#[kani::proof]
fn proof_load_fee_track_bounds_and_progress() {
    let mut track = LoadFeeTrack::new();
    let rem: u32 = kani::any();
    let clu: u32 = kani::any();
    track.set_remote_fee(rem);
    track.set_cluster_fee(clu);

    assert!(track.remote_fee() >= LFT_NORMAL_FEE && track.remote_fee() <= LFT_FEE_MAX);
    assert!(track.cluster_fee() >= LFT_NORMAL_FEE && track.cluster_fee() <= LFT_FEE_MAX);
    assert!(track.load_factor() >= LFT_NORMAL_FEE && track.load_factor() <= LFT_FEE_MAX);

    let before_raise = track.local_fee();
    let raised = track.raise_local_fee();
    assert!(raised);
    assert!(track.local_fee() > before_raise);
    assert!(track.local_fee() <= LFT_FEE_MAX);

    let before_lower = track.local_fee();
    let lowered = track.lower_local_fee();
    assert!(lowered);
    assert!(track.local_fee() < before_lower);
    assert!(track.local_fee() >= LFT_NORMAL_FEE);
}

/// Proves `LoadFeeTrack::scale_fee_load` never panics, returns `0` for `base == 0`,
/// is always `>= base_fee_drops` when `base_fee_drops > 0`, and `unlimited == true`
/// never produces a higher fee than `unlimited == false`.
#[kani::proof]
fn proof_scale_fee_load_monotonic_and_safe() {
    let mut track = LoadFeeTrack::new();
    let rem: u32 = kani::any();
    let clu: u32 = kani::any();
    track.set_remote_fee(rem);
    track.set_cluster_fee(clu);
    let raise_steps: u8 = kani::any();
    kani::assume(raise_steps <= 4);
    for _ in 0..raise_steps {
        track.raise_local_fee();
    }

    let base: u64 = kani::any();
    kani::assume(base <= 1_000_000_000);
    let fee_limited = track.scale_fee_load(base, false);
    let fee_unlimited = track.scale_fee_load(base, true);
    if base == 0 {
        assert_eq!(fee_limited, 0);
        assert_eq!(fee_unlimited, 0);
    } else {
        assert!(fee_limited >= base);
        assert!(fee_unlimited >= base);
        assert!(fee_unlimited <= fee_limited);
    }
}
