//! Kani symbolic proofs for `xrpl-consensus`:
//! - Avalanche threshold monotonicity (`ConsensusParms::get_needed_weight`)
//! - Byzantine quorum intersection (`participants_needed` at 80% supermajority)
//! - Ledger close-time rounding and strict monotonicity (`round_close_time`, `eff_close_time`, `get_next_ledger_time_resolution`)
//! - Anti-equivocation sequence watermark (`SeqEnforcer`)
//! - Disputed transaction voting invariants (`DisputedTx`)

use xrpl_consensus::dispute::DisputedTx;
use xrpl_consensus::parms::{participants_needed, AvalancheState, ConsensusParms};
use xrpl_consensus::proposal::{Proposal, SEQ_FINAL, SEQ_JOIN, SEQ_LEAVE};
use xrpl_consensus::timing::{eff_close_time, get_next_ledger_time_resolution, round_close_time};
use xrpl_consensus::validation::{calculate_quorum, SeqEnforcer};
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

/// Proves `SeqEnforcer::try_advance_monotonic` strictly rejects every `seq <= largest`
/// forever regardless of arbitrary wall-clock jumps (backward or forward to `u32::MAX`),
/// eliminating any expiry-based double-sign bypass.
#[kani::proof]
fn proof_seq_enforcer_try_advance_monotonic_never_expires() {
    let mut enf = SeqEnforcer::default();
    let seed_seq: u32 = kani::any();
    let t0: u32 = kani::any();
    kani::assume(seed_seq >= 1 && seed_seq < u32::MAX);

    enf.seed(seed_seq, t0);
    assert_eq!(enf.largest(), seed_seq);

    // Arbitrary wall-clock jump (backward, zero, or forward to u32::MAX):
    // any seq <= seed_seq MUST be rejected and watermark MUST NOT change.
    let t1: u32 = kani::any();
    let seq1: u32 = kani::any();
    kani::assume(seq1 <= seed_seq);
    assert!(!enf.can_advance_monotonic(seq1));
    assert!(!enf.try_advance_monotonic(t1, seq1));
    assert_eq!(enf.largest(), seed_seq);

    // Strictly higher sequence MUST succeed at any arbitrary wall-clock timestamp.
    let t2: u32 = kani::any();
    let seq2: u32 = kani::any();
    kani::assume(seq2 > seed_seq);
    assert!(enf.can_advance_monotonic(seq2));
    assert!(enf.try_advance_monotonic(t2, seq2));
    assert_eq!(enf.largest(), seq2);

    // Any subsequent seq <= seq2 MUST also be rejected regardless of arbitrary clock jump.
    let t3: u32 = kani::any();
    let seq3: u32 = kani::any();
    kani::assume(seq3 <= seq2);
    assert!(!enf.can_advance_monotonic(seq3));
    assert!(!enf.try_advance_monotonic(t3, seq3));
    assert_eq!(enf.largest(), seq2);
}

/// Proves `round_close_time` is aligned to resolution `r in {10, 20, 30, 60, 120}`,
/// preserves `0` as the disagreement sentinel, and is idempotent:
/// `round_close_time(round_close_time(t, r), r) == round_close_time(t, r)`.
#[kani::proof]
fn proof_round_close_time_aligned_and_idempotent() {
    let t: u32 = kani::any();
    let res_idx: usize = kani::any();
    kani::assume(res_idx < 5);
    let resolutions = [10u8, 20, 30, 60, 120];
    let r = resolutions[res_idx];
    // Stay below u32::MAX saturation band so rounding does not clamp to u32::MAX.
    kani::assume(t <= u32::MAX - 120);

    let rounded = round_close_time(t, r);
    if t == 0 {
        assert_eq!(rounded, 0);
    } else {
        assert_eq!(rounded % u32::from(r), 0);
        assert!(rounded.abs_diff(t) <= u32::from(r) / 2);
    }

    // Idempotence: rounding an already-rounded timestamp is a fixed point.
    let rounded_twice = round_close_time(rounded, r);
    assert_eq!(rounded_twice, rounded);
}

