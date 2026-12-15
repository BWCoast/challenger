//! Live multi-validator `xrpl-consensus::Consensus` engine & `ConsensusParms` property-based tests.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use proptest::prelude::*;
use xrpl_codec::{serialize, sf, STObject, TransactionType};
use xrpl_consensus::{
    participants_needed, AvalancheState, CloseLedgerRequest, ConsensusAction, ConsensusConfig,
    ConsensusEngine, ConsensusError, ConsensusParms, ConsensusPhase, LedgerExecutor, PeerProposal,
    Proposal, TxSet,
};
use xrpl_crypto::{AccountId, Hash256, KeyType, NodePrivateKey, NodePublicKey, Seed};
use xrpl_shamap::LedgerHeader;

fn avalanche_state_strategy() -> impl Strategy<Value = AvalancheState> {
    prop_oneof![
        Just(AvalancheState::Init),
        Just(AvalancheState::Mid),
        Just(AvalancheState::Late),
        Just(AvalancheState::Stuck),
    ]
}

fn percent_time_strategy() -> impl Strategy<Value = i32> {
    prop_oneof![
        Just(i32::MIN),
        Just(-100),
        Just(-1),
        Just(0),
        Just(49),
        Just(50),
        Just(84),
        Just(85),
        Just(199),
        Just(200),
        Just(500),
        Just(i32::MAX),
        -500i32..=1_000i32,
        any::<i32>(),
    ]
}

fn bft_validator_keys() -> &'static [(NodePublicKey, NodePrivateKey); 5] {
    static KEYS: OnceLock<[(NodePublicKey, NodePrivateKey); 5]> = OnceLock::new();
    KEYS.get_or_init(|| {
        std::array::from_fn(|i| {
            let seed = Seed::from_passphrase(&format!("bft-proptest-validator-{i}"));
            seed.derive_node_keypair(KeyType::Secp256k1)
                .expect("deterministic validator keypair")
        })
    })
}

fn make_valid_tx(acct: u8, seq: u32) -> Vec<u8> {
    let mut obj = STObject::new();
    obj.set_u16(sf::TRANSACTION_TYPE, TransactionType::AccountSet as u16)
        .expect("set tx type");
    obj.set_account(sf::ACCOUNT, AccountId([acct; 20]))
        .expect("set account");
    obj.set_u32(sf::SEQUENCE, seq).expect("set seq");
    serialize(&obj).expect("serialize valid tx")
}

fn candidate_tx_pool() -> &'static Vec<Vec<u8>> {
    static POOL: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    POOL.get_or_init(|| (1u8..=6u8).map(|i| make_valid_tx(i, 1)).collect())
}

fn byzantine_extra_tx() -> &'static Vec<u8> {
    static TX: OnceLock<Vec<u8>> = OnceLock::new();
    TX.get_or_init(|| make_valid_tx(0xFE, 999))
}

fn make_genesis_header() -> LedgerHeader {
    let mut h = LedgerHeader {
        ledger_seq: 1,
        drops: 100_000_000_000_000_000,
        parent_hash: [0u8; 32],
        tx_hash: [0u8; 32],
        account_hash: [0u8; 32],
        parent_close_time: 0,
        close_time: 1_000,
        close_time_resolution: 10,
        close_flags: 0,
        hash: [0u8; 32],
        validated: true,
        accepted: true,
    };
    h.update_hash();
    h
}

struct DeterministicMockExecutor;

impl LedgerExecutor for DeterministicMockExecutor {
    fn close_ledger(&mut self, req: &CloseLedgerRequest) -> Result<LedgerHeader, ConsensusError> {
        let mut h = LedgerHeader {
            ledger_seq: req.parent_header.ledger_seq + 1,
            drops: req.parent_header.drops,
            parent_hash: req.parent_header.hash,
            tx_hash: req.tx_set.id().0,
            account_hash: [0x22; 32],
            parent_close_time: req.parent_header.close_time,
            close_time: req.close_time,
            close_time_resolution: req.close_time_resolution,
            close_flags: if req.close_time_agreed {
                0
            } else {
                xrpl_shamap::LCF_NO_CONSENSUS_TIME
            },
            hash: [0u8; 32],
            validated: false,
            accepted: true,
        };
        h.update_hash();
        Ok(h)
    }
}

