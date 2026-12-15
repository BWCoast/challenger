//! Executable conformance & Miri UB-verification tests bridging the TLA+ specs
//! in `specs/` to the live Rust crates (`xrpl-crypto`, `xrpl-consensus`, `xrpl-shamap`,
//! `xrpl-tx-engine`, `xrpl-codec`).

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use xrpl_codec::{decode_vl_len, encode_vl_len, STAmount};
    use xrpl_consensus::parms::participants_needed;
    use xrpl_consensus::trie::{LedgerHistory, LedgerTrie};
    use xrpl_consensus::validation::SeqEnforcer;
    use xrpl_crypto::{Hash256, KeyType, Seed};
    use xrpl_shamap::{verify_proof, SHAMap, SHAMapKind, SHAMapNodeID};
    use xrpl_tx_engine::fees::LoadFeeTrack;

    const MAX_XRP_DROPS: u64 = 100_000_000_000_000_000;

    /// Exercises `xrpl-crypto` secret-key volatile zeroization (`unsafe { write_volatile }`)
    /// under Miri to prove zero Undefined Behavior on drop.
    #[test]
    fn miri_secret_key_zeroize_no_ub() {
        for kt in [KeyType::Secp256k1, KeyType::Ed25519] {
            let seed = Seed::from_bytes([0x42u8; 16]);
            let (pk, sk) = seed.derive_node_keypair(kt).expect("derive keypair");
            assert!(!pk.as_bytes().is_empty());
            drop(sk); // Triggers volatile zeroize Drop impl
        }
    }

    /// Conformance bridge for `specs/PreferredBranch.tla`:
    /// Drives real `LedgerTrie` through fork creation, tie-breaking, and convergence
    /// to verify `get_preferred` matches the TLA+ preferred-branch specification.
    #[test]
    fn conformance_ledger_trie_preferred_branch() {
        let mut trie = LedgerTrie::new();
        let h1 = Hash256([1u8; 32]);
        let h2a = Hash256([0x2Au8; 32]);
        let h2b = Hash256([0x2Bu8; 32]);
        let h3a = Hash256([0x3Au8; 32]);

        let mut anc2a = BTreeMap::new();
        anc2a.insert(1, h1);
        let l2a = LedgerHistory::new(2, h2a, anc2a.clone());
        let l2b = LedgerHistory::new(2, h2b, anc2a);

        let mut anc3a = BTreeMap::new();
        anc3a.insert(1, h1);
        anc3a.insert(2, h2a);
        let l3a = LedgerHistory::new(3, h3a, anc3a);

        // 2 validators on fork A (1 at seq 2, 1 at seq 3), 2 validators on fork B (at seq 2).
        // Fork A has branch_support = 2, fork B has branch_support = 2.
        // Tie-break on same support prefers higher hash (0x2B > 0x2A).
        trie.insert(&l2a, 1);
        trie.insert(&l3a, 1);
        trie.insert(&l2b, 2);
        assert_eq!(trie.branch_support(&l2a), 2);
        assert_eq!(trie.branch_support(&l2b), 2);
        let pref_tie = trie.get_preferred(2).expect("preferred tip");
        assert_eq!(pref_tie.id, h2b);

        // Adding 2 more validators to l3a gives fork A branch support 4 vs 2 -> switches preferred branch to h2a.
        trie.insert(&l3a, 2);
        let pref_branch = trie.get_preferred(2).expect("preferred tip");
        assert_eq!(pref_branch.id, h2a);

        // Once l3a's tip support (4) strictly exceeds uncommitted support (3), tip advances to h3a.
        trie.insert(&l3a, 1);
        let pref_win = trie.get_preferred(2).expect("preferred tip");
        assert_eq!(pref_win.id, h3a);
    }

    /// Conformance bridge for `specs/NegativeUNL.tla` and `specs/XRPLConsensus.tla`:
    /// Verifies quorum intersection across UNL sizes 5..=50 with up to floor((n-1)/5) Byzantine faults.
    #[test]
    fn conformance_quorum_intersection_all_unl_sizes() {
        for n in 5..=50usize {
            let q = participants_needed(n, 80);
            let max_byz = (n - 1) / 5;
            assert!(
                2 * q > n + max_byz,
                "UNL n={n} q={q} max_byz={max_byz} violates BFT intersection"
            );
        }
    }

    /// Conformance test for `SeqEnforcer` anti-equivocation across restarts.
    #[test]
    fn conformance_seq_enforcer_restart_safety() {
        let mut enf = SeqEnforcer::default();
        enf.seed(100, 1000);
        assert!(!enf.try_advance(1005, 100, 300));
        assert!(!enf.try_advance(1005, 99, 300));
        assert!(enf.try_advance(1005, 101, 300));
        assert_eq!(enf.largest(), 101);
    }

    /// Conformance test for SHAMap Merkle inclusion & non-inclusion proofs + tamper rejection.
    #[test]
    fn conformance_shamap_proof_soundness() {
        let mut map = SHAMap::new(SHAMapKind::State);
        let k1 = [0x11u8; 32];
        let k2 = [0x22u8; 32];
        let missing = [0x33u8; 32];
        map.put(k1, vec![1, 2, 3, 4]).unwrap();
        map.put(k2, vec![5, 6, 7, 8]).unwrap();
        let root = map.root_hash();

        let p1 = map.prove(&k1).unwrap();
        assert_eq!(p1.verify(&root).unwrap(), Some(vec![1, 2, 3, 4]));

        let pm = map.prove(&missing).unwrap();
        assert_eq!(pm.verify(&root).unwrap(), None);

        // Tampered root must fail verification.
        let mut bad_root = root;
        bad_root[0] ^= 0xFF;
        assert!(p1.verify(&bad_root).is_err());

        // Wire check on SHAMapNodeID
        let nid = SHAMapNodeID::new(12, k1).unwrap();
        assert_eq!(SHAMapNodeID::from_bytes(&nid.to_bytes()).unwrap(), nid);
        assert!(!verify_proof(&root, &k1, &[]));
    }

    /// Conformance test for codec VL & XRP round-trips + LoadFeeTrack under Miri.
    #[test]
    fn miri_codec_and_fee_track_safety() {
        for len in [0usize, 1, 192, 193, 12_480, 12_481, 918_744] {
            let mut buf = Vec::new();
            encode_vl_len(len, &mut buf).unwrap();
            let mut s = buf.as_slice();
            assert_eq!(decode_vl_len(&mut s).unwrap(), len);
            assert!(s.is_empty());
        }
        let a = STAmount::xrp(MAX_XRP_DROPS - 10).unwrap();
        let b = STAmount::xrp(10).unwrap();
        assert_eq!(
            a.add(&b).unwrap(),
            STAmount::Xrp {
                drops: MAX_XRP_DROPS,
                negative: false
            }
        );

        let mut lft = LoadFeeTrack::new();
        lft.raise_local_fee();
        assert!(lft.scale_fee_load(10, false) >= 10);
    }
}