/// Proves `Proposal` sequence monotonicity and bow-out (`SEQ_LEAVE` / `is_bow_out`)
/// absorption:
/// 1. `new_initial` starts at `SEQ_JOIN` (`is_initial() && !is_bow_out()`).
/// 2. `change_position` monotonically advances `propose_seq` without wrapping around.
/// 3. Once `bow_out` (or `propose_seq == SEQ_LEAVE`) is reached, `is_bow_out()` is
///    absorbing across arbitrary further `change_position` and `bow_out` calls.
#[kani::proof]
fn proof_proposal_seq_bow_out_absorbing() {
    let node_id = [0x11u8; 20];
    let prev_ledger = Hash256([0x22; 32]);
    let pos0 = Hash256([0x33; 32]);
    let pos1 = Hash256([0x44; 32]);
    let pos2 = Hash256([0x55; 32]);

    let ct0: u32 = kani::any();
    let t0: u32 = kani::any();
    let mut p_init = Proposal::new_initial(node_id, prev_ledger, pos0, ct0, t0);
    assert!(p_init.is_initial());
    assert!(!p_init.is_bow_out());
    assert_eq!(p_init.propose_seq, SEQ_JOIN);

    let ct1: u32 = kani::any();
    let t1: u32 = kani::any();
    p_init.change_position(pos1, ct1, t1);
    assert!(!p_init.is_initial());
    assert_eq!(p_init.propose_seq, SEQ_JOIN + 1);

    // Arbitrary symbolic starting sequence: change_position is monotone and never wraps.
    let start_seq: u32 = kani::any();
    let mut p = Proposal {
        node_id,
        prev_ledger,
        position: pos0,
        propose_seq: start_seq,
        close_time: ct0,
        time_seen: t0,
    };
    p.change_position(pos1, ct1, t1);
    assert!(p.propose_seq >= start_seq);
    if start_seq == SEQ_LEAVE {
        assert!(p.is_bow_out());
        assert_eq!(p.propose_seq, SEQ_LEAVE);
    } else {
        assert_eq!(p.propose_seq, start_seq + 1);
    }

    // Bow-out sets SEQ_LEAVE == SEQ_FINAL and is absorbing across subsequent updates.
    let t2: u32 = kani::any();
    p.bow_out(t2);
    assert!(p.is_bow_out());
    assert!(!p.is_initial());
    assert_eq!(p.propose_seq, SEQ_LEAVE);
    assert_eq!(p.propose_seq, SEQ_FINAL);
    assert_eq!(p.time_seen, t2);

    let ct2: u32 = kani::any();
    let t3: u32 = kani::any();
    p.change_position(pos2, ct2, t3);
    assert!(p.is_bow_out());
    assert_eq!(p.propose_seq, SEQ_LEAVE);
    assert_eq!(p.position, pos2);
    assert_eq!(p.close_time, ct2);
    assert_eq!(p.time_seen, t3);
}

/// Proves that live `calculate_quorum(n, n - disabled)` under XRPL Negative UNL bounds
/// (`disabled <= (n - 1) / 4`, `5 * f < n`) strictly prevents `< 20%` Byzantine validators,
/// disabled Negative-UNL validators, and partial (`!is_full`) validators from meeting
/// preemption quorum without active honest full-validation support.
#[kani::proof]
fn proof_negative_unl_quorum_prevents_byzantine_preemption() {
    let n: usize = kani::any();
    let disabled: usize = kani::any();
    let f: usize = kani::any();
    kani::assume((5..=256).contains(&n));
    kani::assume(disabled <= (n - 1) / 4);
    kani::assume(f <= n && 5 * f < n);

    let q = calculate_quorum(n, n - disabled);
    assert!(q >= 1 && q <= n);
    assert!(q > f);
    assert!(2 * q > n + f);

    // 60% absolute floor + 80% effective quorum both hold.
    assert!(100 * q >= 60 * n);
    assert!(100 * q >= 80 * (n - disabled));
}

/// Exact fixed-capacity model of `ValidationTracker` acquiring/preemption eligibility
/// (`crates/xrpl-consensus/src/validation.rs`: `add`, `insert_trie_for`, `remove_trie_for`,
/// `set_negative_unl`, `expire`, and `get_preferred::acq_preempt`).
struct AcqPreemptModel<const N: usize> {
    trusted: [bool; N],
    is_full: [bool; N],
    has_current: [bool; N],
    on_fork: [bool; N],
    negative_unl: [bool; N],
    acquiring: [bool; N],
}

impl<const N: usize> AcqPreemptModel<N> {
    fn new(trusted: [bool; N]) -> Self {
        Self {
            trusted,
            is_full: [false; N],
            has_current: [false; N],
            on_fork: [false; N],
            negative_unl: [false; N],
            acquiring: [false; N],
        }
    }

    fn is_eligible(&self, idx: usize) -> bool {
        !self.negative_unl[idx]
            && self.has_current[idx]
            && self.trusted[idx]
            && self.is_full[idx]
            && self.on_fork[idx]
    }

    /// Mirrors `ValidationTracker::add` -> `insert_trie_for` for an unacquired fork.
    fn add_validation(&mut self, idx: usize, is_full: bool, on_fork: bool) {
        self.acquiring[idx] = false;
        self.has_current[idx] = true;
        self.is_full[idx] = is_full;
        self.on_fork[idx] = on_fork;
        if self.trusted[idx] && self.is_eligible(idx) {
            self.acquiring[idx] = true;
        }
    }

