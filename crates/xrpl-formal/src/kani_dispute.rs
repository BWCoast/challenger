//! Kani symbolic proofs for `xrpl-consensus::DisputedTx` vote tallying and avalanche transitions.
//!
//! Note: `std::collections::BTreeMap` inside `DisputedTx` causes CBMC state explosion in Kani 0.68.0,
//! so these harnesses verify the exact `DisputedTx` vote-tally and avalanche state-machine logic
//! (calling live `ConsensusParms::get_needed_weight` and `ConsensusParms::cutoff`) over bounded
//! peer tables and symbolic vote counts. Full `DisputedTx` + `BTreeMap` randomized state-machine
//! checks live in `proptests_consensus::prop_disputed_tx_randomized_votes_match_reference_map`.

use xrpl_consensus::parms::{AvalancheState, ConsensusParms};

/// Exact mirror of `xrpl_consensus::dispute::DisputedTx` with a fixed-capacity peer slot table
/// instead of `BTreeMap<[u8; 20], bool>` so CBMC verifies symbolically in <5s.
struct DisputedTxModel<const N: usize> {
    our_vote: bool,
    yays: usize,
    nays: usize,
    votes: [Option<bool>; N],
    current_vote_counter: usize,
    avalanche_state: AvalancheState,
    avalanche_counter: usize,
}

impl<const N: usize> DisputedTxModel<N> {
    const fn new(our_vote: bool) -> Self {
        Self {
            our_vote,
            yays: 0,
            nays: 0,
            votes: [None; N],
            current_vote_counter: 0,
            avalanche_state: AvalancheState::Init,
            avalanche_counter: 0,
        }
    }

    /// Mirrors `DisputedTx::set_vote`.
    fn set_vote(&mut self, peer_idx: usize, votes_yes: bool) -> bool {
        match &mut self.votes[peer_idx] {
            None => {
                self.votes[peer_idx] = Some(votes_yes);
                if votes_yes {
                    self.yays += 1;
                } else {
                    self.nays += 1;
                }
                true
            }
            Some(existing) if *existing != votes_yes => {
                if votes_yes {
                    self.nays -= 1;
                    self.yays += 1;
                } else {
                    self.yays -= 1;
                    self.nays += 1;
                }
                *existing = votes_yes;
                true
            }
            Some(_) => false,
        }
    }

    /// Mirrors `DisputedTx::un_vote`.
    fn un_vote(&mut self, peer_idx: usize) {
        if let Some(was_yes) = self.votes[peer_idx].take() {
            if was_yes {
                self.yays -= 1;
            } else {
                self.nays -= 1;
            }
        }
    }

    /// Mirrors `DisputedTx::update_vote`, calling live `ConsensusParms::get_needed_weight`.
    fn update_vote(&mut self, percent_time: i32, proposing: bool, parms: &ConsensusParms) -> bool {
        if self.our_vote && self.nays == 0 {
            return false;
        }
        if !self.our_vote && self.yays == 0 {
            return false;
        }

        self.avalanche_counter += 1;
        let (required_pct, new_state) = parms.get_needed_weight(
            self.avalanche_state,
            percent_time,
            self.avalanche_counter,
            parms.av_min_rounds,
        );
        if let Some(next_state) = new_state {
            self.avalanche_state = next_state;
            self.avalanche_counter = 0;
        }

        let new_position = if proposing {
            let weight = ((self.yays * 100) + if self.our_vote { 100 } else { 0 })
                / (self.nays + self.yays + 1);
            weight > required_pct
        } else {
            self.yays > self.nays
        };

        if new_position == self.our_vote {
            self.current_vote_counter += 1;
            false
        } else {
            self.current_vote_counter = 0;
            self.our_vote = new_position;
            true
        }
    }
}

fn any_avalanche_state() -> AvalancheState {
    let tag: u8 = kani::any();
    kani::assume(tag < 4);
    match tag {
        0 => AvalancheState::Init,
        1 => AvalancheState::Mid,
        2 => AvalancheState::Late,
        _ => AvalancheState::Stuck,
    }
}

