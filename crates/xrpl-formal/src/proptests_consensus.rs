//! Property-based tests for live `xrpl-consensus::LedgerTrie` and `DisputedTx`.

use std::collections::BTreeMap;

use proptest::prelude::*;
use xrpl_consensus::dispute::DisputedTx;
use xrpl_consensus::parms::{AvalancheState, ConsensusParms};
use xrpl_consensus::trie::{LedgerHistory, LedgerTrie};
use xrpl_consensus::validation::SeqEnforcer;
use xrpl_crypto::Hash256;

#[derive(Debug, Clone)]
enum TrieOp {
    Insert { node_idx: usize, count: u32 },
    Remove { node_idx: usize, count: u32 },
}

#[derive(Debug, Clone)]
enum DisputeOp {
    SetVote { peer_idx: u8, vote: bool },
    UnVote { peer_idx: u8 },
    UpdateVote { percent_time: i32, proposing: bool },
}

fn build_fork_tree(
    parent_choices: &[usize],
    hash_salts: &[u8],
) -> (Vec<usize>, Vec<Vec<usize>>, Vec<u32>, Vec<Hash256>, Vec<LedgerHistory>) {
    let n = parent_choices.len() + 1; // index 0 is genesis
    let mut parents = vec![0usize; n];
    let mut children = vec![Vec::new(); n];
    let mut seqs = vec![0u32; n];
    let mut hashes = vec![Hash256::ZERO; n];
    let mut histories = Vec::with_capacity(n);
    histories.push(LedgerHistory::genesis());

    for i in 1..n {
        let p = parent_choices[i - 1] % i;
        parents[i] = p;
        children[p].push(i);
        seqs[i] = seqs[p] + 1;

        let mut raw = [0u8; 32];
        // Random leading byte for arbitrary lexicographic tie-breaking, plus unique node index.
        raw[0] = hash_salts[i - 1];
        raw[31] = i as u8;
        let h = Hash256(raw);
        hashes[i] = h;

        // Build full ancestor map from genesis to i.
        let mut ancestors = BTreeMap::new();
        let mut cur = i;
        loop {
            ancestors.insert(seqs[cur], hashes[cur]);
            if cur == 0 {
                break;
            }
            cur = parents[cur];
        }
        histories.push(LedgerHistory::new(seqs[i], h, ancestors));
    }

    (parents, children, seqs, hashes, histories)
}

fn reference_preferred(
    parents: &[usize],
    children: &[Vec<usize>],
    seqs: &[u32],
    hashes: &[Hash256],
    tip_support: &[u32],
    largest_issued: u32,
) -> Option<usize> {
    let total: u32 = tip_support.iter().copied().sum();
    if total == 0 {
        return None;
    }

    let n = parents.len();
    let mut branch_support = tip_support.to_vec();
    for u in (1..n).rev() {
        branch_support[parents[u]] += branch_support[u];
    }

    let mut seq_support: BTreeMap<u32, u32> = BTreeMap::new();
    for (u, &sup) in tip_support.iter().enumerate() {
        if sup > 0 {
            *seq_support.entry(seqs[u]).or_insert(0) += sup;
        }
    }

    let mut curr = 0usize;
    let mut uncommitted = 0u32;
    let mut seq_iter = seq_support.iter().peekable();

    loop {
        let cutoff = seqs[curr].saturating_add(1).max(largest_issued);
        while let Some(&(&s, &sup)) = seq_iter.peek() {
            if s < cutoff {
                uncommitted = uncommitted.saturating_add(sup);
                seq_iter.next();
            } else {
                break;
            }
        }

        let mut active: Vec<usize> = children[curr]
            .iter()
            .copied()
            .filter(|&c| branch_support[c] > 0)
            .collect();
        if active.is_empty() {
            break;
        }

        let (best, margin) = if active.len() == 1 {
            let b = active[0];
            (b, branch_support[b])
        } else {
            active.sort_by(|&a, &b| {
                (branch_support[b], hashes[b]).cmp(&(branch_support[a], hashes[a]))
            });
            let first = active[0];
            let second = active[1];
            let mut m = branch_support[first] - branch_support[second];
            if hashes[first] > hashes[second] {
                m = m.saturating_add(1);
            }
            (first, m)
        };

        if margin > uncommitted || uncommitted == 0 {
            curr = best;
        } else {
            break;
        }
    }

    Some(curr)
}

