//! Property-based tests for `xrpl-light-core` quorum soundness and `tx_set` fail-closed invariants.

use proptest::prelude::*;
use xrpl_codec::{
    serialize, serialize_for_signing, sf, sign_validation, STObject, STValue, VF_FULL_VALIDATION,
};
use xrpl_crypto::{Hash256, HashPrefix, KeyType, NodePrivateKey, NodePublicKey, SecretKey};
use xrpl_light_core::{decode_header_bytes, LightVerifier};
use xrpl_shamap::{LedgerHeader, LEDGER_HEADER_HASHED_LEN, LEDGER_HEADER_RAW_LEN};

fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_encode_upper(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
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

fn make_keypair(seed_id: u16, key_type: KeyType) -> (NodePrivateKey, NodePublicKey) {
    let mut seed = [0x11u8; 32];
    seed[0] = ((seed_id >> 8) as u8) & 0x7f;
    if seed[0] == 0 {
        seed[0] = 1;
    }
    seed[1] = (seed_id & 0xff) as u8;
    seed[31] = match key_type {
        KeyType::Ed25519 => 0xED,
        KeyType::Secp256k1 => 0x5E,
    };
    let priv_key = NodePrivateKey::from_secret_key(SecretKey::from_bytes(seed));
    let pub_key = priv_key.derive_public_key(key_type).unwrap();
    (priv_key, pub_key)
}

fn make_manifest_bytes(
    master_sk: &NodePrivateKey,
    master_pk: &NodePublicKey,
    master_kt: KeyType,
    signing: (&NodePrivateKey, &NodePublicKey, KeyType),
    sequence: u32,
) -> Vec<u8> {
    let mut obj = STObject::new();
    obj.insert(sf::SEQUENCE, STValue::UInt32(sequence)).unwrap();
    obj.insert(sf::PUBLIC_KEY, STValue::Vl(master_pk.as_bytes().to_vec()))
        .unwrap();
    obj.insert(
        sf::SIGNING_PUB_KEY,
        STValue::Vl(signing.1.as_bytes().to_vec()),
    )
    .unwrap();
    let payload = serialize_for_signing(&obj).unwrap();
    let master_sig = master_sk
        .sign_prefixed(master_kt, HashPrefix::Manifest, &[&payload])
        .unwrap();
    obj.insert(sf::MASTER_SIGNATURE, STValue::Vl(master_sig.0))
        .unwrap();
    let sig = signing
        .0
        .sign_prefixed(signing.2, HashPrefix::Manifest, &[&payload])
        .unwrap();
    obj.insert(sf::SIGNATURE, STValue::Vl(sig.0)).unwrap();
    serialize(&obj).unwrap()
}

fn make_unl_json(
    pub_master: (&NodePrivateKey, &NodePublicKey),
    pub_ephem: (&NodePrivateKey, &NodePublicKey),
    manifest_seq: u32,
    unl_seq: u32,
    effective: u32,
    expiration: u32,
    validators: &[(&NodePublicKey, Vec<u8>)],
) -> String {
    let manifest_b64 = base64_encode(&make_manifest_bytes(
        pub_master.0,
        pub_master.1,
        KeyType::Ed25519,
        (pub_ephem.0, pub_ephem.1, KeyType::Ed25519),
        manifest_seq,
    ));

    let mut vals_json = String::from("[");
    for (idx, (pk, man_bytes)) in validators.iter().enumerate() {
        if idx > 0 {
            vals_json.push(',');
        }
        vals_json.push_str(&format!(
            "{{\"validation_public_key\":\"{}\",\"manifest\":\"{}\"}}",
            hex_encode_upper(pk.as_bytes()),
            base64_encode(man_bytes),
        ));
    }
    vals_json.push(']');

    let blob_json = format!(
        "{{\"sequence\":{unl_seq},\"effective\":{effective},\"expiration\":{expiration},\"validators\":{vals_json}}}"
    );
    let sig_hex = hex_encode(
        &pub_ephem
            .0
            .sign(KeyType::Ed25519, blob_json.as_bytes())
            .unwrap()
            .0,
    );
    format!(
        "{{\"version\":1,\"manifest\":\"{manifest_b64}\",\"blob\":\"{}\",\"signature\":\"{sig_hex}\"}}",
        base64_encode(blob_json.as_bytes()),
    )
}

fn make_validation_bytes(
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Proves that `LightVerifier` with a real signed UNL of `N in 1..=12` validators
    /// (mixing Ed25519 and Secp256k1 keys):
    /// 1. NEVER reaches quorum with `< quorum_required()` distinct valid signatures, even under
    ///    arbitrary duplicate replays of those validators.
    /// 2. ALWAYS reaches quorum on the `quorum_required()`-th distinct valid signature.
    /// 3. ALWAYS rejects tampered signature bytes and non-UNL validator signatures.
    #[test]
    fn prop_light_verifier_never_reaches_quorum_below_threshold(
        n in 1usize..=12,
        key_type_mask in any::<u16>(),
        ledger_hash in any::<[u8; 32]>(),
        ledger_seq in 100u32..100_000,
        tamper_offset in 0usize..64,
        tamper_xor in 1u8..=255,
        extra_replays in 1usize..=4,
    ) {
        let pub_m = make_keypair(1, KeyType::Ed25519);
        let pub_e = make_keypair(2, KeyType::Ed25519);
        let mut verifier = LightVerifier::new(&hex_encode(pub_m.1.as_bytes())).unwrap();

        let mut validators = Vec::with_capacity(n);
        for i in 0..n {
            let kt = if (key_type_mask >> i) & 1 == 0 {
                KeyType::Ed25519
            } else {
                KeyType::Secp256k1
            };
            let master = make_keypair(10 + (i as u16) * 2, kt);
            let ephem = make_keypair(11 + (i as u16) * 2, kt);
            let man = make_manifest_bytes(&master.0, &master.1, kt, (&ephem.0, &ephem.1, kt), 1);
            validators.push((master, ephem, man));
        }

        let unl_entries: Vec<(&NodePublicKey, Vec<u8>)> = validators
            .iter()
            .map(|(m, _, man)| (&m.1, man.clone()))
            .collect();
        let now = 500u32;
        let unl_json = make_unl_json(
            (&pub_m.0, &pub_m.1),
            (&pub_e.0, &pub_e.1),
            1,
            1,
            100,
            10_000,
            &unl_entries,
        );
        let summary = verifier.ingest_unl(&unl_json, now).unwrap();
        let expected_q = (n * 4).div_ceil(5);
        prop_assert_eq!(summary.validator_count, n);
        prop_assert_eq!(summary.quorum_required, expected_q);
        prop_assert_eq!(verifier.quorum_required(), expected_q);

        // 1. Non-UNL rogue validator signature is rejected from UNL quorum.
        let rogue_kt = if key_type_mask & 1 == 0 {
            KeyType::Ed25519
        } else {
            KeyType::Secp256k1
        };
        let rogue = make_keypair(999, rogue_kt);
        let rogue_val = make_validation_bytes(&rogue.0, &rogue.1, ledger_hash, ledger_seq, now);
        let rogue_res = verifier.verify_validation_bytes_at(&rogue_val, now).unwrap();
        prop_assert!(rogue_res.valid_sig);
        prop_assert!(!rogue_res.on_unl);
        prop_assert_eq!(rogue_res.quorum_count, 0);
        prop_assert!(!rogue_res.quorum_met);
        prop_assert!(!verifier.is_quorum_validated(&ledger_hash));

        // 2. Tampering with any signature byte on validator 0's validation is rejected.
        let mut tampered = make_validation_bytes(
            &validators[0].1 .0,
            &validators[0].1 .1,
            ledger_hash,
            ledger_seq,
            now,
        );
        // sf::SIGNATURE is the last field in canonical STValidation encoding; its payload is at the tail.
        let sig_region = 64.min(tampered.len());
        let flip_idx = tampered.len() - 1 - (tamper_offset % sig_region);
        tampered[flip_idx] ^= tamper_xor;
        if let Ok(res_bad) = verifier.verify_validation_bytes_at(&tampered, now) {
            prop_assert!(!res_bad.valid_sig);
            prop_assert_eq!(res_bad.quorum_count, 0);
            prop_assert!(!res_bad.quorum_met);
        }
        prop_assert!(!verifier.is_quorum_validated(&ledger_hash));

        // 3. Submit `expected_q - 1` distinct valid signatures + duplicate replays:
        //    MUST NEVER promote the ledger to quorum.
        for i in 0..(expected_q - 1) {
            let v = make_validation_bytes(
                &validators[i].1 .0,
                &validators[i].1 .1,
                ledger_hash,
                ledger_seq,
                now,
            );
            let res = verifier.verify_validation_bytes_at(&v, now).unwrap();
            prop_assert!(res.valid_sig);
            prop_assert!(res.on_unl);
            prop_assert_eq!(res.quorum_count, i + 1);
            prop_assert!(!res.quorum_met);
            prop_assert!(!verifier.is_quorum_validated(&ledger_hash));

            // Replay same validator multiple times: count must stay identical and never promote.
            for _ in 0..extra_replays {
                let dup_res = verifier.verify_validation_bytes_at(&v, now).unwrap();
                prop_assert!(dup_res.valid_sig);
                prop_assert!(dup_res.on_unl);
                prop_assert_eq!(dup_res.quorum_count, i + 1);
                prop_assert!(!dup_res.quorum_met);
                prop_assert!(!verifier.is_quorum_validated(&ledger_hash));
            }
        }

        // 4. Submit the `expected_q`-th distinct valid signature: MUST promote the ledger.
        let final_v = make_validation_bytes(
            &validators[expected_q - 1].1 .0,
            &validators[expected_q - 1].1 .1,
            ledger_hash,
            ledger_seq,
            now,
        );
        let final_res = verifier.verify_validation_bytes_at(&final_v, now).unwrap();
        prop_assert!(final_res.valid_sig);
        prop_assert!(final_res.on_unl);
        prop_assert_eq!(final_res.quorum_count, expected_q);
        prop_assert!(final_res.quorum_met);
        prop_assert!(verifier.is_quorum_validated(&ledger_hash));
    }

    /// Proves that `LightVerifier` strictly rejects:
    /// 1. Expired and not-yet-effective UNLs (both during `ingest_unl` and during validation).
    /// 2. Truncated or wrong-length ledger headers (`!= 118` and `!= 150` bytes).
    /// 3. Any single-byte tampering in a 150-byte hashed `LedgerHeader` (header body or trailing hash).
    #[test]
    fn prop_light_verifier_rejects_expired_unl_and_bad_headers(
        effective in 100u32..5_000,
        duration in 1u32..5_000,
        past_offset in 0u32..1_000,
        before_offset in 1u32..=100,
        ledger_seq in 1u32..100_000,
        drops in 1u64..100_000_000_000_000_000,
        parent_hash in any::<[u8; 32]>(),
        tx_hash in any::<[u8; 32]>(),
        account_hash in any::<[u8; 32]>(),
        trunc_len in 0usize..LEDGER_HEADER_RAW_LEN,
        tamper_pos in 0usize..LEDGER_HEADER_HASHED_LEN,
        tamper_xor in 1u8..=255,
    ) {
        let expiration = effective + duration;
        let expired_now = expiration + past_offset;
        let early_now = effective - before_offset;

        let pub_m = make_keypair(201, KeyType::Ed25519);
        let pub_e = make_keypair(202, KeyType::Ed25519);
        let val_m = make_keypair(203, KeyType::Ed25519);
        let val_e = make_keypair(204, KeyType::Ed25519);
        let val_man = make_manifest_bytes(
            &val_m.0,
            &val_m.1,
            KeyType::Ed25519,
            (&val_e.0, &val_e.1, KeyType::Ed25519),
            1,
        );
        let unl_json = make_unl_json(
            (&pub_m.0, &pub_m.1),
            (&pub_e.0, &pub_e.1),
            1,
            1,
            effective,
            expiration,
            &[(&val_m.1, val_man)],
        );

        let mut verifier = LightVerifier::new(&hex_encode(pub_m.1.as_bytes())).unwrap();

        // Expired and not-yet-effective UNL ingestion MUST be rejected.
        prop_assert!(verifier.ingest_unl(&unl_json, expired_now).is_err());
        prop_assert!(verifier.ingest_unl(&unl_json, early_now).is_err());

        // Active window ingestion succeeds.
        verifier.ingest_unl(&unl_json, effective).unwrap();
        prop_assert!(!verifier.is_unl_expired(effective));
        prop_assert!(!verifier.is_unl_expired(expiration - 1));
        prop_assert!(verifier.is_unl_expired(expiration));
        prop_assert!(verifier.is_unl_expired(expired_now));
        prop_assert!(verifier.is_unl_expired(early_now));
        prop_assert!(verifier.is_unl_expired(0));

        // Validation submitted after UNL expiration MUST NOT count toward quorum.
        let exp_lh = [0xEEu8; 32];
        let exp_val = make_validation_bytes(&val_e.0, &val_e.1, exp_lh, ledger_seq, expired_now);
        let exp_res = verifier.verify_validation_bytes_at(&exp_val, expired_now).unwrap();
        prop_assert!(exp_res.valid_sig);
        prop_assert!(!exp_res.on_unl);
        prop_assert_eq!(exp_res.quorum_count, 0);
        prop_assert!(!exp_res.quorum_met);
        prop_assert!(!verifier.is_quorum_validated(&exp_lh));

        // Build a valid canonical 150-byte hashed LedgerHeader.
        let mut hdr = LedgerHeader {
            ledger_seq,
            drops,
            parent_hash,
            tx_hash,
            account_hash,
            parent_close_time: effective.saturating_sub(4),
            close_time: effective,
            close_time_resolution: 10,
            close_flags: 0,
            hash: [0u8; 32],
            validated: false,
            accepted: true,
        };
        hdr.update_hash();
        let raw_hashed = hdr.encode_raw(true);
        prop_assert_eq!(raw_hashed.len(), LEDGER_HEADER_HASHED_LEN);

        // Unmodified 150-byte header decodes cleanly.
        let decoded = decode_header_bytes(&raw_hashed).unwrap();
        prop_assert_eq!(decoded.hash, hdr.hash);

        // Truncated header (< 118 bytes) MUST be rejected by both decoder and verifier.
        prop_assert!(decode_header_bytes(&raw_hashed[..trunc_len]).is_err());
        prop_assert!(verifier.verify_ledger_header_bytes(&raw_hashed[..trunc_len]).is_err());

        // Mid-length header (119..150 bytes) and oversized header (151 bytes) MUST be rejected.
        let mid_len = LEDGER_HEADER_RAW_LEN + 1 + (trunc_len % (LEDGER_HEADER_HASHED_LEN - LEDGER_HEADER_RAW_LEN - 1));
        prop_assert!(decode_header_bytes(&raw_hashed[..mid_len]).is_err());
        let mut oversized = raw_hashed.clone();
        oversized.push(0x00);
        prop_assert!(decode_header_bytes(&oversized).is_err());
        prop_assert!(verifier.verify_ledger_header_bytes(&oversized).is_err());

        // Any single-byte tampering anywhere in the 150-byte hashed header MUST be rejected.
        let mut tampered_hdr = raw_hashed;
        tampered_hdr[tamper_pos] ^= tamper_xor;
        prop_assert!(decode_header_bytes(&tampered_hdr).is_err());
        prop_assert!(verifier.verify_ledger_header_bytes(&tampered_hdr).is_err());
    }
}
