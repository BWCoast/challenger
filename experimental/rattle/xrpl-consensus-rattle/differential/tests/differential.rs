//! Differential tests: Rattle-verified kernels (plain-Rust mirror) vs. the production `xrpl-consensus` crate.

use xrpl_consensus::parms::{AvalancheState as RefState, ConsensusParms};
use xrpl_consensus::timing as ref_timing;
use xrpl_consensus::validation::calculate_quorum as ref_calculate_quorum;
use xrpl_consensus::DisputedTx;
use xrpl_consensus_rattle_mirror::canonical::{account_key, canonical_less, key_less};
use xrpl_consensus_rattle_mirror::dispute::{
    cutoff_pct, cutoff_time_pct, get_needed_weight, is_terminal, new_position, next_state, tick,
};
use xrpl_consensus_rattle_mirror::quorum::{calculate_quorum, is_quorum_met, quorum, tally};
use xrpl_consensus_rattle_mirror::timing::{eff_close_time, round_close_time};
use xrpl_consensus_rattle_mirror::AvalancheState;
use xrpl_crypto::Hash256;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 11
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn to_ref(s: AvalancheState) -> RefState {
    match s {
        AvalancheState::Init => RefState::Init,
        AvalancheState::Mid => RefState::Mid,
        AvalancheState::Late => RefState::Late,
        AvalancheState::Stuck => RefState::Stuck,
    }
}

const STATES: [AvalancheState; 4] =
    [AvalancheState::Init, AvalancheState::Mid, AvalancheState::Late, AvalancheState::Stuck];

#[test]
fn round_close_time_matches_production() {
    let mut rng = Lcg(1);
    let edges = [0u32, 1, 2, 4, 5, 9, 10, 14, 15, 29, 30, 59, 60, 119, 120, 121, u32::MAX - 130, u32::MAX - 1, u32::MAX];
    for res in 0..=255u8 {
        for &t in &edges {
            assert_eq!(round_close_time(t, res), ref_timing::round_close_time(t, res), "t={t} res={res}");
        }
        for t in 0..2_000u32 {
            assert_eq!(round_close_time(t, res), ref_timing::round_close_time(t, res), "t={t} res={res}");
        }
        for _ in 0..2_000 {
            let t = rng.next() as u32;
            let parent = if rng.below(4) == 0 { u32::MAX - rng.below(3) as u32 } else { rng.next() as u32 };
            assert_eq!(round_close_time(t, res), ref_timing::round_close_time(t, res), "t={t} res={res}");
            assert_eq!(
                eff_close_time(t, res, parent),
                ref_timing::eff_close_time(t, res, parent),
                "t={t} res={res} parent={parent}"
            );
            assert_eq!(eff_close_time(0, res, parent), ref_timing::eff_close_time(0, res, parent));
        }
    }
}

#[test]
fn quorum_matches_production() {
    for n in 0..3_000usize {
        if n > 0 {
            assert_eq!(quorum(n), ref_calculate_quorum(n, n), "n={n}");
        }
        for e in (0..=n).step_by(1 + n / 40) {
            assert_eq!(calculate_quorum(n, e), ref_calculate_quorum(n, e), "n={n} e={e}");
        }
    }
    // Far below the saturation point of the production formula the two agree on large sizes too.
    for n in [1usize << 20, (1 << 40) + 3, usize::MAX / 80 - 7, usize::MAX / 80] {
        assert_eq!(calculate_quorum(n, n), ref_calculate_quorum(n, n));
        assert_eq!(calculate_quorum(n, n / 2), ref_calculate_quorum(n, n / 2));
    }
}

#[test]
fn tally_matches_a_set() {
    let mut rng = Lcg(7);
    for _ in 0..5_000 {
        let n = rng.below(40) as usize;
        let len = rng.below(80) as usize;
        let signers: Vec<usize> = (0..len).map(|_| rng.below(50) as usize).collect();
        let set: std::collections::BTreeSet<usize> = signers.iter().copied().filter(|&s| s < n).collect();
        assert_eq!(tally(&signers, n), set.len());
        assert_eq!(is_quorum_met(&signers, n), set.len() >= (n * 80 + 99) / 100);
    }
}

