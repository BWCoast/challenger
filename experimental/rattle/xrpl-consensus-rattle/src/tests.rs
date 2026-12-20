//! Run-time tests (Rust dialect: arithmetic and indices are checked at run time, so no proofs here).
//! Vectors are those of `crates/xrpl-consensus/src/{timing,parms,validation,dispute}.rs`'s own unit tests.

use crate::AvalancheState;
use crate::canonical::{account_key, canonical_less, key_less};
use crate::dispute::{cutoff_pct, cutoff_time_pct, get_needed_weight, new_position, tick};
use crate::quorum::{calculate_quorum, is_quorum_met, quorum, tally};
use crate::timing::{eff_close_time, round_close_time};

#[test]
fn round_close_time_preserves_zero_and_rounds_midpoint_up() {
    assert!(round_close_time(0, 30) == 0);
    assert!(round_close_time(0, 60) == 0);
    assert!(round_close_time(29, 60) == 0);
    assert!(round_close_time(30, 60) == 60);
    assert!(round_close_time(31, 60) == 60);
    assert!(round_close_time(14, 30) == 0);
    assert!(round_close_time(15, 30) == 30);
    assert!(round_close_time(44, 30) == 30);
    assert!(round_close_time(45, 30) == 60);
    assert!(round_close_time(5, 10) == 10);
    assert!(round_close_time(4, 10) == 0);
}

#[test]
fn round_close_time_edges() {
    // A resolution of 0 behaves as 1; results above `u32::MAX` saturate.
    assert!(round_close_time(1234, 0) == 1234);
    assert!(round_close_time(1234, 1) == 1234);
    assert!(round_close_time(4_294_967_295, 10) == 4_294_967_295);
    assert!(round_close_time(4_294_967_295, 7) == 4_294_967_292);
    assert!(round_close_time(round_close_time(777_777, 120), 120) == round_close_time(777_777, 120));
}

#[test]
fn eff_close_time_enforces_monotonicity_and_preserves_zero() {
    assert!(eff_close_time(0, 30, 100) == 0);
    assert!(eff_close_time(10, 30, 0) == 1);
    assert!(eff_close_time(100, 30, 100) == 101);
    assert!(eff_close_time(105, 30, 100) == 120);
    assert!(eff_close_time(95, 30, 100) == 101);
    assert!(eff_close_time(95, 30, 4_294_967_295) == 4_294_967_295);
}

#[test]
fn quorum_is_ceil_of_80_percent() {
    assert!(quorum(0) == 0);
    assert!(quorum(1) == 1);
    assert!(quorum(4) == 4);
    assert!(quorum(5) == 4);
    assert!(quorum(6) == 5);
    assert!(quorum(10) == 8);
    assert!(quorum(35) == 28);
    let mut n = 0;
    while n < 2000 {
        assert!(quorum(n) == (n * 80 + 99) / 100);
        n += 1;
    }
}

#[test]
fn calculate_quorum_matches_rippled() {
    assert!(calculate_quorum(0, 0) == 0);
    assert!(calculate_quorum(5, 5) == 4);
    assert!(calculate_quorum(5, 4) == 4);
    assert!(calculate_quorum(5, 0) == 3);
    assert!(calculate_quorum(1, 0) == 1);
    assert!(calculate_quorum(10, 10) == 8);
    assert!(calculate_quorum(10, 7) == 6);
    let mut n = 1;
    while n < 300 {
        let mut e = 0;
        while e <= n {
            let eff = (e * 80 + 99) / 100;
            let abs_min = (n * 60 + 99) / 100;
            let q = if eff > abs_min { eff } else { abs_min };
            assert!(calculate_quorum(n, e) == if q == 0 { 1 } else { q });
            e += 1;
        }
        n += 1;
    }
}

#[test]
fn tally_ignores_duplicates_and_strangers() {
    let none: [usize; 0] = [];
    assert!(tally(&none, 5) == 0);
    assert!(tally(&[0, 1, 1, 2, 7, 0, 2, 2], 5) == 3);
    assert!(tally(&[4, 4, 4, 4, 4], 5) == 1);
    assert!(tally(&[5, 6, 7], 5) == 0);
    assert!(tally(&[0, 1, 2], 0) == 0);
    // 5 validators: quorum 4.
    assert!(!is_quorum_met(&[0, 1, 2, 2, 2, 9], 5));
    assert!(is_quorum_met(&[3, 0, 1, 2, 2], 5));
    // One validator signing four times is still one vote.
    assert!(!is_quorum_met(&[1, 1, 1, 1], 5));
}

