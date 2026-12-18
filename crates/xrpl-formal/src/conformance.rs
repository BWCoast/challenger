//! Executable conformance & Miri UB-verification tests bridging the TLA+ specs
//! in `specs/` to the live Rust crates (`xrpl-crypto`, `xrpl-consensus`, `xrpl-shamap`,
//! `xrpl-tx-engine`, `xrpl-codec`).

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use xrpl_codec::{
        decode_vl_len, encode_vl_len, serialize, serialize_for_signing, sf, sign_validation,
        LedgerEntryType, STAmount, STObject, STValue, VF_FULL_VALIDATION,
    };
    use xrpl_consensus::parms::{participants_needed, ConsensusParms};
    use xrpl_consensus::trie::{LedgerHistory, LedgerTrie};
    use xrpl_consensus::validation::{
        SeqEnforcer, SignedValidation, ValStatus, ValidationPayload, ValidationTracker,
    };
    use xrpl_crypto::{
        decode_base58_token, encode_base58_token, AccountId, AccountPrivateKey, CryptoError,
        Hash256, HashPrefix, KeyType, NodePrivateKey, NodePublicKey, SecretKey, Seed, TokenType,
    };
    use xrpl_light_core::{account_keylet_bytes, LightVerifier};
    use xrpl_shamap::{verify_proof, LedgerHeader, SHAMap, SHAMapKind, SHAMapNodeID};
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

    /// Exercises `xrpl-crypto`'s new `ZeroizeSha512`, `ZeroizeSha256`, `ZeroizeVec`, and
    /// `Zeroizing` drop guards across key derivation, Base58Check encoding/decoding, and
    /// early-return error paths under Miri to prove zero Undefined Behavior.
    #[test]
    fn miri_crypto_zeroize_buffers_no_ub() {
        // 1. `ZeroizeSha512` (via `secret_sha512_half`) across passphrase & key derivation.
        let pass_seed = Seed::from_passphrase("challenger-formal-zeroize-passphrase");
        let ed_sk = pass_seed.derive_secret_key(KeyType::Ed25519).unwrap();
        let secp_sk = pass_seed.derive_secret_key(KeyType::Secp256k1).unwrap();
        drop(ed_sk);
        drop(secp_sk);

        let seed = Seed::from_bytes([0x3Cu8; 16]);
        let (acct_pk0, acct_sk0) = seed.derive_account_keypair(KeyType::Secp256k1).unwrap();
        let (acct_pk1, acct_sk1) = seed
            .derive_account_keypair_at(KeyType::Secp256k1, 1)
            .unwrap();
        assert_ne!(acct_pk0.as_bytes(), acct_pk1.as_bytes());
        assert!(matches!(
            seed.derive_account_keypair_at(KeyType::Ed25519, 1),
            Err(CryptoError::UnsupportedOperation(_))
        ));

        // 2. `ZeroizeSha256` & `ZeroizeVec` across Base58Check encode/decode round-trips.
        let seed_b58 = seed.to_base58();
        assert_eq!(Seed::from_base58(&seed_b58).unwrap(), seed);

        let (_, node_sk) = seed.derive_node_keypair(KeyType::Ed25519).unwrap();
        let node_b58 = node_sk.to_base58();
        assert_eq!(
            NodePrivateKey::from_base58(&node_b58)
                .unwrap()
                .as_secret_key()
                .as_bytes(),
            node_sk.as_secret_key().as_bytes()
        );

        let acct_b58 = acct_sk0.to_base58();
        assert_eq!(
            AccountPrivateKey::from_base58(&acct_b58)
                .unwrap()
                .as_secret_key()
                .as_bytes(),
            acct_sk0.as_secret_key().as_bytes()
        );
        let tok = encode_base58_token(TokenType::AccountSecret, &[0x11u8; 32]).unwrap();
        assert_eq!(
            decode_base58_token(&tok, TokenType::AccountSecret).unwrap(),
            vec![0x11u8; 32]
        );

        // 3. Early-return error paths where `ZeroizeVec` & `ZeroizeSha256` drop before return.
        assert_eq!(
            Seed::from_base58("sn0InvalidChar"),
            Err(CryptoError::InvalidBase58Char)
        );
        assert_eq!(
            decode_base58_token("rrr", TokenType::FamilySeed),
            Err(CryptoError::InputTooSmall)
        );
        let mut bad_cksum = seed_b58.clone().into_bytes();
        let last = bad_cksum.len() - 1;
        bad_cksum[last] = if bad_cksum[last] == b'r' { b'p' } else { b'r' };
        let bad_cksum_str = String::from_utf8(bad_cksum).unwrap();
        assert_eq!(
            Seed::from_base58(&bad_cksum_str),
            Err(CryptoError::InvalidBase58Checksum)
        );
        assert!(matches!(
            NodePrivateKey::from_base58(&seed_b58),
            Err(CryptoError::InvalidTokenPrefix { .. })
        ));

        drop(acct_sk0);
        drop(acct_sk1);
        drop(node_sk);
        drop(pass_seed);
    }

    fn hex_lower(bytes: &[u8]) -> String {
        const LUT: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(LUT[(b >> 4) as usize] as char);
            out.push(LUT[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn hex_upper(bytes: &[u8]) -> String {
        const LUT: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(bytes.len() * 2);
        for &b in bytes {
            out.push(LUT[(b >> 4) as usize] as char);
            out.push(LUT[(b & 0x0f) as usize] as char);
        }
        out
    }

    fn b64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        let mut i = 0;
        while i + 3 <= input.len() {
            let n =
                ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push(TABLE[(n & 0x3f) as usize] as char);
            i += 3;
        }
        match input.len() - i {
            1 => {
                let n = (input[i] as u32) << 16;
                out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
                out.push('=');
                out.push('=');
            }
            2 => {
                let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
                out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
                out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
                out.push('=');
            }
            _ => {}
        }
        out
    }

    fn make_ed_keypair(seed_byte: u8) -> (NodePrivateKey, NodePublicKey) {
        let sk = NodePrivateKey::from_secret_key(SecretKey::from_bytes([seed_byte; 32]));
        let pk = sk.derive_public_key(KeyType::Ed25519).unwrap();
        (sk, pk)
    }

    fn make_ed_manifest(
        master: &(NodePrivateKey, NodePublicKey),
        signing: &(NodePrivateKey, NodePublicKey),
        sequence: u32,
    ) -> Vec<u8> {
        let mut obj = STObject::new();
        obj.insert(sf::SEQUENCE, STValue::UInt32(sequence)).unwrap();
        obj.insert(sf::PUBLIC_KEY, STValue::Vl(master.1.as_bytes().to_vec()))
            .unwrap();
        obj.insert(
            sf::SIGNING_PUB_KEY,
            STValue::Vl(signing.1.as_bytes().to_vec()),
        )
        .unwrap();
        let payload = serialize_for_signing(&obj).unwrap();
        let msig = master
            .0
            .sign_prefixed(KeyType::Ed25519, HashPrefix::Manifest, &[&payload])
            .unwrap();
        obj.insert(sf::MASTER_SIGNATURE, STValue::Vl(msig.0))
            .unwrap();
        let sig = signing
            .0
            .sign_prefixed(KeyType::Ed25519, HashPrefix::Manifest, &[&payload])
            .unwrap();
        obj.insert(sf::SIGNATURE, STValue::Vl(sig.0)).unwrap();
        serialize(&obj).unwrap()
    }

    fn make_ed_unl_json(
        pub_m: &(NodePrivateKey, NodePublicKey),
        pub_e: &(NodePrivateKey, NodePublicKey),
        val_m_pk: &NodePublicKey,
        val_man: &[u8],
    ) -> String {
        let man_b64 = b64_encode(&make_ed_manifest(pub_m, pub_e, 1));
        let blob_json = format!(
            "{{\"sequence\":1,\"effective\":100,\"expiration\":5000,\"validators\":[{{\"validation_public_key\":\"{}\",\"manifest\":\"{}\"}}]}}",
            hex_upper(val_m_pk.as_bytes()),
            b64_encode(val_man),
        );
        let sig_hex = hex_lower(
            &pub_e
                .0
                .sign(KeyType::Ed25519, blob_json.as_bytes())
                .unwrap()
                .0,
        );
        format!(
            "{{\"version\":1,\"manifest\":\"{man_b64}\",\"blob\":\"{}\",\"signature\":\"{sig_hex}\"}}",
            b64_encode(blob_json.as_bytes())
        )
    }

    fn make_ed_validation(
        sk: &NodePrivateKey,
        pk: &NodePublicKey,
        ledger_hash: [u8; 32],
        ledger_seq: u32,
        signing_time: u32,
    ) -> Vec<u8> {
        let mut obj = STObject::new();
        obj.insert(sf::FLAGS, STValue::UInt32(VF_FULL_VALIDATION))
            .unwrap();
        obj.insert(sf::LEDGER_SEQUENCE, STValue::UInt32(ledger_seq))
            .unwrap();
        obj.insert(sf::SIGNING_TIME, STValue::UInt32(signing_time))
            .unwrap();
        obj.insert(sf::LEDGER_HASH, STValue::Hash256(Hash256(ledger_hash)))
            .unwrap();
        sign_validation(&mut obj, pk.as_public_key(), sk.as_secret_key()).unwrap();
        serialize(&obj).unwrap()
    }

    fn make_hashed_header(
        ledger_seq: u32,
        parent_hash: [u8; 32],
        account_hash: [u8; 32],
        close_time: u32,
    ) -> (LedgerHeader, Vec<u8>) {
        let mut hdr = LedgerHeader {
            ledger_seq,
            drops: 100_000_000_000_000_000,
            parent_hash,
            tx_hash: [0u8; 32],
            account_hash,
            parent_close_time: close_time.saturating_sub(4),
            close_time,
            close_time_resolution: 10,
            close_flags: 0,
            hash: [0u8; 32],
            validated: false,
            accepted: true,
        };
        hdr.update_hash();
        let raw = hdr.encode_raw(true);
        (hdr, raw)
    }

    /// Miri-verified conformance test for `xrpl-light-core` audit fixes:
    /// 1. `header_by_seq` / `header_by_hash` and `parent_linked` strictly require
    ///    quorum-validated headers (unvalidated headers are never exposed).
    /// 2. `verify_directory_objects_proof_bytes` rejects non-`DirectoryNode` SLEs,
    ///    missing `Indexes`, forged children for absent/present directories, and sets
    ///    `complete = false` when `IndexNext` is present.
    #[test]
    fn miri_light_quorum_headers_and_directory_proofs() {
        let pub_m = make_ed_keypair(0x51);
        let pub_e = make_ed_keypair(0x52);
        let val_m = make_ed_keypair(0x53);
        let val_e = make_ed_keypair(0x54);
        let val_man = make_ed_manifest(&val_m, &val_e, 1);

        let mut verifier = LightVerifier::new(&hex_lower(pub_m.1.as_bytes())).unwrap();
        let unl_json = make_ed_unl_json(&pub_m, &pub_e, &val_m.1, &val_man);
        verifier.ingest_unl(&unl_json, 250).unwrap();

        let (parent_hdr, parent_raw) = make_hashed_header(100, [0u8; 32], [0u8; 32], 250);
        let (child_hdr, child_raw) = make_hashed_header(101, parent_hdr.hash, [0u8; 32], 254);

        // Unvalidated parent must NOT be returned by header_by_seq / header_by_hash or parent_linked.
        assert!(!verifier
            .verify_ledger_header_bytes(&parent_raw)
            .unwrap()
            .quorum_validated);
        assert!(verifier.header_by_seq(100).is_none());
        assert!(verifier.header_by_hash(&parent_hdr.hash).is_none());
        assert!(!verifier
            .verify_ledger_header_bytes(&child_raw)
            .unwrap()
            .parent_linked);
        assert!(verifier.header_by_seq(101).is_none());
        assert!(verifier.header_by_hash(&child_hdr.hash).is_none());

        // Quorum on parent promotes it; lookups succeed and child sees parent_linked == true.
        let v_parent = make_ed_validation(&val_e.0, &val_e.1, parent_hdr.hash, 100, 250);
        assert!(verifier
            .verify_validation_bytes_at(&v_parent, 250)
            .unwrap()
            .quorum_met);
        assert_eq!(verifier.header_by_seq(100).unwrap().hash, parent_hdr.hash);
        assert_eq!(
            verifier.header_by_hash(&parent_hdr.hash).unwrap().ledger_seq,
            100
        );
        let child_res = verifier.verify_ledger_header_bytes(&child_raw).unwrap();
        assert!(child_res.parent_linked);
        assert!(!child_res.quorum_validated);
        assert!(verifier.header_by_seq(101).is_none());

        // Build SHAMap state with AccountRoot + DirectoryNode variants for proof checks.
        let acct = AccountId::from_base58("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh").unwrap();
        let acct_key = account_keylet_bytes("rHb9CJAWyB4rj91VRWn96DkukG4bwdtyTh").unwrap();
        let mut acct_sle = STObject::new();
        acct_sle
            .set_u16(sf::LEDGER_ENTRY_TYPE, LedgerEntryType::AccountRoot.as_u16())
            .unwrap();
        acct_sle.set_account(sf::ACCOUNT, acct).unwrap();
        acct_sle
            .set_amount(sf::BALANCE, STAmount::xrp(10_000_000).unwrap())
            .unwrap();
        acct_sle.set_u32(sf::FLAGS, 0).unwrap();
        acct_sle.set_u32(sf::OWNER_COUNT, 0).unwrap();
        acct_sle
            .set_h256(sf::PREVIOUS_TXN_ID, Hash256([0u8; 32]))
            .unwrap();
        acct_sle.set_u32(sf::PREVIOUS_TXN_LGR_SEQ, 1).unwrap();
        acct_sle.set_u32(sf::SEQUENCE, 1).unwrap();

        let mut dir_no_idx = STObject::new();
        dir_no_idx
            .set_u16(
                sf::LEDGER_ENTRY_TYPE,
                LedgerEntryType::DirectoryNode.as_u16(),
            )
            .unwrap();
        dir_no_idx.set_u32(sf::FLAGS, 0).unwrap();
        dir_no_idx
            .set_h256(sf::ROOT_INDEX, Hash256([0x11; 32]))
            .unwrap();
        let dir_no_idx_key = [0x22u8; 32];

        let mut dir_next = STObject::new();
        dir_next
            .set_u16(
                sf::LEDGER_ENTRY_TYPE,
                LedgerEntryType::DirectoryNode.as_u16(),
            )
            .unwrap();
        dir_next.set_u32(sf::FLAGS, 0).unwrap();
        dir_next
            .set_h256(sf::ROOT_INDEX, Hash256([0x33; 32]))
            .unwrap();
        dir_next
            .set_vector256(sf::INDEXES, vec![Hash256(acct_key)])
            .unwrap();
        dir_next.set_u64(sf::INDEX_NEXT, 1).unwrap();
        let dir_next_key = [0x33u8; 32];

        let mut dir_complete = STObject::new();
        dir_complete
            .set_u16(
                sf::LEDGER_ENTRY_TYPE,
                LedgerEntryType::DirectoryNode.as_u16(),
            )
            .unwrap();
        dir_complete.set_u32(sf::FLAGS, 0).unwrap();
        dir_complete
            .set_h256(sf::ROOT_INDEX, Hash256([0x44; 32]))
            .unwrap();
        dir_complete
            .set_vector256(sf::INDEXES, vec![Hash256(acct_key)])
            .unwrap();
        let dir_complete_key = [0x44u8; 32];
        let absent_dir_key = [0x55u8; 32];

        let mut map = SHAMap::new(SHAMapKind::State);
        map.upsert(acct_key, serialize(&acct_sle).unwrap()).unwrap();
        map.upsert(dir_no_idx_key, serialize(&dir_no_idx).unwrap())
            .unwrap();
        map.upsert(dir_next_key, serialize(&dir_next).unwrap())
            .unwrap();
        map.upsert(dir_complete_key, serialize(&dir_complete).unwrap())
            .unwrap();

        let (state_hdr, state_raw) =
            make_hashed_header(200, parent_hdr.hash, map.root_hash(), 260);
        let v_state = make_ed_validation(&val_e.0, &val_e.1, state_hdr.hash, 200, 260);
        assert!(verifier
            .verify_validation_bytes_at(&v_state, 260)
            .unwrap()
            .quorum_met);
        assert!(verifier
            .verify_ledger_header_bytes(&state_raw)
            .unwrap()
            .quorum_validated);

        let acct_path = map.prove(&acct_key).unwrap().path;
        let no_idx_path = map.prove(&dir_no_idx_key).unwrap().path;
        let next_path = map.prove(&dir_next_key).unwrap().path;
        let complete_path = map.prove(&dir_complete_key).unwrap().path;
        let absent_path = map.prove(&absent_dir_key).unwrap().path;

        // Rejects non-DirectoryNode SLE, missing Indexes, absent-dir with child proofs, and forged child key.
        assert!(verifier
            .verify_directory_objects_proof_bytes(&state_hdr.hash, None, &acct_key, &acct_path, &[])
            .is_err());
        assert!(verifier
            .verify_directory_objects_proof_bytes(
                &state_hdr.hash,
                None,
                &dir_no_idx_key,
                &no_idx_path,
                &[]
            )
            .is_err());
        assert!(verifier
            .verify_directory_objects_proof_bytes(
                &state_hdr.hash,
                None,
                &absent_dir_key,
                &absent_path,
                &[(acct_key, acct_path.clone())]
            )
            .is_err());
        assert!(verifier
            .verify_directory_objects_proof_bytes(
                &state_hdr.hash,
                None,
                &dir_complete_key,
                &complete_path,
                &[(dir_next_key, next_path.clone())]
            )
            .is_err());

        // IndexNext present -> complete = false; absent -> complete = true.
        let res_next = verifier
            .verify_directory_objects_proof_bytes(
                &state_hdr.hash,
                None,
                &dir_next_key,
                &next_path,
                &[(acct_key, acct_path.clone())],
            )
            .unwrap();
        assert!(!res_next.complete);
        assert_eq!(res_next.index_next, Some(1));

        let res_complete = verifier
            .verify_directory_objects_proof_bytes(
                &state_hdr.hash,
                None,
                &dir_complete_key,
                &complete_path,
                &[(acct_key, acct_path)],
            )
            .unwrap();
        assert!(res_complete.complete);
        assert_eq!(res_complete.proven_count, 1);
    }

    /// Conformance bridge for `specs/NegativeUNL.tla`:
    /// Drives live `ValidationTracker` under Miri to verify partial (`!is_full`) and
    /// Negative-UNL validations never enter `acquiring` or trigger `acq_preempt`.
    #[test]
    fn conformance_validation_tracker_partial_and_neg_unl_no_preempt() {
        let keys: Vec<(NodePrivateKey, NodePublicKey)> = (0..5u8)
            .map(|i| make_ed_keypair(0x70 + i))
            .collect();
        let unl: Vec<NodePublicKey> = keys.iter().map(|(_, pk)| *pk).collect();
        let mut tracker = ValidationTracker::new(unl, ConsensusParms::default());
        assert_eq!(tracker.quorum(), 4);

        let (genesis, _) = make_hashed_header(1, [0u8; 32], [0u8; 32], 100);
        let (curr, _) = make_hashed_header(2, genesis.hash, [0u8; 32], 110);
        let unacq_fork = Hash256([0x88; 32]);
        tracker.register_ledger_header(genesis);
        tracker.register_ledger_header(curr.clone());

        let now = 300u32;
        for (idx, (sk, pk)) in keys.iter().take(4).enumerate() {
            let payload = ValidationPayload {
                ledger_seq: 2,
                ledger_hash: unacq_fork,
                signing_time: now,
                is_full: false,
                consensus_hash: None,
                close_time: None,
                cookie: Some(idx as u64),
                validated_hash: None,
                load_fee: None,
                server_version: None,
                base_fee_drops: None,
                reserve_base_drops: None,
                reserve_increment_drops: None,
                amendments: None,
            };
            let v = SignedValidation::build_and_sign(&payload, pk, sk).unwrap();
            assert_eq!(tracker.add(now, v), ValStatus::Current);
        }
        assert!(tracker.acquiring_ledgers().is_empty());
        assert_eq!(tracker.get_preferred(&curr), None);

        // With explicit quorum override 3 and keys[0] on Negative UNL,
        // 1 Negative-UNL full + 2 active full validations on seq 4 (> curr + 1)
        // must NOT trigger acq_preempt; a 3rd active full meets quorum, and adding
        // keys[1] to Negative UNL immediately withdraws preemption.
        let mut neg = HashSet::new();
        neg.insert(keys[0].1.node_id());
        tracker.set_negative_unl(neg.clone());
        tracker.set_quorum_override(Some(3));
        let fork2 = Hash256([0x99; 32]);
        for (idx, (sk, pk)) in keys.iter().take(3).enumerate() {
            let payload = ValidationPayload {
                ledger_seq: 4,
                ledger_hash: fork2,
                signing_time: now + 1,
                is_full: true,
                consensus_hash: None,
                close_time: None,
                cookie: Some(10 + idx as u64),
                validated_hash: None,
                load_fee: None,
                server_version: None,
                base_fee_drops: None,
                reserve_base_drops: None,
                reserve_increment_drops: None,
                amendments: None,
            };
            let v = SignedValidation::build_and_sign(&payload, pk, sk).unwrap();
            assert_eq!(tracker.add(now + 1, v), ValStatus::Current);
        }
        assert_eq!(tracker.acquiring_ledgers(), vec![(4, fork2, 2)]);
        assert_eq!(tracker.get_preferred(&curr), None);

        let v3 = SignedValidation::build_and_sign(
            &ValidationPayload {
                ledger_seq: 4,
                ledger_hash: fork2,
                signing_time: now + 1,
                is_full: true,
                consensus_hash: None,
                close_time: None,
                cookie: Some(13),
                validated_hash: None,
                load_fee: None,
                server_version: None,
                base_fee_drops: None,
                reserve_base_drops: None,
                reserve_increment_drops: None,
                amendments: None,
            },
            &keys[3].1,
            &keys[3].0,
        )
        .unwrap();
        assert_eq!(tracker.add(now + 1, v3), ValStatus::Current);
        assert_eq!(tracker.get_preferred(&curr), Some((4, fork2)));

        neg.insert(keys[1].1.node_id());
        tracker.set_negative_unl(neg);
        assert_eq!(tracker.get_preferred(&curr), None);
    }
}