#[test]
fn canonical_order_matches_xor_then_bytes() {
    let mut rng = Lcg(11);
    for _ in 0..50_000 {
        let mut a = [0u8; 20];
        let mut b = [0u8; 20];
        let mut salt = [0u8; 20];
        // Long shared prefixes, so that late bytes decide.
        let shared = rng.below(21) as usize;
        for i in 0..20 {
            a[i] = rng.next() as u8;
            b[i] = if i < shared { a[i] } else { rng.next() as u8 };
            salt[i] = rng.next() as u8;
        }
        // Production (`decode_ordered_tx`): key = account ^ salt, compared as byte arrays.
        let mut ka = a;
        let mut kb = b;
        for i in 0..20 {
            ka[i] ^= salt[i];
            kb[i] ^= salt[i];
        }
        assert_eq!(account_key(&a, &salt), ka);
        assert_eq!(key_less(&ka, &kb), ka < kb);
        assert_eq!(canonical_less(&a, &b, &salt), ka < kb);
        assert_eq!(canonical_less(&b, &a, &salt), kb < ka);
    }
}

#[test]
fn cutoffs_and_needed_weight_match_rippled_modern() {
    let parms = ConsensusParms::rippled_modern();
    for s in STATES {
        let cutoff = parms.cutoff(to_ref(s));
        assert_eq!(cutoff_time_pct(s) as i32, cutoff.consensus_time_pct);
        assert_eq!(cutoff_pct(s) as usize, cutoff.consensus_pct);
        assert!(cutoff.next == to_ref(next_state(s)));
        assert_eq!(is_terminal(s), cutoff.next == to_ref(s));
        for pt in 0..400u32 {
            for rounds in 0..6u32 {
                for min in 0..5u32 {
                    let (pct, moved) = get_needed_weight(s, pt, rounds, min);
                    let (ref_pct, ref_moved) =
                        parms.get_needed_weight(to_ref(s), pt as i32, rounds as usize, min as usize);
                    assert_eq!(pct as usize, ref_pct);
                    assert!(moved.map(to_ref) == ref_moved);
                }
            }
        }
    }
}

#[test]
fn avalanche_state_machine_matches_disputed_tx() {
    let parms = ConsensusParms::rippled_modern();
    let min_rounds = parms.av_min_rounds as u32;
    let mut rng = Lcg(42);
    for seed in 0..4_000u64 {
        let mut ours = rng.below(2) == 0;
        let mut dispute = DisputedTx::new(Hash256([seed as u8; 32]), vec![1, 2, 3], ours);
        let mut state = AvalancheState::Init;
        let mut counter = 0u32;
        let mut pt = 0u32;
        let bias = rng.below(101);
        for _round in 0..40 {
            for _ in 0..rng.below(6) {
                let mut peer = [0u8; 20];
                peer[0] = rng.below(14) as u8;
                if rng.below(8) == 0 {
                    dispute.un_vote(&peer);
                } else {
                    dispute.set_vote(peer, rng.below(100) < bias);
                }
            }
            pt += rng.below(45) as u32;
            let (yays, nays) = (dispute.yays() as u32, dispute.nays() as u32);
            let skipped = (ours && nays == 0) || (!ours && yays == 0);
            if !skipped {
                let (s, c, required) = tick(state, counter, pt, min_rounds);
                state = s;
                counter = c;
                ours = new_position(ours, yays, nays, required);
            }
            dispute.update_vote(pt as i32, true, &parms);
            assert_eq!(dispute.our_vote(), ours, "seed={seed}");
            assert!(dispute.avalanche_state() == to_ref(state), "seed={seed}");
        }
    }
}
