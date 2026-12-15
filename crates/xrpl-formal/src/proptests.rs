//! Property-based tests (`proptest`) for stateful `xrpl-tx-engine` financial invariants,
//! keylet symmetry, IOU wire canonicalization, and `xrpl-bonneville` crash/compaction/recovery
//! equivalence against an in-memory reference model.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use proptest::prelude::*;
use xrpl_bonneville::{FlatState, FlatStateConfig, HashIndexMode, Key, SyncMode};
use xrpl_codec::{
    sf, Currency, Issue, LedgerEntryType, STAmount, STObject, TransactionType, K_MAX_NATIVE_N,
};
use xrpl_crypto::{AccountId, Hash256};
use xrpl_tx_engine::amendments::Rules;
use xrpl_tx_engine::error::TxEngineError;
use xrpl_tx_engine::fees::FeeSettings;
use xrpl_tx_engine::invariants::{
    AccountRootsNotDeleted, InvariantCheck, TransactionFeeCheck, XRPNotCreated,
};
use xrpl_tx_engine::keylet::Keylet;
use xrpl_tx_engine::ter::TER;
use xrpl_tx_engine::view::ReadView;

struct DummyReadView {
    rules: Rules,
    fees: FeeSettings,
}

impl DummyReadView {
    fn new() -> Self {
        Self {
            rules: Rules::default(),
            fees: FeeSettings::default(),
        }
    }
}

impl ReadView for DummyReadView {
    fn is_open(&self) -> bool {
        true
    }
    fn seq(&self) -> u32 {
        1
    }
    fn parent_close_time(&self) -> u32 {
        0
    }
    fn close_time(&self) -> u32 {
        10
    }
    fn parent_hash(&self) -> Hash256 {
        Hash256::ZERO
    }
    fn rules(&self) -> &Rules {
        &self.rules
    }
    fn fees(&self) -> &FeeSettings {
        &self.fees
    }
    fn read(&self, _keylet: &Keylet) -> Result<Option<STObject>, TxEngineError> {
        Ok(None)
    }
    fn exists(&self, _keylet: &Keylet) -> Result<bool, TxEngineError> {
        Ok(false)
    }
    fn succ(&self, _key: &Hash256, _limit: Option<&Hash256>) -> Option<Hash256> {
        None
    }
    fn tx_exists(&self, _tx_id: &Hash256) -> bool {
        false
    }
    fn tx_count(&self) -> u32 {
        0
    }
}

fn make_account_root(drops: u64) -> STObject {
    let mut sle = STObject::new();
    sle.set_u16(sf::LEDGER_ENTRY_TYPE, LedgerEntryType::AccountRoot as u16)
        .unwrap();
    sle.set_amount(sf::BALANCE, STAmount::xrp(drops).unwrap())
        .unwrap();
    sle
}

fn make_payment_tx(fee_drops: u64) -> STObject {
    let mut tx = STObject::new();
    tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment as u16)
        .unwrap();
    tx.set_amount(sf::FEE, STAmount::xrp(fee_drops).unwrap())
        .unwrap();
    tx
}

fn encode_test_header(seq: u32, root: [u8; 32]) -> Vec<u8> {
    let mut hdr = vec![0u8; 118];
    hdr[0..4].copy_from_slice(&seq.to_be_bytes());
    // account_hash lives at bytes 76..108 in the 118-byte canonical XRPL LedgerHeader
    hdr[76..108].copy_from_slice(&root);
    hdr
}

#[derive(Debug, Clone)]
enum BonnevilleOp {
    ApplyLedger {
        writes: Vec<(u8, Option<Vec<u8>>)>,
    },
    Checkpoint,
    Compact,
    Reopen,
}

fn bonneville_op_strategy() -> impl Strategy<Value = BonnevilleOp> {
    let write_entry = (
        0u8..16u8,
        prop_oneof![
            Just(None),
            prop::collection::vec(any::<u8>(), 1..=64).prop_map(Some),
        ],
    );
    prop_oneof![
        6 => prop::collection::vec(write_entry, 1..=8)
            .prop_map(|writes| BonnevilleOp::ApplyLedger { writes }),
        2 => Just(BonnevilleOp::Checkpoint),
        1 => Just(BonnevilleOp::Compact),
        2 => Just(BonnevilleOp::Reopen),
    ]
}