fn trie_op_strategy() -> impl Strategy<Value = TrieOp> {
    prop_oneof![
        3 => (0usize..32usize, 0u32..=5u32)
            .prop_map(|(node_idx, count)| TrieOp::Insert { node_idx, count }),
        2 => (0usize..32usize, 0u32..=5u32)
            .prop_map(|(node_idx, count)| TrieOp::Remove { node_idx, count }),
    ]
}

fn dispute_op_strategy() -> impl Strategy<Value = DisputeOp> {
    prop_oneof![
        4 => (0u8..12u8, any::<bool>())
            .prop_map(|(peer_idx, vote)| DisputeOp::SetVote { peer_idx, vote }),
        2 => (0u8..12u8).prop_map(|peer_idx| DisputeOp::UnVote { peer_idx }),
        3 => (-50i32..=350i32, any::<bool>())
            .prop_map(|(percent_time, proposing)| DisputeOp::UpdateVote {
                percent_time,
                proposing,
            }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Generates arbitrary random fork trees + validation insert/remove sequences on live
    /// `xrpl_consensus::LedgerTrie`, verifying:
    /// 1. `tip_support`, `branch_support`, and `total_support` match the uncompressed tree model.
    /// 2. `get_preferred(largest_issued)` matches the exact reference preferred-branch walk.
    /// 3. At every fork along the preferred path, the chosen branch has maximum branch support
    ///    and breaks ties deterministically by largest `Hash256` at the fork point.
    /// 4. Preferred branch selection is independent of validation insertion order.
    #[test]
    fn prop_ledger_trie_preferred_branch_maximality_and_tiebreak(
        tree_size in 2usize..=16usize,
        parent_choices in prop::collection::vec(0usize..64usize, 16),
        hash_salts in prop::collection::vec(any::<u8>(), 16),
        ops in prop::collection::vec(trie_op_strategy(), 1..=48),
        largest_issued_queries in prop::collection::vec(0u32..=12u32, 1..=6),
    ) {
        let (parents, children, seqs, hashes, histories) =
            build_fork_tree(&parent_choices[..tree_size], &hash_salts[..tree_size]);
        let n = parents.len(); // tree_size + 1 (includes genesis 0)

        let mut trie = LedgerTrie::new();
        let mut ref_tip = vec![0u32; n];

        for op in ops {
            match op {
                TrieOp::Insert { node_idx, count } => {
                    // Only insert non-genesis ledgers (1..n), matching real XRPL validations.
                    let u = 1 + (node_idx % (n - 1));
                    trie.insert(&histories[u], count);
                    ref_tip[u] += count;
                }
                TrieOp::Remove { node_idx, count } => {
                    let u = 1 + (node_idx % (n - 1));
                    let removed = trie.remove(&histories[u], count);
                    let expected_removed = count > 0 && ref_tip[u] > 0;
                    prop_assert_eq!(removed, expected_removed);
                    if expected_removed {
                        ref_tip[u] = ref_tip[u].saturating_sub(count);
                    }
                }
            }

            // Compute reference branch support bottom-up.
            let mut ref_branch = ref_tip.clone();
            for u in (1..n).rev() {
                ref_branch[parents[u]] += ref_branch[u];
            }
            let total: u32 = ref_tip.iter().copied().sum();
            prop_assert_eq!(trie.total_support(), total);
            prop_assert_eq!(trie.is_empty(), total == 0);

            for u in 1..n {
                prop_assert_eq!(trie.tip_support(&histories[u]), ref_tip[u]);
                prop_assert_eq!(trie.branch_support(&histories[u]), ref_branch[u]);
            }

            // Verify preferred branch against reference model + maximality & tie-break invariants.
            for &largest_issued in &largest_issued_queries {
                let got = trie.get_preferred(largest_issued);
                let expected = reference_preferred(
                    &parents,
                    &children,
                    &seqs,
                    &hashes,
                    &ref_tip,
                    largest_issued,
                );
                match (got, expected) {
                    (None, None) => {}
                    (Some(tip), Some(exp_u)) => {
                        prop_assert_eq!(tip.id, hashes[exp_u]);
                        prop_assert_eq!(tip.seq, seqs[exp_u]);

                        // Walk from preferred node up to genesis: at every fork, the chosen child
                        // MUST have maximum branch support among siblings and strictly larger
                        // Hash256 than any tied sibling.
                        let mut cur = exp_u;
                        while cur != 0 {
                            let p = parents[cur];
                            for &sib in &children[p] {
                                if sib != cur && ref_branch[sib] > 0 {
                                    prop_assert!(ref_branch[cur] >= ref_branch[sib]);
                                    if ref_branch[cur] == ref_branch[sib] {
                                        prop_assert!(hashes[cur] > hashes[sib]);
                                    }
                                }
                            }
                            cur = p;
                        }
                    }
                    (g, e) => prop_assert!(false, "preferred mismatch: got {:?}, expected {:?}", g, e),
                }
            }
        }

        // Insertion-order independence: rebuilding the trie in reverse node order must yield
        // the exact same preferred tip for every largest_issued query.
        let mut rev_trie = LedgerTrie::new();
        for u in (1..n).rev() {
            if ref_tip[u] > 0 {
                rev_trie.insert(&histories[u], ref_tip[u]);
            }
        }
        for &largest_issued in &largest_issued_queries {
            let a = trie.get_preferred(largest_issued).map(|t| (t.seq, t.id));
            let b = rev_trie.get_preferred(largest_issued).map(|t| (t.seq, t.id));
            prop_assert_eq!(a, b);
        }
    }

    /// Generates arbitrary sequences of `set_vote`, `un_vote`, and `update_vote` on live
    /// `xrpl_consensus::DisputedTx`, asserting:
    /// 1. `yays()` and `nays()` ALWAYS match a reference `BTreeMap<[u8; 20], bool>`.
    /// 2. `set_vote` returns `true` iff the peer is newly inserted or flipped its vote.
    /// 3. `avalanche_state()` NEVER regresses (`Init <= Mid <= Late <= Stuck`).
    /// 4. Unanimous short-circuit never flips `our_vote` or advances `avalanche_state`.
    /// 5. When proposing and not short-circuited, `our_vote()` equals `weight > required_pct`.
    #[test]
    fn prop_disputed_tx_randomized_votes_match_reference_map(
        init_vote in any::<bool>(),
        use_modern in any::<bool>(),
        ops in prop::collection::vec(dispute_op_strategy(), 1..=80),
    ) {
        let parms = if use_modern {
            ConsensusParms::rippled_modern()
        } else {
            ConsensusParms::default()
        };
        let mut dtx = DisputedTx::new(Hash256([0xDD; 32]), vec![0x01, 0x02], init_vote);
        let mut ref_votes: BTreeMap<[u8; 20], bool> = BTreeMap::new();
        let mut shadow_av_counter: usize = 0;

        for op in ops {
            match op {
                DisputeOp::SetVote { peer_idx, vote } => {
                    let peer = [peer_idx; 20];
                    let changed = dtx.set_vote(peer, vote);
                    let prev = ref_votes.insert(peer, vote);
                    let expected_changed = prev != Some(vote);
                    prop_assert_eq!(changed, expected_changed);
                }
                DisputeOp::UnVote { peer_idx } => {
                    let peer = [peer_idx; 20];
                    dtx.un_vote(&peer);
                    ref_votes.remove(&peer);
                }
                DisputeOp::UpdateVote {
                    percent_time,
                    proposing,
                } => {
                    let prev_vote = dtx.our_vote();
                    let prev_state = dtx.avalanche_state();
                    let yays = dtx.yays();
                    let nays = dtx.nays();
                    let short_circuit = (prev_vote && nays == 0) || (!prev_vote && yays == 0);

                    let expected_vote = if short_circuit {
                        prev_vote
                    } else {
                        shadow_av_counter += 1;
                        let (req_pct, next_state) = parms.get_needed_weight(
                            prev_state,
                            percent_time,
                            shadow_av_counter,
                            parms.av_min_rounds,
                        );
                        if next_state.is_some() {
                            shadow_av_counter = 0;
                        }
                        if proposing {
                            let weight = ((yays * 100) + if prev_vote { 100 } else { 0 })
                                / (nays + yays + 1);
                            weight > req_pct
                        } else {
                            yays > nays
                        }
                    };

                    let flipped = dtx.update_vote(percent_time, proposing, &parms);

                    // Avalanche state must never regress.
                    prop_assert!(dtx.avalanche_state() >= prev_state);
                    prop_assert!(dtx.avalanche_state() <= AvalancheState::Stuck);
                    if short_circuit {
                        prop_assert!(!flipped);
                        prop_assert_eq!(dtx.avalanche_state(), prev_state);
                    }
                    prop_assert_eq!(dtx.our_vote(), expected_vote);
                    prop_assert_eq!(flipped, expected_vote != prev_vote);
                }
            }

            let expected_yays = ref_votes.values().filter(|&&v| v).count();
            let expected_nays = ref_votes.values().filter(|&&v| !v).count();
            prop_assert_eq!(dtx.yays(), expected_yays);
            prop_assert_eq!(dtx.nays(), expected_nays);
            prop_assert_eq!(dtx.yays() + dtx.nays(), ref_votes.len());
        }
    }

    /// Stateful property test for `SeqEnforcer::try_advance_monotonic` and `SeqEnforcer::try_advance`
    /// across randomized sequences and arbitrary wall-clock jumps (backward, small forward, and
    /// large jumps exceeding `expires_s` up to `u32::MAX`).
    ///
    /// Verifies:
    /// 1. `try_advance_monotonic` NEVER regresses `largest()`, NEVER resets on expiry/clock jumps,
    ///    and accepts `seq` iff `seq > largest` (strictly increasing accepted sequence set).
    /// 2. `try_advance` matches the exact expiry-window reference model: strictly rejects every
    ///    `seq <= largest` while `now_s <= when_s.saturating_add(expires_s)`, and resets only when
    ///    `initialized && now_s > when_s.saturating_add(expires_s)`.
    /// 3. `can_advance_monotonic` and `can_advance` are exact side-effect-free predictors of
    ///    `try_advance_monotonic` and `try_advance`.
    #[test]
    fn prop_seq_enforcer_monotonic_never_regresses_across_clock_jumps(
        expires_s in prop_oneof![Just(1u32), Just(60u32), Just(300u32), 1u32..=3600u32],
        ops in prop::collection::vec(
            (
                0u8..=4u8,
                prop_oneof![
                    Just(0u32),
                    Just(u32::MAX),
                    0u32..=10_000u32,
                    any::<u32>(),
                ],
                prop_oneof![
                    Just(0u32),
                    Just(1u32),
                    1u32..=64u32,
                    any::<u32>(),
                ],
            ),
            1..=100,
        ),
    ) {
        let mut mono = SeqEnforcer::default();
        let mut expiring = SeqEnforcer::default();

        // Reference state for `mono`
        let mut ref_mono_largest: u32 = 0;
        let mut accepted_mono: Vec<u32> = Vec::new();

        // Reference state for `expiring`
        let mut ref_exp_largest: u32 = 0;
        let mut ref_exp_when: u32 = 0;
        let mut ref_exp_init = false;

        for (op_kind, now_s, seq) in ops {
            let prev_mono_largest = mono.largest();

            if op_kind == 0 {
                // Seed both enforcers.
                mono.seed(seq, now_s);
                if seq > ref_mono_largest {
                    ref_mono_largest = seq;
                }
                prop_assert_eq!(mono.largest(), ref_mono_largest);
                prop_assert!(mono.largest() >= prev_mono_largest);

                expiring.seed(seq, now_s);
                if seq > ref_exp_largest {
                    ref_exp_largest = seq;
                    ref_exp_when = now_s;
                    ref_exp_init = true;
                }
                prop_assert_eq!(expiring.largest(), ref_exp_largest);
            } else {
                // 1. Monotonic enforcer: immune to all wall-clock jumps.
                let expected_mono = seq > ref_mono_largest;
                prop_assert_eq!(mono.can_advance_monotonic(seq), expected_mono);
                let got_mono = mono.try_advance_monotonic(now_s, seq);
                prop_assert_eq!(got_mono, expected_mono);
                if got_mono {
                    if let Some(&last) = accepted_mono.last() {
                        prop_assert!(seq > last);
                    }
                    accepted_mono.push(seq);
                    ref_mono_largest = seq;
                }
                prop_assert_eq!(mono.largest(), ref_mono_largest);
                prop_assert!(mono.largest() >= prev_mono_largest);

                // 2. Expiring enforcer: exact match with expiry-window reference model.
                let expired = ref_exp_init && now_s > ref_exp_when.saturating_add(expires_s);
                let effective_largest = if expired { 0 } else { ref_exp_largest };
                let expected_exp = seq > effective_largest;

                prop_assert_eq!(expiring.can_advance(now_s, seq, expires_s), expected_exp);
                let got_exp = expiring.try_advance(now_s, seq, expires_s);
                prop_assert_eq!(got_exp, expected_exp);

                if expired {
                    ref_exp_largest = 0;
                }
                if !expired && seq <= ref_exp_largest {
                    prop_assert!(!got_exp);
                }
                if got_exp {
                    ref_exp_largest = seq;
                    ref_exp_when = now_s;
                    ref_exp_init = true;
                }
                prop_assert_eq!(expiring.largest(), ref_exp_largest);
            }
        }
    }
}
