//! Run-time tests (Rust dialect: arithmetic is checked at run time, so no proofs here).
//! Vectors follow `crates/xrpl-tx-engine/src/fees.rs`'s unit tests and `rippled`'s `TxQ` defaults.

use crate::Admission;
use crate::amm::{after_fee, swap, swap_out};
use crate::fees::{
    admit, escalated_fee_level, escalation_multiplier, fee_for_level, median_fee_level, required_retry_level,
    to_fee_level,
};
use crate::invariants::{
    MAX_DROPS, account_reserve, burn_fee, can_spend, spendable, spendable_balance, total_drops, xrp_conserved,
};

#[test]
fn supply_is_conserved_only_with_the_fee() {
    let before = [1_000_000u64, 2_000_000, 50];
    let after = [999_990u64, 2_000_040];
    assert!(xrp_conserved(&before, &after, 20));
    assert!(!xrp_conserved(&before, &after, 19));
    assert!(!xrp_conserved(&before, &after, 21));
    assert!(!xrp_conserved(&after, &before, 0));
    assert!(matches!(total_drops(&before), Some(3_000_050)));
}

#[test]
fn supply_above_the_cap_is_refused() {
    let over = [MAX_DROPS, 1];
    assert!(matches!(total_drops(&over), None));
    assert!(!xrp_conserved(&over, &over, 0));
    let huge = [u64::MAX, u64::MAX, u64::MAX];
    assert!(matches!(total_drops(&huge), None));
    let cap = [MAX_DROPS];
    assert!(matches!(total_drops(&cap), Some(MAX_DROPS)));
    assert!(xrp_conserved(&cap, &cap, 0));
}

#[test]
fn fee_burn() {
    assert!(matches!(burn_fee(MAX_DROPS, 10), Some(99_999_999_999_999_990)));
    assert!(matches!(burn_fee(5, 6), None));
    assert!(matches!(burn_fee(5, 5), Some(0)));
}

#[test]
fn reserves() {
    assert!(account_reserve(1_000_000, 200_000, 3) == 1_600_000);
    assert!(account_reserve(10_000_000, 2_000_000, 0) == 10_000_000);
    assert!(account_reserve(u64::MAX / 2, u64::MAX / 2, 3) == u64::MAX);
    assert!(spendable(2_000_000, 1_600_000) == 400_000);
    assert!(spendable(1_000_000, 1_600_000) == 0);
    assert!(spendable_balance(2_000_000, 1_000_000, 200_000, 3) == 400_000);
    assert!(can_spend(2_000_000, 1_000_000, 200_000, 3, 399_990, 10));
    assert!(!can_spend(2_000_000, 1_000_000, 200_000, 3, 399_991, 10));
    assert!(!can_spend(0, 1, 0, 0, 0, 0));
    assert!(!can_spend(u64::MAX, u64::MAX, u64::MAX, u32::MAX, u64::MAX, u64::MAX));
}

#[test]
fn fee_levels() {
    assert!(to_fee_level(10, 10) == 256);
    assert!(to_fee_level(12, 10) == 307);
    assert!(to_fee_level(9, 10) == 230);
    assert!(to_fee_level(0, 0) == 256);
    assert!(to_fee_level(u64::MAX, 1) == u64::MAX);
    assert!(to_fee_level(u64::MAX, 0) == u64::MAX);
    assert!(fee_for_level(256, 10) == 10);
    assert!(fee_for_level(128_000, 10) == 5_000);
    assert!(fee_for_level(u64::MAX, u64::MAX) == u64::MAX);
}

#[test]
fn escalation() {
    assert!(escalated_fee_level(128_000, 32, 32) == 256);
    assert!(escalated_fee_level(128_000, 33, 32) == 136_125);
    assert!(escalated_fee_level(128_000, 64, 32) == 512_000);
    assert!(escalated_fee_level(128_000, 1, 0) == u64::MAX);
    assert!(escalated_fee_level(u64::MAX, u32::MAX, 1) == u64::MAX);
    assert!(escalated_fee_level(u64::MAX, 0, 0) == 256);
}

#[test]
fn medians() {
    let none: [u64; 0] = [];
    assert!(median_fee_level(&none) == 0);
    assert!(escalation_multiplier(&none) == 128_000);
    assert!(median_fee_level(&[256]) == 256);
    assert!(median_fee_level(&[256, 1_000]) == 628);
    assert!(median_fee_level(&[1, 2, 400_000, 500_000, 600_000]) == 400_000);
    assert!(median_fee_level(&[u64::MAX, u64::MAX]) == u64::MAX);
    assert!(escalation_multiplier(&[256, 1_000]) == 128_000);
    assert!(escalation_multiplier(&[1, 2, 400_000, 500_000, 600_000]) == 400_000);
}

#[test]
fn queue() {
    assert!(required_retry_level(256) == 320);
    assert!(required_retry_level(u64::MAX) == u64::MAX);
    assert!(matches!(admit(512_000, 512_000, 0, 10, 0), Admission::OpenLedger));
    assert!(matches!(admit(300, 512_000, 9, 10, 400), Admission::Queued));
    assert!(matches!(admit(401, 512_000, 10, 10, 400), Admission::Queued));
    assert!(matches!(admit(400, 512_000, 10, 10, 400), Admission::Rejected));
    assert!(matches!(admit(255, 512_000, 0, 10, 0), Admission::Rejected));
}

#[test]
fn swaps() {
    assert!(after_fee(100_000, 1_000) == 99_000);
    assert!(after_fee(u64::MAX, 0) == u64::MAX);
    // 1000/1000 pool, 100 in, no fee: 1000 * 100 / 1100 = 90.
    assert!(swap_out(1_000, 1_000, 100, 0) == 90);
    // 1% fee: 99 in, 1000 * 99 / 1099 = 90.
    assert!(swap_out(1_000, 1_000, 100, 1_000) == 90);
    assert!(swap_out(1_000_000, 1_000_000, 100_000, 1_000) == 90_081);
    assert!(swap_out(1, u64::MAX, u64::MAX, 0) < u64::MAX);
    assert!(swap_out(u64::MAX, u64::MAX, u64::MAX, 1_000) < u64::MAX);
    assert!(swap_out(5, 7, 0, 500) == 0);
    match swap(1_000, 1_000, 100, 0) {
        Some((x, y)) => {
            assert!(x == 1_100);
            assert!(y == 910);
            assert!((x as u128) * (y as u128) >= 1_000_000);
        }
        None => panic!(),
    }
    assert!(matches!(swap(u64::MAX, 1, 1, 0), None));
}
