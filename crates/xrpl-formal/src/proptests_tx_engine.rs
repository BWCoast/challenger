//! End-to-end stateful property-based tests (`proptest`) for live `xrpl-tx-engine`
//! transactor execution against [`OpenView`].
//!
//! Proves XRP conservation, atomic rollback on non-applied failures (`tel*`/`tem*`/`tef*`/`ter*`),
//! bounded fee claiming on `tec*`, `OwnerCount` accounting, and zero leaked ledger entries across
//! randomized `Payment`, `TicketCreate`, `OfferCreate`, and `OfferCancel` executions.

use std::collections::BTreeSet;

use proptest::prelude::*;
use xrpl_codec::{sf, Currency, LedgerEntryType, STAmount, STObject, TransactionType};
use xrpl_crypto::{AccountId, Hash256, KeyType, PublicKey, Seed};
use xrpl_tx_engine::amendments::Rules;
use xrpl_tx_engine::fees::FeeSettings;
use xrpl_tx_engine::flags::{ApplyFlags, TF_PASSIVE, TF_SELL};
use xrpl_tx_engine::helpers::create_account_root;
use xrpl_tx_engine::keylet::Keylet;
use xrpl_tx_engine::ter::TER;
use xrpl_tx_engine::tx::apply_transaction;
use xrpl_tx_engine::view::{OpenView, ReadView};

/// Standard fee/reserve configuration matching XRPL mainnet reserves (1 XRP base, 0.2 XRP inc).
fn test_fees() -> FeeSettings {
    FeeSettings {
        base_drops: 10,
        reserve_base_drops: 1_000_000,
        reserve_increment_drops: 200_000,
        reference_fee_units: 10,
    }
}

/// Deterministically derives an Ed25519 `(AccountId, PublicKey)` pair from a seed byte.
fn derive_account(seed_byte: u8) -> (AccountId, PublicKey) {
    let (apk, _) = Seed::from_bytes([seed_byte; 16])
        .derive_account_keypair(KeyType::Ed25519)
        .expect("Ed25519 keypair derivation should succeed");
    (apk.account_id(), apk.0)
}

/// Collects every ledger entry key currently stored in `view` via [`ReadView::succ`].
fn collect_all_keys(view: &OpenView) -> BTreeSet<Hash256> {
    let mut keys = BTreeSet::new();
    let zero = Hash256::ZERO;
    if view.exists(&Keylet::unchecked(zero)).unwrap_or(false) {
        keys.insert(zero);
    }
    let mut cursor = zero;
    while let Some(next) = view.succ(&cursor, None) {
        keys.insert(next);
        cursor = next;
    }
    keys
}

/// Snapshot of an `AccountRoot` ledger entry: `(balance_drops, sequence, owner_count, ticket_count)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AccountSnapshot {
    balance: u64,
    sequence: u32,
    owner_count: u32,
    ticket_count: u32,
}

fn read_account_snapshot(view: &OpenView, acct: &AccountId) -> Option<AccountSnapshot> {
    let sle = view.read(&Keylet::account(acct)).unwrap()?;
    let balance = match sle.get_amount(&sf::BALANCE) {
        Some(STAmount::Xrp {
            drops,
            negative: false,
        }) => drops,
        other => panic!("unexpected AccountRoot Balance: {other:?}"),
    };
    Some(AccountSnapshot {
        balance,
        sequence: sle.get_u32(&sf::SEQUENCE).unwrap_or(0),
        owner_count: sle.get_u32(&sf::OWNER_COUNT).unwrap_or(0),
        ticket_count: sle.get_u32(&sf::TICKET_COUNT).unwrap_or(0),
    })
}

/// Sums XRP balances across a deduplicated set of accounts (non-existent accounts contribute 0).
fn sum_xrp_balances(view: &OpenView, accounts: &[AccountId]) -> u128 {
    let unique: BTreeSet<AccountId> = accounts.iter().copied().collect();
    unique
        .into_iter()
        .map(|acct| u128::from(read_account_snapshot(view, &acct).map_or(0, |s| s.balance)))
        .sum()
}