fn key_from_slot(slot: u8) -> Key {
    let mut k = [0u8; 32];
    k[0] = slot;
    k[31] = slot.wrapping_mul(37).wrapping_add(1);
    k
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// `XRPNotCreated` must accept a multi-account balance mutation iff exact drop conservation holds.
    #[test]
    fn prop_xrp_not_created_exact_conservation(
        a_before in 0u64..=10_000_000_000u64,
        b_before in 0u64..=10_000_000_000u64,
        c_before in 0u64..=10_000_000_000u64,
        a_after in 0u64..=10_000_000_000u64,
        b_after in 0u64..=10_000_000_000u64,
        c_after in 0u64..=10_000_000_000u64,
        fee_drops in 0u64..=1_000_000u64,
    ) {
        let view = DummyReadView::new();
        let tx = make_payment_tx(fee_drops);
        let mut chk = XRPNotCreated::default();
        chk.visit_entry(false, Some(&make_account_root(a_before)), Some(&make_account_root(a_after)));
        chk.visit_entry(false, Some(&make_account_root(b_before)), Some(&make_account_root(b_after)));
        chk.visit_entry(false, Some(&make_account_root(c_before)), Some(&make_account_root(c_after)));

        let ok = chk.finalize(&tx, TER::TesSuccess, fee_drops, &view);
        let total_before = i128::from(a_before) + i128::from(b_before) + i128::from(c_before);
        let total_after = i128::from(a_after) + i128::from(b_after) + i128::from(c_after);
        let expected = total_after - total_before == -i128::from(fee_drops);
        prop_assert_eq!(ok, expected);
    }

    /// `TransactionFeeCheck` accepts iff `paid_fee <= tx_fee && paid_fee < K_MAX_NATIVE_N`.
    #[test]
    fn prop_transaction_fee_check_bounds(
        tx_fee in 0u64..=K_MAX_NATIVE_N,
        paid_fee in 0u64..=K_MAX_NATIVE_N + 100,
    ) {
        let view = DummyReadView::new();
        let tx = make_payment_tx(tx_fee);
        let mut chk = TransactionFeeCheck;
        let ok = chk.finalize(&tx, TER::TesSuccess, paid_fee, &view);
        prop_assert_eq!(ok, paid_fee <= tx_fee && paid_fee < K_MAX_NATIVE_N);
    }

    /// `AccountRootsNotDeleted` rejects deleting an `AccountRoot` for non-AccountDelete transactions.
    #[test]
    fn prop_account_roots_not_deleted_enforced(
        drops in 0u64..=10_000_000_000u64,
        fee in 10u64..=100_000u64,
    ) {
        let view = DummyReadView::new();
        let tx = make_payment_tx(fee);
        let sle = make_account_root(drops);
        let mut chk = AccountRootsNotDeleted::default();
        chk.visit_entry(true, Some(&sle), None);
        prop_assert!(!chk.finalize(&tx, TER::TesSuccess, fee, &view));
    }

    /// `Keylet::ripple_state(a, b, c)` is symmetric in `(a, b)` for all accounts and currencies.
    #[test]
    fn prop_ripple_state_keylet_symmetry(
        a in any::<[u8; 20]>(),
        b in any::<[u8; 20]>(),
        cur in any::<[u8; 20]>(),
    ) {
        let acc_a = AccountId(a);
        let acc_b = AccountId(b);
        let currency = Currency(cur);
        prop_assert_eq!(
            Keylet::ripple_state(&acc_a, &acc_b, &currency),
            Keylet::ripple_state(&acc_b, &acc_a, &currency),
        );
    }

    /// `Keylet::amm(a, b)` is symmetric in `(a, b)` for all XRP/IOU issue pairs.
    #[test]
    fn prop_amm_keylet_symmetry(
        iss_a in any::<[u8; 20]>(),
        iss_b in any::<[u8; 20]>(),
    ) {
        let usd = Issue::iou(Currency::from_iso("USD").unwrap(), AccountId(iss_a)).unwrap();
        let eur = Issue::iou(Currency::from_iso("EUR").unwrap(), AccountId(iss_b)).unwrap();
        prop_assert_eq!(Keylet::amm(&usd, &eur), Keylet::amm(&eur, &usd));
        prop_assert_eq!(Keylet::amm(&Issue::Xrp, &usd), Keylet::amm(&usd, &Issue::Xrp));
    }

    /// Valid IOU `STAmount` values round-trip cleanly through canonical 48-byte wire encoding.
    #[test]
    fn prop_iou_amount_wire_roundtrip(
        mantissa in 1_000_000_000_000_000u64..=9_999_999_999_999_999u64,
        exponent in -96i32..=80i32,
        negative in any::<bool>(),
        issuer in any::<[u8; 20]>(),
    ) {
        let signed: i128 = if negative {
            -(mantissa as i128)
        } else {
            mantissa as i128
        };
        let amt = STAmount::iou(
            signed,
            exponent,
            Currency::from_iso("USD").unwrap(),
            AccountId(issuer),
        )
        .unwrap();
        let mut buf = Vec::new();
        amt.encode(&mut buf).unwrap();
        prop_assert_eq!(buf.len(), 48);
        let mut slice = buf.as_slice();
        let decoded = STAmount::decode(&mut slice).unwrap();
        prop_assert!(slice.is_empty());
        prop_assert_eq!(decoded, amt);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    /// `xrpl-bonneville` randomized state machine: across arbitrary sequences of ledger commits,
    /// checkpoints, compactions, and crash-reopens from disk, `FlatState` must match an in-memory
    /// `BTreeMap` reference model and pass `verify_all()`.
    #[test]
    fn prop_bonneville_matches_reference_across_reopens_and_compaction(
        ops in prop::collection::vec(bonneville_op_strategy(), 1..=20),
    ) {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "xrpl-formal-bonneville-prop-{}-{}",
            std::process::id(),
            id
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let make_cfg = || {
            let mut cfg = FlatStateConfig::new(&dir);
            cfg.sync = SyncMode::Never;
            cfg.retention = 8;
            cfg.segment_bytes = 4096;
            cfg.hash_index = HashIndexMode::Recent;
            cfg.checkpoint_every = 0;
            cfg.record_cache_capacity = 64;
            cfg
        };

        let mut store = FlatState::create(make_cfg()).unwrap();
        let mut model: BTreeMap<Key, Vec<u8>> = BTreeMap::new();
        let mut seq: u32 = 0;

        for op in ops {
            match op {
                BonnevilleOp::ApplyLedger { writes } => {
                    seq += 1;
                    // Deduplicate keys within a single ledger (last write wins), matching reference map.
                    let mut dedup: BTreeMap<Key, Option<Vec<u8>>> = BTreeMap::new();
                    for (slot, val) in writes {
                        dedup.insert(key_from_slot(slot), val);
                    }
                    let changes: Vec<(Key, Option<Vec<u8>>)> = dedup.into_iter().collect();
                    for (k, v) in &changes {
                        match v {
                            Some(bytes) => {
                                model.insert(*k, bytes.clone());
                            }
                            None => {
                                model.remove(k);
                            }
                        }
                    }
                    store
                        .apply_ledger_with_header(seq, &changes, |root| {
                            encode_test_header(seq, root)
                        })
                        .unwrap();
                }
                BonnevilleOp::Checkpoint => {
                    if seq > 0 {
                        store.checkpoint().unwrap();
                    }
                }
                BonnevilleOp::Compact => {
                    if seq > 0 {
                        let _ = store.compact().unwrap();
                    }
                }
                BonnevilleOp::Reopen => {
                    drop(store);
                    store = FlatState::open(make_cfg()).unwrap();
                }
            }

            if seq > 0 {
                prop_assert_eq!(store.latest_seq(), seq);
                let snap = store.snapshot().expect("snapshot after commit");
                for slot in 0u8..16u8 {
                    let k = key_from_slot(slot);
                    let got = snap.get(&k).unwrap();
                    prop_assert_eq!(got.as_ref(), model.get(&k));
                }
                store.verify_all().unwrap();
            }
        }

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
