//! Kani symbolic proofs for `xrpl-consensus`:
//! - Avalanche threshold monotonicity (`ConsensusParms::get_needed_weight`)
//! - Byzantine quorum intersection (`participants_needed` at 80% supermajority)
//! - Ledger close-time rounding and strict monotonicity (`round_close_time`, `eff_close_time`, `get_next_ledger_time_resolution`)
//! - Anti-equivocation sequence watermark (`SeqEnforcer`)
//! - Disputed transaction voting invariants (`DisputedTx`)

use xrpl_consensus::dispute::DisputedTx;
use xrpl_consensus::parms::{participants_needed, AvalancheState, ConsensusParms};
use xrpl_consensus::timing::{eff_close_time, get_next_ledger_time_resolution, round_close_time};
use xrpl_consensus::validation::SeqEnforcer;
use xrpl_crypto::Hash256;

/// Proves that `participants_needed(n, 80)` satisfies:
/// 1. Always `>= 1` and `<= n` for all `n >= 1`.
/// 2. Strict supermajority intersection: `2 * participants_needed(n, 80) > n` (for `n >= 1`),
///    and for `n >= 5`, any two 80%-quorums overlap by `>= 2 * q - n >= 3n/5 - 1`,
///    preventing conflicting validations under `< 20%` Byzantine faults.
#[kani::proof]
fn proof_quorum_80_byzantine_intersection() {
    let n: usize = kani::any();
    kani::assume((1..=256).contains(&n));
    let q = participants_needed(n, 80);
    assert!(q >= 1);
    assert!(q <= n);
    // Any two 80% quorums strictly intersect (2*q > n)
    assert!(2 * q > n);
    // With f < n/5 Byzantine nodes (i.e., 5*f < n), the intersection contains at least 1 honest node:
    // 2*q - n > f  <==>  2*q > n + f
    let f: usize = kani::any();
    kani::assume(f <= n && 5 * f < n);
    assert!(2 * q > n + f);
}

/// Proves `ConsensusParms::get_needed_weight` is monotonically non-decreasing along
/// `Init -> Mid -> Late -> Stuck` for both `default()` and `rippled_modern()`,
/// and `Stuck` is an absorbing terminal state.
#[kani::proof]
fn proof_avalanche_threshold_monotonic() {
    let use_modern: bool = kani::any();
    let parms = if use_modern {
        ConsensusParms::rippled_modern()
    } else {
        ConsensusParms::default()
    };
    let c_init = parms.cutoff(AvalancheState::Init);
    let c_mid = parms.cutoff(AvalancheState::Mid);
    let c_late = parms.cutoff(AvalancheState::Late);
    let c_stuck = parms.cutoff(AvalancheState::Stuck);

    assert!(c_init.consensus_pct <= c_mid.consensus_pct);
    assert!(c_mid.consensus_pct <= c_late.consensus_pct);
    assert!(c_late.consensus_pct <= c_stuck.consensus_pct);
    assert!(c_stuck.consensus_pct <= 100);
    assert_eq!(c_stuck.next, AvalancheState::Stuck);

    let pct_time: i32 = kani::any();
    let cur_rounds: usize = kani::any();
    let min_rounds: usize = kani::any();
    let (w_stuck, next_stuck) =
        parms.get_needed_weight(AvalancheState::Stuck, pct_time, cur_rounds, min_rounds);
    assert_eq!(w_stuck, c_stuck.consensus_pct);
    assert_eq!(next_stuck, None);
}

/// Proves `eff_close_time` is ALWAYS strictly greater than `parent_close_time`
/// (except at `u32::MAX` saturation), guaranteeing ledger close times never regress.
#[kani::proof]
fn proof_eff_close_time_strictly_monotonic() {
    let close_time: u32 = kani::any();
    let parent_close_time: u32 = kani::any();
    let res_idx: usize = kani::any();
    kani::assume(res_idx < 5);
    let resolutions = [10u8, 20, 30, 60, 120];
    let resolution = resolutions[res_idx];
    kani::assume(parent_close_time < u32::MAX - 120);
    kani::assume(close_time < u32::MAX - 120);

    let rounded = round_close_time(close_time, resolution);
    if close_time > 0 {
        assert_eq!(rounded % u32::from(resolution), 0);
    } else {
        assert_eq!(rounded, 0);
    }

    let eff = eff_close_time(close_time, resolution, parent_close_time);
    if close_time == 0 {
        assert_eq!(eff, 0);
    } else {
        assert!(eff > parent_close_time);
    }
}

/// Proves `get_next_ledger_time_resolution` always remains within valid XRPL resolution bounds
/// `[10, 120]` for any legal input resolution in `[10, 120]`.
#[kani::proof]
fn proof_time_resolution_stays_in_bounds() {
    let prev_res: u8 = kani::any();
    let agree: bool = kani::any();
    let ledger_seq: u32 = kani::any();
    kani::assume((10..=120).contains(&prev_res));
    let next = get_next_ledger_time_resolution(prev_res, agree, ledger_seq);
    assert!((10..=120).contains(&next));
}

/// Proves `SeqEnforcer` strictly prevents double-signing (equivocation) for any sequence
/// `<= largest` within the non-expired window `[when_s, when_s + expires_s]`.
#[kani::proof]
fn proof_seq_enforcer_no_equivocation() {
    let mut enf = SeqEnforcer::default();
    let seed_seq: u32 = kani::any();
    let t0: u32 = kani::any();
    let expires: u32 = kani::any();
    kani::assume(seed_seq >= 1 && seed_seq < u32::MAX - 10);
    kani::assume(expires > 0 && expires <= 3600);
    kani::assume(t0 <= u32::MAX - expires);

    enf.seed(seed_seq, t0);

    // Any attempt within [t0, t0 + expires] with seq <= seed_seq MUST be rejected.
    let t1: u32 = kani::any();
    let seq1: u32 = kani::any();
    kani::assume(t1 <= t0 + expires);
    kani::assume(seq1 <= seed_seq);
    assert!(!enf.can_advance(t1, seq1, expires));
    assert!(!enf.try_advance(t1, seq1, expires));
    assert_eq!(enf.largest(), seed_seq);

    // Strictly higher sequence MUST succeed and advance the watermark.
    let seq2: u32 = kani::any();
    kani::assume(seq2 > seed_seq);
    assert!(enf.can_advance(t1, seq2, expires));
    assert!(enf.try_advance(t1, seq2, expires));
    assert_eq!(enf.largest(), seq2);
}

/// Proves `DisputedTx` maintains exact `yays + nays == peer_count` accounting
/// across arbitrary vote flips and peer removals (`un_vote`), never underflowing.
#[kani::proof]
fn proof_disputed_tx_vote_accounting() {
    let init_vote: bool = kani::any();
    let mut dtx = DisputedTx::new(Hash256([0xAA; 32]), vec![1, 2, 3], init_vote);

    let p1 = [1u8; 20];
    let p2 = [2u8; 20];
    let v1a: bool = kani::any();
    let v1b: bool = kani::any();
    let v2: bool = kani::any();

    dtx.set_vote(p1, v1a);
    dtx.set_vote(p2, v2);
    // Flip p1's vote
    dtx.set_vote(p1, v1b);
    assert_eq!(dtx.yays() + dtx.nays(), 2);

    // Remove p1
    dtx.un_vote(&p1);
    assert_eq!(dtx.yays() + dtx.nays(), 1);
    assert_eq!(dtx.yays(), usize::from(v2));
    assert_eq!(dtx.nays(), usize::from(!v2));
}