/// Inserts a `RippleState` trustline between `acct` and `issuer` with `balance` held by `acct`.
fn insert_trustline(
    view: &mut OpenView,
    acct: AccountId,
    issuer: AccountId,
    currency: Currency,
    balance: STAmount,
) {
    let key = Keylet::ripple_state(&acct, &issuer, &currency).key;
    let low_is_acct = acct < issuer;
    let signed_bal = if low_is_acct { balance } else { balance.neg() };
    let mut rs = STObject::new();
    rs.set_u16(sf::LEDGER_ENTRY_TYPE, LedgerEntryType::RippleState.as_u16())
        .unwrap();
    rs.set_u32(sf::FLAGS, 0).unwrap();
    rs.set_amount(sf::BALANCE, signed_bal).unwrap();
    let limit_acct = STAmount::iou(1_000_000_000, 0, currency, acct).unwrap();
    let limit_iss = STAmount::iou(0, 0, currency, issuer).unwrap();
    if low_is_acct {
        rs.set_amount(sf::LOW_LIMIT, limit_acct).unwrap();
        rs.set_amount(sf::HIGH_LIMIT, limit_iss).unwrap();
    } else {
        rs.set_amount(sf::LOW_LIMIT, limit_iss).unwrap();
        rs.set_amount(sf::HIGH_LIMIT, limit_acct).unwrap();
    }
    view.raw_insert(key, &rs).unwrap();
}

#[derive(Debug, Clone, Copy)]
enum PaymentAmountCase {
    Positive(u64),
    Zero,
    Negative(u64),
}

#[derive(Debug, Clone, Copy)]
enum FeeCase {
    Normal(u64),
    TooLow(u64),
    ExceedsBalance(u64),
    Negative(u64),
}

fn payment_amount_strategy() -> impl Strategy<Value = PaymentAmountCase> {
    prop_oneof![
        6 => (1u64..=15_000_000u64).prop_map(PaymentAmountCase::Positive),
        1 => Just(PaymentAmountCase::Zero),
        1 => (1u64..=1_000_000u64).prop_map(PaymentAmountCase::Negative),
    ]
}

fn fee_case_strategy() -> impl Strategy<Value = FeeCase> {
    prop_oneof![
        6 => (10u64..=5_000u64).prop_map(FeeCase::Normal),
        1 => (0u64..=9u64).prop_map(FeeCase::TooLow),
        1 => (1u64..=100_000u64).prop_map(FeeCase::ExceedsBalance),
        1 => (1u64..=1_000u64).prop_map(FeeCase::Negative),
    ]
}