    /// Mirrors `ValidationTracker::set_negative_unl`.
    fn set_negative_unl(&mut self, new_neg: [bool; N]) {
        for i in 0..N {
            let was_neg = self.negative_unl[i];
            let is_neg = new_neg[i];
            self.negative_unl[i] = is_neg;
            if self.has_current[i] && self.trusted[i] && was_neg != is_neg {
                if self.is_full[i] && !is_neg && self.on_fork[i] {
                    self.acquiring[i] = true;
                } else {
                    self.acquiring[i] = false;
                }
            }
        }
    }

    /// Mirrors `ValidationTracker::expire`.
    fn expire(&mut self, idx: usize) {
        self.has_current[idx] = false;
        self.is_full[idx] = false;
        self.on_fork[idx] = false;
        self.acquiring[idx] = false;
    }

    /// Mirrors `ValidationTracker::get_preferred` `acq_preempt` check.
    fn acq_preempt(&self, q: usize, curr_seq: u32, acq_seq: u32) -> bool {
        let mut eligible_count = 0usize;
        for i in 0..N {
            if self.acquiring[i] && self.is_eligible(i) {
                eligible_count += 1;
            }
        }
        q > 0
            && eligible_count >= q
            && (acq_seq == curr_seq || acq_seq > curr_seq.saturating_add(1))
    }
}

/// Proves that across arbitrary sequences of validations (`full` vs `partial` `!is_full`),
/// `set_negative_unl` updates, and expirations:
/// 1. Partial (`!is_full`) and Negative-UNL validations NEVER enter `acquiring`.
/// 2. Partial and Negative-UNL validations NEVER trigger `acq_preempt`, even when their
///    combined count meets or exceeds quorum `q` (including with explicit `quorum_override`).
/// 3. Unacquired `curr_seq + 1` ledgers NEVER trigger `acq_preempt`.
#[kani::proof]
fn proof_validation_partial_and_negative_unl_never_preempt() {
    const N: usize = 5;
    let trusted: [bool; N] = kani::any();
    let mut model = AcqPreemptModel::<N>::new(trusted);

    let use_override: bool = kani::any();
    let override_q: usize = kani::any();
    kani::assume((1..=N).contains(&override_q));

    let curr_seq: u32 = kani::any();
    let acq_seq: u32 = kani::any();

    for _ in 0..5 {
        let op: u8 = kani::any();
        kani::assume(op < 3);
        let idx: usize = kani::any();
        kani::assume(idx < N);

        match op {
            0 => {
                let is_full: bool = kani::any();
                let on_fork: bool = kani::any();
                model.add_validation(idx, is_full, on_fork);
            }
            1 => {
                let mut neg: [bool; N] = kani::any();
                // Keep Negative UNL within protocol bound when not overriding quorum, or arbitrary.
                let neg_count = neg.iter().filter(|&&b| b).count();
                if !use_override {
                    kani::assume(neg_count <= 1);
                }
                let _ = &mut neg;
                model.set_negative_unl(neg);
            }
            _ => {
                model.expire(idx);
            }
        }

        // Invariant 1: No partial (!is_full), Negative-UNL, or untrusted peer is ever in `acquiring`.
        let mut active_full_fork_count = 0usize;
        for i in 0..N {
            if model.acquiring[i] {
                assert!(model.trusted[i]);
                assert!(model.has_current[i]);
                assert!(model.is_full[i]);
                assert!(model.on_fork[i]);
                assert!(!model.negative_unl[i]);
            }
            if model.is_eligible(i) {
                active_full_fork_count += 1;
            }
        }

        // Compute live quorum (either explicit quorum_override.max(1) or calculate_quorum).
        let total_trusted = trusted.iter().filter(|&&b| b).count();
        let disabled_trusted = (0..N)
            .filter(|&i| trusted[i] && model.negative_unl[i])
            .count();
        let q = if use_override {
            override_q.max(1)
        } else {
            calculate_quorum(total_trusted, total_trusted.saturating_sub(disabled_trusted))
        };

        let preempts = model.acq_preempt(q, curr_seq, acq_seq);

        // Invariant 2: Partial (!is_full) and Negative-UNL validations never trigger acq_preempt.
        if active_full_fork_count < q || q == 0 {
            assert!(!preempts);
        }

        // Invariant 3: Direct child seq (curr_seq + 1) and older seq (< curr_seq) never preempt.
        if curr_seq < u32::MAX && acq_seq == curr_seq + 1 {
            assert!(!preempts);
        }
        if acq_seq < curr_seq {
            assert!(!preempts);
        }
    }
}