fn build_tx_set_from_mask(mask: u8) -> TxSet {
    let pool = candidate_tx_pool();
    let mut set = TxSet::new();
    for (bit, raw) in pool.iter().enumerate() {
        if (mask & (1u8 << bit)) != 0 {
            set.insert_raw(raw.clone()).expect("insert candidate tx");
        }
    }
    set
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Verifies `ConsensusParms::default()` and `ConsensusParms::rippled_modern()` across all
    /// `AvalancheState`, `percent_time: i32`, and `rounds: usize` satisfy threshold monotonicity,
    /// `Stuck` absorption, valid `min_consensus_pct >= 80`, and `participants_needed` bounds.
    #[test]
    fn prop_consensus_parms_all_cutoffs_monotonic_and_bounded(
        state in avalanche_state_strategy(),
        t1 in percent_time_strategy(),
        t2 in percent_time_strategy(),
        r1 in 0usize..=16usize,
        r2 in 0usize..=16usize,
        min_rounds in 0usize..=8usize,
        participants in 0usize..=128usize,
    ) {
        let (t_lo, t_hi) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };
        let (r_lo, r_hi) = if r1 <= r2 { (r1, r2) } else { (r2, r1) };

        for parms in [ConsensusParms::default(), ConsensusParms::rippled_modern()] {
            // Quorum safety bound: min_consensus_pct must be in [80, 100].
            prop_assert!(parms.min_consensus_pct >= 80);
            prop_assert!(parms.min_consensus_pct <= 100);
            prop_assert_eq!(parms.avalanche_stage_count(), 4);

            // Static cutoff progression must be strictly monotonic in both time and percentage.
            let c_init = parms.cutoff(AvalancheState::Init);
            let c_mid = parms.cutoff(AvalancheState::Mid);
            let c_late = parms.cutoff(AvalancheState::Late);
            let c_stuck = parms.cutoff(AvalancheState::Stuck);

            prop_assert_eq!(c_init.next, AvalancheState::Mid);
            prop_assert_eq!(c_mid.next, AvalancheState::Late);
            prop_assert_eq!(c_late.next, AvalancheState::Stuck);
            prop_assert_eq!(c_stuck.next, AvalancheState::Stuck);

            prop_assert!(c_init.consensus_time_pct < c_mid.consensus_time_pct);
            prop_assert!(c_mid.consensus_time_pct < c_late.consensus_time_pct);
            prop_assert!(c_late.consensus_time_pct < c_stuck.consensus_time_pct);

            prop_assert!(c_init.consensus_pct > 0);
            prop_assert!(c_init.consensus_pct < c_mid.consensus_pct);
            prop_assert!(c_mid.consensus_pct < c_late.consensus_pct);
            prop_assert!(c_late.consensus_pct < c_stuck.consensus_pct);
            prop_assert!(c_stuck.consensus_pct <= 100);

            // Evaluate get_needed_weight on (t_lo, r_lo), (t_hi, r_lo), (t_lo, r_hi).
            let cur = parms.cutoff(state);
            let (w_lo, next_lo) = parms.get_needed_weight(state, t_lo, r_lo, min_rounds);
            let (w_hi_t, next_hi_t) = parms.get_needed_weight(state, t_hi, r_lo, min_rounds);
            let (w_hi_r, next_hi_r) = parms.get_needed_weight(state, t_lo, r_hi, min_rounds);

            // Bounded weight invariant.
            prop_assert!(w_lo >= cur.consensus_pct && w_lo <= 100);
            prop_assert!(w_hi_t >= cur.consensus_pct && w_hi_t <= 100);
            prop_assert!(w_hi_r >= cur.consensus_pct && w_hi_r <= 100);

            // Monotonicity in elapsed percent_time and in rounds.
            prop_assert!(w_lo <= w_hi_t);
            prop_assert!(w_lo <= w_hi_r);
            if let Some(ns) = next_lo {
                prop_assert_eq!(next_hi_t, Some(ns));
                prop_assert_eq!(next_hi_r, Some(ns));
            }

            // Stuck absorption invariant: Stuck never transitions out and stays at av_stuck_pct.
            if state == AvalancheState::Stuck {
                prop_assert_eq!(next_lo, None);
                prop_assert_eq!(next_hi_t, None);
                prop_assert_eq!(next_hi_r, None);
                prop_assert_eq!(w_lo, c_stuck.consensus_pct);
                prop_assert_eq!(w_hi_t, c_stuck.consensus_pct);
                prop_assert_eq!(w_hi_r, c_stuck.consensus_pct);
            } else if r_lo < min_rounds {
                prop_assert_eq!(next_lo, None);
                prop_assert_eq!(w_lo, cur.consensus_pct);
            } else {
                let next_cut = parms.cutoff(cur.next);
                if t_lo >= next_cut.consensus_time_pct {
                    prop_assert_eq!(next_lo, Some(cur.next));
                    prop_assert_eq!(w_lo, next_cut.consensus_pct);
                } else {
                    prop_assert_eq!(next_lo, None);
                    prop_assert_eq!(w_lo, cur.consensus_pct);
                }
            }

            // participants_needed bounds: always >= 1, and <= participants whenever participants > 0.
            let needed = participants_needed(participants, w_lo);
            prop_assert!(needed >= 1);
            if participants > 0 {
                prop_assert!(needed <= participants);
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Drives live `xrpl_consensus::ConsensusEngine` across a 5-validator BFT network
    /// (4 honest + 1 Byzantine/divergent peer) with randomized transaction subsets, verifying
    /// all 4 honest validators reach `ConsensusPhase::Accepted` on the exact same transaction
    /// set and closed ledger hash, reach UNL validation quorum, and never double-sign.
    #[test]
    fn prop_consensus_engine_multi_validator_bft_agreement(
        honest_masks in prop::array::uniform4(0u8..64u8),
        byz_mask in 0u8..64u8,
        byz_close_offset in -20i8..=20i8,
        byz_equivocate in any::<bool>(),
    ) {
        let keys = bft_validator_keys();
        let unl: Vec<NodePublicKey> = keys.iter().map(|(pk, _)| *pk).collect();
        let genesis = make_genesis_header();
        let genesis_hash = genesis.hash256();

        let parms = ConsensusParms {
            ledger_idle_interval_ms: 2_000,
            enforce_resolution_idle_floor: false,
            ledger_min_close_ms: 2_000,
            ledger_min_consensus_ms: 1_950,
            ledger_granularity_ms: 1_000,
            av_min_consensus_time_ms: 2_000,
            ..ConsensusParms::default()
        };

        let start_s = 1_000u32;
        let start_mono_ms = 0u64;

        let mut engines: Vec<ConsensusEngine> = (0..4)
            .map(|i| {
                let cfg = ConsensusConfig {
                    validator_keys: Some((keys[i].0, keys[i].1.clone())),
                    parms: parms.clone(),
                    trusted_unl: unl.clone(),
                    proposing: true,
                    require_trusted_proposals: true,
                    validation_cookie: (i as u64) + 1,
                    quorum_override: None,
                };
                ConsensusEngine::new(cfg, genesis.clone(), start_s, start_mono_ms)
            })
            .collect();

        let mut tx_sets_by_id: BTreeMap<Hash256, TxSet> = BTreeMap::new();
        tx_sets_by_id.insert(Hash256::ZERO, TxSet::new());

        let pool = candidate_tx_pool();
        for (i, engine) in engines.iter_mut().enumerate() {
            let mask = honest_masks[i];
            let mut local_set = TxSet::new();
            for (bit, raw) in pool.iter().enumerate() {
                if (mask & (1u8 << bit)) != 0 {
                    engine
                        .submit_open_tx(raw.clone())
                        .expect("submit candidate tx");
                    local_set
                        .insert_raw(raw.clone())
                        .expect("insert into local set");
                }
            }
            tx_sets_by_id.insert(local_set.id(), local_set);
        }

        // Build Byzantine peer's divergent transaction set(s).
        let mut byz_set_a = build_tx_set_from_mask(byz_mask);
        byz_set_a
            .insert_raw(byzantine_extra_tx().clone())
            .expect("insert byzantine tx");
        tx_sets_by_id.insert(byz_set_a.id(), byz_set_a.clone());

        let byz_set_b = build_tx_set_from_mask(byz_mask ^ 0x3F);
        tx_sets_by_id.insert(byz_set_b.id(), byz_set_b.clone());

        let mut closed_requests: [Option<CloseLedgerRequest>; 4] = [None, None, None, None];
        let mut closed_hashes: [Option<Hash256>; 4] = [None, None, None, None];
        let mut signed_seqs: [BTreeSet<u32>; 4] = Default::default();
        let mut signed_count_per_validator = [0usize; 4];
        let mut byz_injected = false;

        let mut exec = DeterministicMockExecutor;

        // Helper closure-style loop processing emitted actions across all 4 honest validators.
        for tick in 1u32..=60u32 {
            let now_s = start_s + tick;
            let now_mono_ms = start_mono_ms + u64::from(tick) * 1_000;

            let mut pending: Vec<(usize, ConsensusAction)> = Vec::new();
            for (i, eng) in engines.iter_mut().enumerate() {
                if eng.phase() != ConsensusPhase::Accepted {
                    for act in eng.timer_entry(now_s, now_mono_ms) {
                        pending.push((i, act));
                    }
                }
            }

            // Once honest nodes enter Establish (tick >= 2), inject the Byzantine peer's divergent proposal.
            if !byz_injected && engines.iter().any(|e| e.phase() == ConsensusPhase::Establish) {
                byz_injected = true;
                let (byz_pk, byz_sk) = &keys[4];
                let byz_ct = (i64::from(now_s) + i64::from(byz_close_offset)).max(1) as u32;
                let prop_a = PeerProposal::sign_new(
                    Proposal::new_initial(
                        byz_pk.node_id(),
                        genesis_hash,
                        byz_set_a.id(),
                        byz_ct,
                        now_s,
                    ),
                    byz_pk,
                    byz_sk,
                )
                .expect("sign byzantine proposal A");

                let prop_b = if byz_equivocate {
                    let mut p = Proposal::new_initial(
                        byz_pk.node_id(),
                        genesis_hash,
                        byz_set_b.id(),
                        byz_ct.saturating_add(10),
                        now_s,
                    );
                    p.propose_seq = 1;
                    Some(
                        PeerProposal::sign_new(p, byz_pk, byz_sk)
                            .expect("sign byzantine proposal B"),
                    )
                } else {
                    None
                };

                for (i, eng) in engines.iter_mut().enumerate() {
                    let chosen = if i >= 2 {
                        prop_b.as_ref().unwrap_or(&prop_a).clone()
                    } else {
                        prop_a.clone()
                    };
                    if let Ok(acts) = eng.peer_proposal(now_s, chosen) {
                        for a in acts {
                            pending.push((i, a));
                        }
                    }
                }
            }

            // Drain all reactive actions (proposals, tx-set acquisitions, closes, validations).
            let mut cursor = 0usize;
            while cursor < pending.len() {
                let (src, action) = pending[cursor].clone();
                cursor += 1;

                match action {
                    ConsensusAction::ShareTxSet(tx_set) => {
                        tx_sets_by_id.insert(tx_set.id(), tx_set);
                    }
                    ConsensusAction::BroadcastProposal(prop) => {
                        for (dst, eng) in engines.iter_mut().enumerate() {
                            if dst == src {
                                continue;
                            }
                            if let Ok(acts) = eng.peer_proposal(now_s, prop.clone()) {
                                for a in acts {
                                    pending.push((dst, a));
                                }
                            }
                        }
                    }
                    ConsensusAction::AcquireTxSet(tx_set_id) => {
                        if let Some(tx_set) = tx_sets_by_id.get(&tx_set_id).cloned() {
                            for a in engines[src].got_tx_set(now_s, tx_set) {
                                pending.push((src, a));
                            }
                        }
                    }
                    ConsensusAction::CloseLedger(req) => {
                        if engines[src].phase() != ConsensusPhase::Processing {
                            continue;
                        }
                        closed_requests[src] = Some(req.clone());
                        let post = engines[src]
                            .drive_with_executor(
                                vec![ConsensusAction::CloseLedger(req)],
                                now_s,
                                now_mono_ms,
                                &mut exec,
                            )
                            .expect("drive_with_executor succeeds");
                        for a in post {
                            if !matches!(a, ConsensusAction::CloseLedger(_)) {
                                pending.push((src, a));
                            }
                        }
                    }
                    ConsensusAction::BroadcastValidation(val) => {
                        // Safety invariant: no honest validator may ever double-sign the same ledger_seq.
                        prop_assert!(
                            signed_seqs[src].insert(val.ledger_seq),
                            "honest validator {} double-signed ledger_seq {}",
                            src,
                            val.ledger_seq
                        );
                        signed_count_per_validator[src] += 1;
                        closed_hashes[src] = Some(val.ledger_hash);

                        for (dst, eng) in engines.iter_mut().enumerate() {
                            if dst == src {
                                continue;
                            }
                            if let Ok(acts) = eng.peer_validation(now_s, val.clone()) {
                                for a in acts {
                                    pending.push((dst, a));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if engines.iter().all(|e| {
                e.phase() == ConsensusPhase::Accepted && e.validated_ledger().is_some()
            }) {
                break;
            }
        }

        // 1. All 4 honest validators reached ConsensusPhase::Accepted.
        for (i, eng) in engines.iter().enumerate() {
            prop_assert_eq!(
                eng.phase(),
                ConsensusPhase::Accepted,
                "honest validator {} did not reach Accepted",
                i
            );
            prop_assert_eq!(
                signed_count_per_validator[i],
                1,
                "honest validator {} must sign exactly one validation",
                i
            );
        }

        // 2. All 4 honest validators agreed on the exact same transaction set and closed ledger hash.
        let expected_req = closed_requests[0]
            .as_ref()
            .expect("validator 0 closed ledger");
        let expected_hash = closed_hashes[0].expect("validator 0 signed validation");

        for i in 1..4 {
            let req_i = closed_requests[i]
                .as_ref()
                .expect("honest validator closed ledger");
            prop_assert_eq!(
                req_i.tx_set.id(),
                expected_req.tx_set.id(),
                "validator {} diverged on agreed TxSet id",
                i
            );
            prop_assert_eq!(
                &req_i.ordered_txs,
                &expected_req.ordered_txs,
                "validator {} diverged on canonical ordered_txs",
                i
            );
            prop_assert_eq!(
                closed_hashes[i],
                Some(expected_hash),
                "validator {} diverged on closed ledger hash",
                i
            );
        }

        // 3. All 4 honest validators achieved UNL validation quorum on (2, expected_hash)
        //    and their local SeqEnforcer blocks any double-sign at ledger_seq 2.
        for (i, eng) in engines.iter_mut().enumerate() {
            prop_assert_eq!(
                eng.validated_ledger(),
                Some((2, expected_hash)),
                "validator {} did not validate agreed ledger 2",
                i
            );
            prop_assert!(
                !eng.validation_tracker_mut()
                    .would_allow_validate_seq(start_s + 65, 2),
                "validator {} SeqEnforcer must forbid double-signing seq 2",
                i
            );
        }
    }
}