proptest! {
    /// End-to-end stateful property test for live `Payment` transactor execution:
    /// - `tesSUCCESS`: exact XRP conservation (`sum(after) == sum(before) - fee_drops`),
    ///   sender sequence increments by 1, exact debit/credit transfer.
    /// - `tef*`/`tem*`/`ter*`/`tel*`: zero state diff (atomic rollback of balances, sequences,
    ///   and ledger entry key set).
    /// - `tec*`: fee charged is `<= tx.Fee`, total XRP decreases by exact fee charged (zero XRP
    ///   created), and no unintended balance transfer occurred.
    #[test]
    fn prop_live_payment_xrp_conservation_and_atomic_rollback(
        src_seed in 1u8..=100u8,
        dst_mode in 0u8..=2u8,
        src_balance in prop_oneof![
            1 => 0u64..=50u64,
            2 => 51u64..=2_000_000u64,
            4 => 2_000_001u64..=20_000_000u64,
        ],
        dst_balance in 0u64..=10_000_000u64,
        src_seq in 1u32..=100u32,
        seq_delta in prop_oneof![
            5 => Just(0i32),
            1 => Just(-1i32),
            1 => Just(1i32),
        ],
        amount_case in payment_amount_strategy(),
        fee_case in fee_case_strategy(),
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (src, src_pk) = derive_account(src_seed);
        let (other_dst, _) = derive_account(src_seed.wrapping_add(101));
        let dst = if dst_mode == 2 { src } else { other_dst };

        let src_sle = create_account_root(src, src_balance, src_seq).unwrap();
        view.raw_insert(Keylet::account(&src).key, &src_sle).unwrap();

        if dst_mode == 0 {
            let dst_sle = create_account_root(dst, dst_balance, 1).unwrap();
            view.raw_insert(Keylet::account(&dst).key, &dst_sle).unwrap();
        }

        let before_keys = collect_all_keys(&view);
        let src_before = read_account_snapshot(&view, &src);
        let dst_before = read_account_snapshot(&view, &dst);
        let total_before = sum_xrp_balances(&view, &[src, dst]);

        let tx_seq = (i64::from(src_seq) + i64::from(seq_delta)).max(0) as u32;
        let (fee_amount, fee_drops_opt) = match fee_case {
            FeeCase::Normal(f) => (STAmount::xrp(f).unwrap(), Some(f)),
            FeeCase::TooLow(f) => (STAmount::xrp(f).unwrap(), Some(f)),
            FeeCase::ExceedsBalance(extra) => {
                let f = src_balance.saturating_add(extra);
                (STAmount::xrp(f).unwrap(), Some(f))
            }
            FeeCase::Negative(f) => (STAmount::Xrp { drops: f, negative: true }, None),
        };
        let (pay_amount, pay_drops_opt) = match amount_case {
            PaymentAmountCase::Positive(a) => (STAmount::xrp(a).unwrap(), Some(a)),
            PaymentAmountCase::Zero => (STAmount::zero_xrp(), Some(0)),
            PaymentAmountCase::Negative(a) => (STAmount::Xrp { drops: a, negative: true }, None),
        };

        let mut tx = STObject::new();
        tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment.as_u16()).unwrap();
        tx.set_account(sf::ACCOUNT, src).unwrap();
        tx.set_account(sf::DESTINATION, dst).unwrap();
        tx.set_u32(sf::SEQUENCE, tx_seq).unwrap();
        tx.set_amount(sf::FEE, fee_amount).unwrap();
        tx.set_amount(sf::AMOUNT, pay_amount).unwrap();
        tx.set_vl(sf::SIGNING_PUB_KEY, src_pk.as_bytes().to_vec()).unwrap();

        let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

        let after_keys = collect_all_keys(&view);
        let src_after = read_account_snapshot(&view, &src);
        let dst_after = read_account_snapshot(&view, &dst);
        let total_after = sum_xrp_balances(&view, &[src, dst]);

        if res.ter.is_tes_success() {
            prop_assert!(res.applied);
            let fee_drops = fee_drops_opt.expect("tesSUCCESS requires non-negative fee");
            let pay_drops = pay_drops_opt.expect("tesSUCCESS requires positive amount");
            prop_assert!(pay_drops > 0);
            prop_assert_ne!(src, dst, "XRP self-payment must not succeed");

            // Exact XRP conservation: sum(after) == sum(before) - fee_drops
            prop_assert_eq!(total_after, total_before - u128::from(fee_drops));

            let s_after = src_after.expect("sender must exist");
            let d_after = dst_after.expect("destination must exist after tesSUCCESS");
            prop_assert_eq!(s_after.sequence, src_seq + 1);
            prop_assert_eq!(s_after.balance, src_balance - pay_drops - fee_drops);
            prop_assert_eq!(d_after.balance, dst_before.map_or(0, |d| d.balance) + pay_drops);
        } else if res.ter.is_tec_claim() {
            prop_assert!(res.applied);
            let fee_drops = fee_drops_opt.expect("tec* requires non-negative fee");
            let s_after = src_after.expect("sender must exist");

            // Fee claimed must be <= tx.Fee and total XRP decreases by exact fee charged.
            prop_assert!(s_after.balance <= src_balance);
            let fee_charged = src_balance - s_after.balance;
            prop_assert!(fee_charged <= fee_drops);
            prop_assert_eq!(total_after, total_before - u128::from(fee_charged));
            prop_assert_eq!(s_after.sequence, src_seq + 1);

            // No unintended transfer or account creation on tec*.
            prop_assert_eq!(dst_after, dst_before);
            prop_assert_eq!(after_keys, before_keys);
        } else {
            // tel* / tem* / tef* / ter*: zero state diff (atomic rollback).
            prop_assert!(!res.applied);
            prop_assert_eq!(src_after, src_before);
            prop_assert_eq!(dst_after, dst_before);
            prop_assert_eq!(total_after, total_before);
            prop_assert_eq!(after_keys, before_keys);
        }
    }

    /// End-to-end stateful property test for live `TicketCreate` execution:
    /// - Valid counts (`1..=250`), invalid counts (`0`, `>250`), insufficient reserve, and
    ///   invalid sequence/fee cases.
    /// - Asserts exact XRP conservation, `OwnerCount` increases by exact tickets created on
    ///   `tesSUCCESS`, every ticket SLE exists, and atomic rollback on failure.
    #[test]
    fn prop_live_ticket_create_and_owner_count_invariant(
        seed_byte in 1u8..=100u8,
        initial_balance in prop_oneof![
            2 => 0u64..=1_500_000u64,
            3 => 1_500_001u64..=10_000_000u64,
            3 => 10_000_001u64..=80_000_000u64,
        ],
        initial_seq in 1u32..=1_000u32,
        seq_delta in prop_oneof![
            5 => Just(0i32),
            1 => Just(-1i32),
            1 => Just(1i32),
        ],
        ticket_count in prop_oneof![
            1 => Just(0u32),
            4 => 1u32..=10u32,
            2 => 11u32..=64u32,
            1 => 65u32..=250u32,
            1 => 251u32..=300u32,
            1 => Just(u32::MAX),
        ],
        fee_drops in prop_oneof![
            1 => 0u64..=9u64,
            6 => 10u64..=5_000u64,
        ],
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (acct, acct_pk) = derive_account(seed_byte);

        let sle = create_account_root(acct, initial_balance, initial_seq).unwrap();
        view.raw_insert(Keylet::account(&acct).key, &sle).unwrap();

        let before_keys = collect_all_keys(&view);
        let acct_before = read_account_snapshot(&view, &acct);

        let tx_seq = (i64::from(initial_seq) + i64::from(seq_delta)).max(0) as u32;
        let mut tx = STObject::new();
        tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::TicketCreate.as_u16()).unwrap();
        tx.set_account(sf::ACCOUNT, acct).unwrap();
        tx.set_u32(sf::SEQUENCE, tx_seq).unwrap();
        tx.set_amount(sf::FEE, STAmount::xrp(fee_drops).unwrap()).unwrap();
        tx.set_u32(sf::TICKET_COUNT, ticket_count).unwrap();
        tx.set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec()).unwrap();

        let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

        let after_keys = collect_all_keys(&view);
        let acct_after = read_account_snapshot(&view, &acct);

        if res.ter.is_tes_success() {
            prop_assert!(res.applied);
            prop_assert!((1..=250).contains(&ticket_count));
            let after = acct_after.expect("account must exist");

            // Exact XRP conservation, OwnerCount, TicketCount, and Sequence advancement.
            prop_assert_eq!(after.balance, initial_balance - fee_drops);
            prop_assert_eq!(after.owner_count, ticket_count);
            prop_assert_eq!(after.ticket_count, ticket_count);
            prop_assert_eq!(after.sequence, initial_seq + 1 + ticket_count);

            // Every created ticket must exist in the ledger.
            for i in 0..ticket_count {
                let ticket_seq = initial_seq + 1 + i;
                prop_assert!(
                    view.read(&Keylet::ticket(&acct, ticket_seq)).unwrap().is_some(),
                    "missing ticket SLE for seq {ticket_seq}"
                );
            }
        } else if res.ter.is_tec_claim() {
            prop_assert!(res.applied);
            let after = acct_after.expect("account must exist");
            prop_assert!(after.balance <= initial_balance);
            let fee_charged = initial_balance - after.balance;
            prop_assert!(fee_charged <= fee_drops);
            prop_assert_eq!(after.owner_count, 0);
            prop_assert_eq!(after.ticket_count, 0);
            prop_assert_eq!(after.sequence, initial_seq + 1);
            prop_assert_eq!(after_keys, before_keys);
        } else {
            // tel* / tem* / tef* / ter*: atomic rollback.
            prop_assert!(!res.applied);
            prop_assert_eq!(acct_after, acct_before);
            prop_assert_eq!(after_keys, before_keys);
        }
    }

    /// End-to-end stateful property test for live `OfferCreate` followed by `OfferCancel`:
    /// - Exercises both XRP-for-IOU and IOU-for-XRP offers across sufficient and insufficient
    ///   reserves and offer flags (`0`, `TF_PASSIVE`, `TF_SELL`).
    /// - Asserts exact XRP conservation across both transactions, `OwnerCount` returns to its
    ///   initial value after `OfferCancel`, and zero leaked ledger entries (offer SLE, owner
    ///   directory, and book directory are all cleaned up).
    #[test]
    fn prop_live_offer_create_and_cancel_invariants(
        seed_byte in 1u8..=100u8,
        sell_xrp in any::<bool>(),
        acct_balance in prop_oneof![
            2 => 500_000u64..=1_500_000u64,
            5 => 1_500_001u64..=20_000_000u64,
        ],
        xrp_drops in 1u64..=5_000_000u64,
        iou_mantissa in 1u64..=1_000_000u64,
        iou_exp in -4i32..=2i32,
        fee_create in 10u64..=2_000u64,
        fee_cancel in 10u64..=2_000u64,
        offer_flags in prop_oneof![
            Just(0u32),
            Just(TF_PASSIVE),
            Just(TF_SELL),
        ],
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (acct, acct_pk) = derive_account(seed_byte);
        let (gw, _) = derive_account(seed_byte.wrapping_add(101));
        let usd = Currency::from_iso("USD").unwrap();

        let gw_sle = create_account_root(gw, 100_000_000, 1).unwrap();
        view.raw_insert(Keylet::account(&gw).key, &gw_sle).unwrap();

        let mut acct_sle = create_account_root(acct, acct_balance, 1).unwrap();
        if !sell_xrp {
            acct_sle.set_u32(sf::OWNER_COUNT, 1).unwrap();
        }
        view.raw_insert(Keylet::account(&acct).key, &acct_sle).unwrap();

        if !sell_xrp {
            insert_trustline(
                &mut view,
                acct,
                gw,
                usd,
                STAmount::iou(10_000_000_000, 0, usd, AccountId::NO_ACCOUNT).unwrap(),
            );
        }

        let initial_keys = collect_all_keys(&view);
        let initial_snap = read_account_snapshot(&view, &acct).unwrap();
        let initial_total_xrp = sum_xrp_balances(&view, &[gw, acct]);

        let xrp_amt = STAmount::xrp(xrp_drops).unwrap();
        let iou_amt = STAmount::iou(i128::from(iou_mantissa), iou_exp, usd, gw).unwrap();
        let (taker_gets, taker_pays) = if sell_xrp {
            (xrp_amt, iou_amt)
        } else {
            (iou_amt, xrp_amt)
        };

        let mut create_tx = STObject::new();
        create_tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::OfferCreate.as_u16()).unwrap();
        create_tx.set_account(sf::ACCOUNT, acct).unwrap();
        create_tx.set_u32(sf::SEQUENCE, 1).unwrap();
        create_tx.set_u32(sf::FLAGS, offer_flags).unwrap();
        create_tx.set_amount(sf::FEE, STAmount::xrp(fee_create).unwrap()).unwrap();
        create_tx.set_amount(sf::TAKER_GETS, taker_gets).unwrap();
        create_tx.set_amount(sf::TAKER_PAYS, taker_pays).unwrap();
        create_tx.set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec()).unwrap();

        let res_create = apply_transaction(&mut view, create_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
        let after_create_snap = read_account_snapshot(&view, &acct).unwrap();
        let total_after_create = sum_xrp_balances(&view, &[gw, acct]);

        if res_create.ter.is_tes_success() {
            prop_assert!(res_create.applied);
            prop_assert_eq!(total_after_create, initial_total_xrp - u128::from(fee_create));
            prop_assert_eq!(after_create_snap.balance, acct_balance - fee_create);
            prop_assert_eq!(after_create_snap.sequence, 2);
            prop_assert_eq!(after_create_snap.owner_count, initial_snap.owner_count + 1);
            prop_assert!(
                view.read(&Keylet::offer(&acct, 1)).unwrap().is_some(),
                "resting offer must exist after tesSUCCESS"
            );

            // Cancel the offer we just created and verify full cleanup + XRP conservation.
            let mut cancel_tx = STObject::new();
            cancel_tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::OfferCancel.as_u16()).unwrap();
            cancel_tx.set_account(sf::ACCOUNT, acct).unwrap();
            cancel_tx.set_u32(sf::SEQUENCE, 2).unwrap();
            cancel_tx.set_u32(sf::OFFER_SEQUENCE, 1).unwrap();
            cancel_tx.set_amount(sf::FEE, STAmount::xrp(fee_cancel).unwrap()).unwrap();
            cancel_tx.set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec()).unwrap();

            let res_cancel = apply_transaction(&mut view, cancel_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            prop_assert_eq!(res_cancel.ter, TER::TesSuccess);
            prop_assert!(res_cancel.applied);

            let final_snap = read_account_snapshot(&view, &acct).unwrap();
            let final_total_xrp = sum_xrp_balances(&view, &[gw, acct]);
            let final_keys = collect_all_keys(&view);

            prop_assert_eq!(
                final_total_xrp,
                initial_total_xrp - u128::from(fee_create) - u128::from(fee_cancel)
            );
            prop_assert_eq!(final_snap.balance, acct_balance - fee_create - fee_cancel);
            prop_assert_eq!(final_snap.sequence, 3);
            prop_assert_eq!(final_snap.owner_count, initial_snap.owner_count);
            prop_assert!(
                view.read(&Keylet::offer(&acct, 1)).unwrap().is_none(),
                "offer SLE must be deleted after OfferCancel"
            );
            prop_assert_eq!(
                final_keys,
                initial_keys,
                "OfferCancel must leave zero leaked ledger entries"
            );
        } else if res_create.ter.is_tec_claim() {
            prop_assert!(res_create.applied);
            prop_assert!(after_create_snap.balance <= acct_balance);
            let charged = acct_balance - after_create_snap.balance;
            prop_assert!(charged <= fee_create);
            prop_assert_eq!(total_after_create, initial_total_xrp - u128::from(charged));
            prop_assert_eq!(after_create_snap.owner_count, initial_snap.owner_count);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        } else {
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create_snap, initial_snap);
            prop_assert_eq!(total_after_create, initial_total_xrp);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        }
    }
}