#[test]
fn canonical_key_order() {
    let mut a = [0u8; 20];
    let mut b = [0u8; 20];
    let zero = [0u8; 20];
    a[0] = 0x10;
    b[0] = 0x80;
    a[19] = 7;
    // Unsalted: a < b.
    assert!(key_less(&a, &b));
    assert!(!key_less(&b, &a));
    assert!(!key_less(&a, &a));
    assert!(canonical_less(&a, &b, &zero));
    // A salt with the top bit set flips the order of the first bytes.
    let mut salt = [0u8; 20];
    salt[0] = 0x80;
    salt[19] = 0xFF;
    assert!(canonical_less(&b, &a, &salt));
    assert!(!canonical_less(&a, &b, &salt));
    assert!(!canonical_less(&a, &a, &salt));
    let ka = account_key(&a, &salt);
    let kb = account_key(&b, &salt);
    assert!(ka[0] == 0x90);
    assert!(kb[0] == 0x00);
    assert!(ka[19] == 0xF8);
    assert!(ka[1] == 0);
    assert!(key_less(&kb, &ka));
    // Salting twice gives the account back.
    let back = account_key(&ka, &salt);
    assert!(!key_less(&back, &a) && !key_less(&a, &back));
}

#[test]
fn rippled_modern_avalanche_progression() {
    assert!(cutoff_pct(AvalancheState::Init) == 50);
    assert!(cutoff_pct(AvalancheState::Mid) == 65);
    assert!(cutoff_pct(AvalancheState::Late) == 70);
    assert!(cutoff_pct(AvalancheState::Stuck) == 95);
    assert!(cutoff_time_pct(AvalancheState::Init) == 0);
    assert!(cutoff_time_pct(AvalancheState::Mid) == 50);
    assert!(cutoff_time_pct(AvalancheState::Late) == 85);
    assert!(cutoff_time_pct(AvalancheState::Stuck) == 200);
    // Init stays at 50% if rounds < av_min_rounds.
    assert!(matches!(get_needed_weight(AvalancheState::Init, 100, 1, 2), (50, None)));
    assert!(matches!(get_needed_weight(AvalancheState::Init, 49, 2, 2), (50, None)));
    assert!(matches!(get_needed_weight(AvalancheState::Init, 50, 2, 2), (65, Some(AvalancheState::Mid))));
    assert!(matches!(get_needed_weight(AvalancheState::Mid, 85, 2, 2), (70, Some(AvalancheState::Late))));
    assert!(matches!(get_needed_weight(AvalancheState::Late, 200, 2, 2), (95, Some(AvalancheState::Stuck))));
    assert!(matches!(get_needed_weight(AvalancheState::Stuck, 500, 10, 2), (95, None)));
}

#[test]
fn six_late_rounds_reach_stuck() {
    // av_min_rounds = 2: three stages of two rounds each.
    let mut state = AvalancheState::Init;
    let mut counter = 0;
    let mut required = 0;
    let mut round = 0;
    while round < 6 {
        // `tick` requires a counter that can still be bumped; tests are proved too.
        assert!(counter < 10);
        let (s, c, r) = tick(state, counter, 250, 2);
        assert!(r >= required);
        state = s;
        counter = c;
        required = r;
        round += 1;
    }
    assert!(matches!(state, AvalancheState::Stuck));
    assert!(required == 95);
}

#[test]
fn vote_rule_matches_update_vote() {
    // weight = (yays * 100 + own) / (nays + yays + 1) > required
    assert!(new_position(true, 1, 1, 50));    // 200 / 3 = 66
    assert!(!new_position(true, 1, 1, 70));
    assert!(!new_position(false, 1, 1, 50));  // 100 / 3 = 33
    assert!(new_position(true, 9, 0, 95));    // 100
    assert!(!new_position(false, 0, 9, 50));
    assert!(!new_position(true, 18, 1, 95));  // 1900 / 20 = 95, not above
}