/// Proves that across arbitrary sequences of `set_vote` and `un_vote` for distinct peers:
/// 1. `yays + nays <= num_peers` always holds.
/// 2. `yays` and `nays` match the exact shadow vote map at every step.
/// 3. Re-voting the same peer with the same vote returns `false` and never double-counts.
/// 4. `un_vote` cleanly decrements the matching tally (or is a no-op if absent).
#[kani::proof]
fn proof_disputed_tx_vote_tally_no_double_count() {
    const NUM_PEERS: usize = 4;
    let init_vote: bool = kani::any();
    let mut dtx = DisputedTxModel::<NUM_PEERS>::new(init_vote);
    let mut shadow: [Option<bool>; NUM_PEERS] = [None; NUM_PEERS];

    for _ in 0..6 {
        let idx: usize = kani::any();
        kani::assume(idx < NUM_PEERS);
        let is_set: bool = kani::any();

        let prev_yays = dtx.yays;
        let prev_nays = dtx.nays;

        if is_set {
            let vote: bool = kani::any();
            let changed = dtx.set_vote(idx, vote);
            match shadow[idx] {
                None => {
                    assert!(changed);
                    if vote {
                        assert_eq!(dtx.yays, prev_yays + 1);
                        assert_eq!(dtx.nays, prev_nays);
                    } else {
                        assert_eq!(dtx.yays, prev_yays);
                        assert_eq!(dtx.nays, prev_nays + 1);
                    }
                }
                Some(prev) if prev == vote => {
                    // Re-voting the same peer with the same vote MUST NOT double-count.
                    assert!(!changed);
                    assert_eq!(dtx.yays, prev_yays);
                    assert_eq!(dtx.nays, prev_nays);
                }
                Some(_) => {
                    assert!(changed);
                    if vote {
                        assert_eq!(dtx.yays, prev_yays + 1);
                        assert_eq!(dtx.nays, prev_nays - 1);
                    } else {
                        assert_eq!(dtx.yays, prev_yays - 1);
                        assert_eq!(dtx.nays, prev_nays + 1);
                    }
                }
            }
            shadow[idx] = Some(vote);
        } else {
            dtx.un_vote(idx);
            match shadow[idx] {
                None => {
                    assert_eq!(dtx.yays, prev_yays);
                    assert_eq!(dtx.nays, prev_nays);
                }
                Some(true) => {
                    assert_eq!(dtx.yays, prev_yays - 1);
                    assert_eq!(dtx.nays, prev_nays);
                }
                Some(false) => {
                    assert_eq!(dtx.yays, prev_yays);
                    assert_eq!(dtx.nays, prev_nays - 1);
                }
            }
            shadow[idx] = None;
        }

        let mut expected_yays = 0usize;
        let mut expected_nays = 0usize;
        let mut i = 0;
        while i < NUM_PEERS {
            match shadow[i] {
                Some(true) => expected_yays += 1,
                Some(false) => expected_nays += 1,
                None => {}
            }
            i += 1;
        }
        assert_eq!(dtx.yays, expected_yays);
        assert_eq!(dtx.nays, expected_nays);
        assert!(dtx.yays + dtx.nays <= NUM_PEERS);
    }
}

/// Proves that when `our_vote == true && nays == 0` or `our_vote == false && yays == 0`,
/// `update_vote` short-circuits and never flips `our_vote` or advances `avalanche_state`.
#[kani::proof]
fn proof_disputed_tx_unanimous_never_flips() {
    let our_vote: bool = kani::any();
    let supporting_peers: usize = kani::any();
    kani::assume(supporting_peers <= 256);

    let mut dtx = DisputedTxModel::<0>::new(our_vote);
    if our_vote {
        dtx.yays = supporting_peers;
        dtx.nays = 0;
    } else {
        dtx.yays = 0;
        dtx.nays = supporting_peers;
    }
    dtx.avalanche_state = any_avalanche_state();
    dtx.avalanche_counter = kani::any();
    kani::assume(dtx.avalanche_counter <= 100);
    dtx.current_vote_counter = kani::any();
    kani::assume(dtx.current_vote_counter <= 100);

    let use_modern: bool = kani::any();
    let parms = if use_modern {
        ConsensusParms::rippled_modern()
    } else {
        ConsensusParms::default()
    };
    let percent_time: i32 = kani::any();
    let proposing: bool = kani::any();

    let state_before = dtx.avalanche_state;
    let av_counter_before = dtx.avalanche_counter;
    let vote_counter_before = dtx.current_vote_counter;

    let flipped = dtx.update_vote(percent_time, proposing, &parms);
    assert!(!flipped);
    assert_eq!(dtx.our_vote, our_vote);
    assert_eq!(dtx.avalanche_state, state_before);
    assert_eq!(dtx.avalanche_counter, av_counter_before);
    assert_eq!(dtx.current_vote_counter, vote_counter_before);
}

/// Proves that when proposing, `update_vote`:
/// 1. Sets `our_vote` to `true` iff `weight > required_pct` (and `false` iff `weight <= required_pct`),
///    where `weight = (yays * 100 + if prev_vote { 100 } else { 0 }) / (yays + nays + 1)`.
/// 2. Returns `true` iff `our_vote` actually flipped.
/// 3. Never regresses `avalanche_state` across multi-round avalanche transitions (`Init <= Mid <= Late <= Stuck`).
#[kani::proof]
fn proof_disputed_tx_avalanche_flip_requires_threshold() {
    let init_vote: bool = kani::any();
    let yays: usize = kani::any();
    let nays: usize = kani::any();
    kani::assume(yays <= 256 && nays <= 256);

    let mut dtx = DisputedTxModel::<0>::new(init_vote);
    dtx.yays = yays;
    dtx.nays = nays;
    dtx.avalanche_state = any_avalanche_state();
    dtx.avalanche_counter = kani::any();
    kani::assume(dtx.avalanche_counter <= 16);

    let use_modern: bool = kani::any();
    let parms = if use_modern {
        ConsensusParms::rippled_modern()
    } else {
        ConsensusParms::default()
    };

    for _ in 0..2 {
        let prev_vote = dtx.our_vote;
        let prev_state = dtx.avalanche_state;
        let prev_av_counter = dtx.avalanche_counter;
        let prev_vote_counter = dtx.current_vote_counter;
        let percent_time: i32 = kani::any();

        let short_circuit = (prev_vote && dtx.nays == 0) || (!prev_vote && dtx.yays == 0);
        let weight = ((dtx.yays * 100) + if prev_vote { 100 } else { 0 })
            / (dtx.nays + dtx.yays + 1);

        let expected_required_pct = if short_circuit {
            parms.cutoff(prev_state).consensus_pct
        } else {
            let (req_pct, _) = parms.get_needed_weight(
                prev_state,
                percent_time,
                prev_av_counter + 1,
                parms.av_min_rounds,
            );
            req_pct
        };

        let flipped = dtx.update_vote(percent_time, true, &parms);

        // Avalanche state MUST NEVER regress (Init <= Mid <= Late <= Stuck).
        assert!(dtx.avalanche_state >= prev_state);
        assert!(dtx.avalanche_state <= AvalancheState::Stuck);

        // Exact threshold iff condition (holds even under unanimous short-circuit since
        // weight is 100 > required_pct <= 95 when unanimous YES, and 0 <= required_pct >= 50 when NO).
        let expected_vote = weight > expected_required_pct;
        assert_eq!(dtx.our_vote, expected_vote);
        assert_eq!(flipped, expected_vote != prev_vote);

        if short_circuit {
            assert_eq!(dtx.avalanche_state, prev_state);
            assert_eq!(dtx.current_vote_counter, prev_vote_counter);
        } else if flipped {
            assert_eq!(dtx.current_vote_counter, 0);
        } else {
            assert_eq!(dtx.current_vote_counter, prev_vote_counter + 1);
        }
    }
}
