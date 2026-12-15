//! End-to-end stateful property-based tests (`proptest`) for live `xrpl-tx-engine`
//! transactor execution against [`OpenView`].
//!
//! Proves XRP conservation, atomic rollback on non-applied failures (`tel*`/`tem*`/`tef*`/`ter*`),
//! bounded fee claiming on `tec*`, `OwnerCount` accounting, and zero leaked ledger entries across
//! randomized `Payment`, `TicketCreate`, `OfferCreate`, and `OfferCancel` executions.

use std::collections::BTreeSet;

use proptest::prelude::*;
use xrpl_codec::{sf, Currency, LedgerEntryType, STAmount, STArray, STObject, TransactionType};
use xrpl_crypto::{AccountId, AccountPrivateKey, Hash256, HashPrefix, KeyType, PublicKey, Seed};
use xrpl_tx_engine::amendments::Rules;
use xrpl_tx_engine::directory::dir_is_empty;
use xrpl_tx_engine::fees::FeeSettings;
use xrpl_tx_engine::flags::{
    ApplyFlags, ASF_DISABLE_MASTER, LSF_DISABLE_MASTER, TF_CLOSE, TF_PASSIVE, TF_SELL,
};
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

/// Deterministically derives an Ed25519 `(AccountId, PublicKey, AccountPrivateKey)` triple from a seed byte.
fn derive_account_full(seed_byte: u8) -> (AccountId, PublicKey, AccountPrivateKey) {
    let (apk, ask) = Seed::from_bytes([seed_byte; 16])
        .derive_account_keypair(KeyType::Ed25519)
        .expect("Ed25519 keypair derivation should succeed");
    (apk.account_id(), apk.0, ask)
}

/// Reads the signed IOU balance held by `holder` on the `RippleState` trustline with `issuer`.
/// Returns `None` if the trustline does not exist.
fn read_trustline_holder_balance(
    view: &OpenView,
    holder: &AccountId,
    issuer: &AccountId,
    currency: &Currency,
) -> Option<STAmount> {
    let rs = view
        .read(&Keylet::ripple_state(holder, issuer, currency))
        .unwrap()?;
    let bal = rs.get_amount(&sf::BALANCE)?;
    Some(if holder < issuer { bal } else { bal.neg() })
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

/// Asserts that no ledger entries were leaked beyond `initial_keys`, allowing at most empty
/// root `DirectoryNode` entries for `accounts` (rippled keeps empty root owner directories
/// when `owner_dir_remove(..., keep_root = true)` is used by Escrow/Check/PayChannel).
fn assert_no_leaked_entries(
    view: &OpenView,
    initial_keys: &BTreeSet<Hash256>,
    accounts: &[AccountId],
) -> Result<(), proptest::test_runner::TestCaseError> {
    let allowed_dirs: BTreeSet<Hash256> = accounts
        .iter()
        .map(|a| Keylet::owner_dir(a).key)
        .collect();
    for key in collect_all_keys(view) {
        if !initial_keys.contains(&key) {
            prop_assert!(
                allowed_dirs.contains(&key),
                "unexpected leaked ledger entry key: {key:?}"
            );
        }
    }
    for acct in accounts {
        prop_assert!(
            dir_is_empty(view, &Keylet::owner_dir(acct)).unwrap(),
            "owner directory for {acct:?} must be empty after cleanup"
        );
    }
    Ok(())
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

    /// End-to-end stateful property test for live `EscrowCreate` + `EscrowFinish` / `EscrowCancel`:
    /// - Tests `FinishAfter` / `CancelAfter` time-lock enforcement (too early -> `tecNO_PERMISSION`,
    ///   expired -> `EscrowFinish` rejected, valid window -> `tesSUCCESS`), invalid `CancelAfter <= FinishAfter`
    ///   (`temBAD_EXPIRATION` atomic rollback), exact XRP conservation including escrowed drops,
    ///   `OwnerCount` increment & restoration, and zero leaked escrow SLEs.
    #[test]
    fn prop_live_escrow_create_finish_cancel_invariants(
        seed_byte in 1u8..=100u8,
        src_balance in prop_oneof![
            2 => 500_000u64..=1_500_000u64,
            5 => 1_500_001u64..=20_000_000u64,
        ],
        escrow_drops in 1u64..=5_000_000u64,
        create_time in 1_000u32..=10_000u32,
        finish_delta in 10u32..=2_000u32,
        cancel_delta in prop_oneof![
            5 => 10u32..=2_000u32,
            1 => Just(0u32), // triggers CancelAfter == FinishAfter -> temBAD_EXPIRATION
        ],
        fee_create in 10u64..=1_000u64,
        fee_settle in 10u64..=1_000u64,
        settle_mode in 0u8..=4u8,
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        view.header_mut().parent_close_time = create_time;

        let (src, src_pk) = derive_account(seed_byte);
        let (dst, dst_pk) = derive_account(seed_byte.wrapping_add(101));
        let dst_balance = 5_000_000u64;

        view.raw_insert(
            Keylet::account(&src).key,
            &create_account_root(src, src_balance, 1).unwrap(),
        )
        .unwrap();
        view.raw_insert(
            Keylet::account(&dst).key,
            &create_account_root(dst, dst_balance, 1).unwrap(),
        )
        .unwrap();

        let initial_keys = collect_all_keys(&view);
        let initial_src = read_account_snapshot(&view, &src).unwrap();
        let initial_dst = read_account_snapshot(&view, &dst).unwrap();
        let initial_total = sum_xrp_balances(&view, &[src, dst]);

        let finish_after = create_time + finish_delta;
        let cancel_after = finish_after + cancel_delta;

        let mut create_tx = STObject::new();
        create_tx
            .set_u16(sf::TRANSACTION_TYPE, TransactionType::EscrowCreate.as_u16())
            .unwrap();
        create_tx.set_account(sf::ACCOUNT, src).unwrap();
        create_tx.set_account(sf::DESTINATION, dst).unwrap();
        create_tx.set_u32(sf::SEQUENCE, 1).unwrap();
        create_tx
            .set_amount(sf::FEE, STAmount::xrp(fee_create).unwrap())
            .unwrap();
        create_tx
            .set_amount(sf::AMOUNT, STAmount::xrp(escrow_drops).unwrap())
            .unwrap();
        create_tx.set_u32(sf::FINISH_AFTER, finish_after).unwrap();
        create_tx.set_u32(sf::CANCEL_AFTER, cancel_after).unwrap();
        create_tx
            .set_vl(sf::SIGNING_PUB_KEY, src_pk.as_bytes().to_vec())
            .unwrap();

        let res_create =
            apply_transaction(&mut view, create_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

        if cancel_after <= finish_after {
            // Invalid expiration ordering must be rejected in preflight with atomic rollback.
            prop_assert_eq!(res_create.ter, TER::TemBadExpiration);
            prop_assert!(!res_create.applied);
            prop_assert_eq!(read_account_snapshot(&view, &src).unwrap(), initial_src);
            prop_assert_eq!(read_account_snapshot(&view, &dst).unwrap(), initial_dst);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
            return Ok(());
        }

        let after_create_src = read_account_snapshot(&view, &src).unwrap();
        let escrow_k = Keylet::escrow(&src, 1);

        if res_create.ter.is_tes_success() {
            prop_assert!(res_create.applied);
            prop_assert_eq!(after_create_src.owner_count, 1);
            prop_assert_eq!(after_create_src.balance, src_balance - escrow_drops - fee_create);
            prop_assert!(view.read(&escrow_k).unwrap().is_some());
            // Exact XRP conservation including escrowed drops.
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]) + u128::from(escrow_drops),
                initial_total - u128::from(fee_create)
            );

            let mut total_fees: u128 = u128::from(fee_create);
            let mut dst_seq = 1u32;

            // Helper to build EscrowFinish or EscrowCancel submitted by `dst`.
            let build_settle = |tt: TransactionType, seq: u32| {
                let mut tx = STObject::new();
                tx.set_u16(sf::TRANSACTION_TYPE, tt.as_u16()).unwrap();
                tx.set_account(sf::ACCOUNT, dst).unwrap();
                tx.set_account(sf::OWNER, src).unwrap();
                tx.set_u32(sf::OFFER_SEQUENCE, 1).unwrap();
                tx.set_u32(sf::SEQUENCE, seq).unwrap();
                tx.set_amount(sf::FEE, STAmount::xrp(fee_settle).unwrap())
                    .unwrap();
                tx.set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                    .unwrap();
                tx
            };

            let do_finish_finally = match settle_mode {
                0 => {
                    // Too early to finish -> must fail with tecNO_PERMISSION and preserve escrow.
                    view.header_mut().parent_close_time = finish_after - 1;
                    let r_early = apply_transaction(
                        &mut view,
                        build_settle(TransactionType::EscrowFinish, dst_seq),
                        ApplyFlags::PREVERIFIED_SIG,
                    )
                    .unwrap();
                    prop_assert_eq!(r_early.ter, TER::TecNoPermission);
                    prop_assert!(view.read(&escrow_k).unwrap().is_some());
                    prop_assert_eq!(read_account_snapshot(&view, &src).unwrap().owner_count, 1);
                    total_fees += u128::from(fee_settle);
                    dst_seq += 1;
                    true
                }
                1 => {
                    // Too early to cancel -> must fail with tecNO_PERMISSION and preserve escrow.
                    view.header_mut().parent_close_time = cancel_after - 1;
                    let r_early = apply_transaction(
                        &mut view,
                        build_settle(TransactionType::EscrowCancel, dst_seq),
                        ApplyFlags::PREVERIFIED_SIG,
                    )
                    .unwrap();
                    prop_assert_eq!(r_early.ter, TER::TecNoPermission);
                    prop_assert!(view.read(&escrow_k).unwrap().is_some());
                    prop_assert_eq!(read_account_snapshot(&view, &src).unwrap().owner_count, 1);
                    total_fees += u128::from(fee_settle);
                    dst_seq += 1;
                    false
                }
                2 => true,
                3 => false,
                _ => {
                    // Expired: finish after cancel_after must fail with tecNO_PERMISSION, then cancel succeeds.
                    view.header_mut().parent_close_time = cancel_after + 1;
                    let r_exp = apply_transaction(
                        &mut view,
                        build_settle(TransactionType::EscrowFinish, dst_seq),
                        ApplyFlags::PREVERIFIED_SIG,
                    )
                    .unwrap();
                    prop_assert_eq!(r_exp.ter, TER::TecNoPermission);
                    prop_assert!(view.read(&escrow_k).unwrap().is_some());
                    total_fees += u128::from(fee_settle);
                    dst_seq += 1;
                    false
                }
            };

            let res_final = if do_finish_finally {
                view.header_mut().parent_close_time = finish_after + 1;
                apply_transaction(
                    &mut view,
                    build_settle(TransactionType::EscrowFinish, dst_seq),
                    ApplyFlags::PREVERIFIED_SIG,
                )
                .unwrap()
            } else {
                view.header_mut().parent_close_time = cancel_after + 1;
                apply_transaction(
                    &mut view,
                    build_settle(TransactionType::EscrowCancel, dst_seq),
                    ApplyFlags::PREVERIFIED_SIG,
                )
                .unwrap()
            };
            prop_assert_eq!(res_final.ter, TER::TesSuccess);
            prop_assert!(res_final.applied);
            total_fees += u128::from(fee_settle);

            let final_src = read_account_snapshot(&view, &src).unwrap();
            let final_dst = read_account_snapshot(&view, &dst).unwrap();

            // Exact XRP conservation, OwnerCount restoration, and zero leaked escrow SLEs.
            prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);
            prop_assert_eq!(final_src.owner_count, 0);
            prop_assert!(view.read(&escrow_k).unwrap().is_none());
            assert_no_leaked_entries(&view, &initial_keys, &[src, dst])?;

            if do_finish_finally {
                prop_assert_eq!(final_src.balance, src_balance - escrow_drops - fee_create);
                prop_assert_eq!(
                    u128::from(final_dst.balance),
                    u128::from(dst_balance) + u128::from(escrow_drops) - (total_fees - u128::from(fee_create))
                );
            } else {
                prop_assert_eq!(final_src.balance, src_balance - fee_create);
                prop_assert_eq!(
                    u128::from(final_dst.balance),
                    u128::from(dst_balance) - (total_fees - u128::from(fee_create))
                );
            }
        } else if res_create.ter.is_tec_claim() {
            prop_assert!(res_create.applied);
            prop_assert!(after_create_src.balance <= src_balance);
            let charged = src_balance - after_create_src.balance;
            prop_assert!(charged <= fee_create);
            prop_assert_eq!(after_create_src.owner_count, 0);
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]),
                initial_total - u128::from(charged)
            );
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        } else {
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create_src, initial_src);
            prop_assert_eq!(read_account_snapshot(&view, &dst).unwrap(), initial_dst);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        }
    }

    /// End-to-end stateful property test for live `CheckCreate` + `CheckCash` / `CheckCancel`:
    /// - Verifies exact XRP conservation, `SendMax` cap enforcement (cash amount > `SendMax` rejected),
    ///   no double-cash after cash or cancel (`tecNO_ENTRY`), `OwnerCount` restoration, and zero
    ///   leaked check SLEs.
    #[test]
    fn prop_live_check_create_cash_cancel_invariants(
        seed_byte in 1u8..=100u8,
        src_balance in prop_oneof![
            2 => 500_000u64..=1_500_000u64,
            5 => 1_500_001u64..=20_000_000u64,
        ],
        send_max in prop_oneof![
            6 => 1u64..=5_000_000u64,
            1 => Just(0u64), // temBAD_AMOUNT
        ],
        cash_delta in prop_oneof![
            5 => 0i64..=0i64,
            3 => -500_000i64..=-1i64,
            2 => 1i64..=500_000i64, // exceeds SendMax -> rejected
        ],
        do_cancel in any::<bool>(),
        fee_create in 10u64..=1_000u64,
        fee_op in 10u64..=1_000u64,
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (src, src_pk) = derive_account(seed_byte);
        let (dst, dst_pk) = derive_account(seed_byte.wrapping_add(101));
        let dst_balance = 5_000_000u64;

        view.raw_insert(
            Keylet::account(&src).key,
            &create_account_root(src, src_balance, 1).unwrap(),
        )
        .unwrap();
        view.raw_insert(
            Keylet::account(&dst).key,
            &create_account_root(dst, dst_balance, 1).unwrap(),
        )
        .unwrap();

        let initial_keys = collect_all_keys(&view);
        let initial_src = read_account_snapshot(&view, &src).unwrap();
        let initial_total = sum_xrp_balances(&view, &[src, dst]);

        let mut create_tx = STObject::new();
        create_tx
            .set_u16(sf::TRANSACTION_TYPE, TransactionType::CheckCreate.as_u16())
            .unwrap();
        create_tx.set_account(sf::ACCOUNT, src).unwrap();
        create_tx.set_account(sf::DESTINATION, dst).unwrap();
        create_tx.set_u32(sf::SEQUENCE, 1).unwrap();
        create_tx
            .set_amount(sf::FEE, STAmount::xrp(fee_create).unwrap())
            .unwrap();
        create_tx
            .set_amount(sf::SEND_MAX, STAmount::xrp(send_max).unwrap())
            .unwrap();
        create_tx
            .set_vl(sf::SIGNING_PUB_KEY, src_pk.as_bytes().to_vec())
            .unwrap();

        let res_create =
            apply_transaction(&mut view, create_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
        let after_create_src = read_account_snapshot(&view, &src).unwrap();

        if send_max == 0 {
            prop_assert_eq!(res_create.ter, TER::TemBadAmount);
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create_src, initial_src);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
            return Ok(());
        }

        let check_k = Keylet::check_entry(&src, 1);

        if res_create.ter.is_tes_success() {
            prop_assert!(res_create.applied);
            prop_assert_eq!(after_create_src.owner_count, 1);
            prop_assert!(view.read(&check_k).unwrap().is_some());
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]),
                initial_total - u128::from(fee_create)
            );

            let cash_amt = (i128::from(send_max) + i128::from(cash_delta)).max(1) as u64;
            let mut total_fees = u128::from(fee_create);
            let mut dst_seq = 1u32;

            if do_cancel {
                let mut cancel_tx = STObject::new();
                cancel_tx
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::CheckCancel.as_u16())
                    .unwrap();
                cancel_tx.set_account(sf::ACCOUNT, dst).unwrap();
                cancel_tx.set_u32(sf::SEQUENCE, dst_seq).unwrap();
                cancel_tx
                    .set_amount(sf::FEE, STAmount::xrp(fee_op).unwrap())
                    .unwrap();
                cancel_tx.set_h256(sf::CHECK_ID, check_k.key).unwrap();
                cancel_tx
                    .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                    .unwrap();

                let res_cancel =
                    apply_transaction(&mut view, cancel_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_cancel.ter, TER::TesSuccess);
                total_fees += u128::from(fee_op);
                dst_seq += 1;

                prop_assert_eq!(read_account_snapshot(&view, &src).unwrap().owner_count, 0);
                prop_assert!(view.read(&check_k).unwrap().is_none());
                assert_no_leaked_entries(&view, &initial_keys, &[src, dst])?;
                prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);

                // Attempt to cash a cancelled check -> must fail with tecNO_ENTRY.
                let mut replay_cash = STObject::new();
                replay_cash
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::CheckCash.as_u16())
                    .unwrap();
                replay_cash.set_account(sf::ACCOUNT, dst).unwrap();
                replay_cash.set_u32(sf::SEQUENCE, dst_seq).unwrap();
                replay_cash
                    .set_amount(sf::FEE, STAmount::xrp(fee_op).unwrap())
                    .unwrap();
                replay_cash.set_h256(sf::CHECK_ID, check_k.key).unwrap();
                replay_cash
                    .set_amount(sf::AMOUNT, STAmount::xrp(send_max.min(cash_amt)).unwrap())
                    .unwrap();
                replay_cash
                    .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                    .unwrap();

                let res_replay =
                    apply_transaction(&mut view, replay_cash, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_replay.ter, TER::TecNoEntry);
                total_fees += u128::from(fee_op);
                prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);
            } else {
                let mut cash_tx = STObject::new();
                cash_tx
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::CheckCash.as_u16())
                    .unwrap();
                cash_tx.set_account(sf::ACCOUNT, dst).unwrap();
                cash_tx.set_u32(sf::SEQUENCE, dst_seq).unwrap();
                cash_tx
                    .set_amount(sf::FEE, STAmount::xrp(fee_op).unwrap())
                    .unwrap();
                cash_tx.set_h256(sf::CHECK_ID, check_k.key).unwrap();
                cash_tx
                    .set_amount(sf::AMOUNT, STAmount::xrp(cash_amt).unwrap())
                    .unwrap();
                cash_tx
                    .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                    .unwrap();

                let res_cash =
                    apply_transaction(&mut view, cash_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
                dst_seq += 1;

                if cash_amt > send_max {
                    // SendMax cap must never be exceeded.
                    prop_assert!(!res_cash.ter.is_tes_success());
                }

                if res_cash.ter.is_tes_success() {
                    prop_assert!(cash_amt <= send_max);
                    total_fees += u128::from(fee_op);

                    let src_after = read_account_snapshot(&view, &src).unwrap();
                    let dst_after = read_account_snapshot(&view, &dst).unwrap();
                    prop_assert_eq!(src_after.balance, src_balance - fee_create - cash_amt);
                    prop_assert_eq!(dst_after.balance, dst_balance + cash_amt - fee_op);
                    prop_assert_eq!(src_after.owner_count, 0);
                    prop_assert!(view.read(&check_k).unwrap().is_none());
                    assert_no_leaked_entries(&view, &initial_keys, &[src, dst])?;
                    prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);

                    // No double-cash: a second CheckCash for the same check_id must fail with tecNO_ENTRY.
                    let mut double_cash = STObject::new();
                    double_cash
                        .set_u16(sf::TRANSACTION_TYPE, TransactionType::CheckCash.as_u16())
                        .unwrap();
                    double_cash.set_account(sf::ACCOUNT, dst).unwrap();
                    double_cash.set_u32(sf::SEQUENCE, dst_seq).unwrap();
                    double_cash
                        .set_amount(sf::FEE, STAmount::xrp(fee_op).unwrap())
                        .unwrap();
                    double_cash.set_h256(sf::CHECK_ID, check_k.key).unwrap();
                    double_cash
                        .set_amount(sf::AMOUNT, STAmount::xrp(cash_amt).unwrap())
                        .unwrap();
                    double_cash
                        .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                        .unwrap();

                    let res_double =
                        apply_transaction(&mut view, double_cash, ApplyFlags::PREVERIFIED_SIG)
                            .unwrap();
                    prop_assert_eq!(res_double.ter, TER::TecNoEntry);
                    total_fees += u128::from(fee_op);
                    prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);
                    prop_assert_eq!(
                        read_account_snapshot(&view, &src).unwrap().balance,
                        src_after.balance
                    );
                } else if res_cash.ter.is_tec_claim() {
                    total_fees += u128::from(fee_op);
                    prop_assert!(view.read(&check_k).unwrap().is_some());
                    prop_assert_eq!(read_account_snapshot(&view, &src).unwrap().owner_count, 1);
                    prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);
                }
            }
        } else if res_create.ter.is_tec_claim() {
            prop_assert!(res_create.applied);
            let charged = src_balance - after_create_src.balance;
            prop_assert!(charged <= fee_create);
            prop_assert_eq!(after_create_src.owner_count, 0);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        } else {
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create_src, initial_src);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        }
    }

    /// End-to-end stateful property test for live `TrustSet` + IOU `Payment`:
    /// - Verifies trustline limit enforcement (payment > limit rejected), exact XRP fee
    ///   conservation, IOU net balance conservation between holder and issuer (including
    ///   return payment), and atomic rollback on `tem*` / unchanged IOU state on `tecPATH_DRY`.
    #[test]
    fn prop_live_trust_set_and_iou_payment_invariants(
        seed_byte in 1u8..=100u8,
        holder_balance in prop_oneof![
            2 => 500_000u64..=1_500_000u64,
            5 => 1_500_001u64..=20_000_000u64,
        ],
        limit_val in prop_oneof![
            6 => 1i128..=10_000i128,
            1 => Just(-100i128), // temBAD_LIMIT
        ],
        pay_val in prop_oneof![
            5 => 1i128..=15_000i128,
            1 => Just(0i128),
            1 => Just(-50i128),
        ],
        return_frac_pct in 1i128..=100i128,
        fee_ts in 10u64..=1_000u64,
        fee_pay in 10u64..=1_000u64,
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (issuer, issuer_pk) = derive_account(seed_byte);
        let (holder, holder_pk) = derive_account(seed_byte.wrapping_add(101));
        let usd = Currency::from_iso("USD").unwrap();
        let issuer_balance = 100_000_000u64;

        view.raw_insert(
            Keylet::account(&issuer).key,
            &create_account_root(issuer, issuer_balance, 1).unwrap(),
        )
        .unwrap();
        view.raw_insert(
            Keylet::account(&holder).key,
            &create_account_root(holder, holder_balance, 1).unwrap(),
        )
        .unwrap();

        let initial_keys = collect_all_keys(&view);
        let initial_holder = read_account_snapshot(&view, &holder).unwrap();
        let initial_total_xrp = sum_xrp_balances(&view, &[issuer, holder]);

        let limit_amt = STAmount::iou(limit_val, 0, usd, issuer).unwrap();
        let mut ts_tx = STObject::new();
        ts_tx
            .set_u16(sf::TRANSACTION_TYPE, TransactionType::TrustSet.as_u16())
            .unwrap();
        ts_tx.set_account(sf::ACCOUNT, holder).unwrap();
        ts_tx.set_u32(sf::SEQUENCE, 1).unwrap();
        ts_tx
            .set_amount(sf::FEE, STAmount::xrp(fee_ts).unwrap())
            .unwrap();
        ts_tx.set_amount(sf::LIMIT_AMOUNT, limit_amt).unwrap();
        ts_tx
            .set_vl(sf::SIGNING_PUB_KEY, holder_pk.as_bytes().to_vec())
            .unwrap();

        let res_ts = apply_transaction(&mut view, ts_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
        let after_ts_holder = read_account_snapshot(&view, &holder).unwrap();

        if limit_val < 0 {
            prop_assert_eq!(res_ts.ter, TER::TemBadLimit);
            prop_assert!(!res_ts.applied);
            prop_assert_eq!(after_ts_holder, initial_holder);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
            return Ok(());
        }

        if res_ts.ter.is_tes_success() {
            prop_assert!(res_ts.applied);
            prop_assert_eq!(after_ts_holder.owner_count, 1);
            prop_assert_eq!(after_ts_holder.balance, holder_balance - fee_ts);
            prop_assert_eq!(
                sum_xrp_balances(&view, &[issuer, holder]),
                initial_total_xrp - u128::from(fee_ts)
            );

            let before_pay_keys = collect_all_keys(&view);
            let before_pay_xrp = sum_xrp_balances(&view, &[issuer, holder]);
            let before_pay_iou = read_trustline_holder_balance(&view, &holder, &issuer, &usd).unwrap();
            prop_assert!(before_pay_iou.is_zero());

            let pay_amt = STAmount::iou(pay_val, 0, usd, issuer).unwrap();
            let mut pay_tx = STObject::new();
            pay_tx
                .set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment.as_u16())
                .unwrap();
            pay_tx.set_account(sf::ACCOUNT, issuer).unwrap();
            pay_tx.set_account(sf::DESTINATION, holder).unwrap();
            pay_tx.set_u32(sf::SEQUENCE, 1).unwrap();
            pay_tx
                .set_amount(sf::FEE, STAmount::xrp(fee_pay).unwrap())
                .unwrap();
            pay_tx.set_amount(sf::AMOUNT, pay_amt).unwrap();
            pay_tx
                .set_vl(sf::SIGNING_PUB_KEY, issuer_pk.as_bytes().to_vec())
                .unwrap();

            let res_pay =
                apply_transaction(&mut view, pay_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

            if pay_val <= 0 {
                // Zero or negative IOU payment must be rejected in preflight with atomic rollback.
                prop_assert!(!res_pay.applied);
                prop_assert!(res_pay.ter.is_tem_malformed());
                prop_assert_eq!(sum_xrp_balances(&view, &[issuer, holder]), before_pay_xrp);
                prop_assert_eq!(
                    read_trustline_holder_balance(&view, &holder, &issuer, &usd).unwrap(),
                    before_pay_iou
                );
                prop_assert_eq!(collect_all_keys(&view), before_pay_keys);
            } else if pay_val > limit_val {
                // Trustline limit must be strictly enforced (cannot succeed above limit).
                prop_assert!(!res_pay.ter.is_tes_success());
                prop_assert!(res_pay.ter.is_tec_claim());
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[issuer, holder]),
                    before_pay_xrp - u128::from(fee_pay)
                );
                prop_assert_eq!(
                    read_trustline_holder_balance(&view, &holder, &issuer, &usd).unwrap(),
                    before_pay_iou
                );
            } else {
                prop_assert_eq!(res_pay.ter, TER::TesSuccess);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[issuer, holder]),
                    before_pay_xrp - u128::from(fee_pay)
                );
                let holder_iou =
                    read_trustline_holder_balance(&view, &holder, &issuer, &usd).unwrap();
                let issuer_iou =
                    read_trustline_holder_balance(&view, &issuer, &holder, &usd).unwrap();
                let expected = STAmount::iou(pay_val, 0, usd, AccountId::NO_ACCOUNT).unwrap();
                prop_assert_eq!(holder_iou, expected);
                // Net IOU balance conservation: holder + issuer == 0.
                prop_assert_eq!(holder_iou.add(&issuer_iou).unwrap().signum(), 0);

                // Send a return IOU payment from holder back to issuer and verify conservation.
                let ret_val = ((pay_val * return_frac_pct) / 100).max(1);
                let ret_amt = STAmount::iou(ret_val, 0, usd, issuer).unwrap();
                let mut ret_tx = STObject::new();
                ret_tx
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment.as_u16())
                    .unwrap();
                ret_tx.set_account(sf::ACCOUNT, holder).unwrap();
                ret_tx.set_account(sf::DESTINATION, issuer).unwrap();
                ret_tx.set_u32(sf::SEQUENCE, 2).unwrap();
                ret_tx
                    .set_amount(sf::FEE, STAmount::xrp(fee_pay).unwrap())
                    .unwrap();
                ret_tx.set_amount(sf::AMOUNT, ret_amt).unwrap();
                ret_tx
                    .set_vl(sf::SIGNING_PUB_KEY, holder_pk.as_bytes().to_vec())
                    .unwrap();

                let before_ret_xrp = sum_xrp_balances(&view, &[issuer, holder]);
                let res_ret =
                    apply_transaction(&mut view, ret_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_ret.ter, TER::TesSuccess);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[issuer, holder]),
                    before_ret_xrp - u128::from(fee_pay)
                );
                let final_holder_iou =
                    read_trustline_holder_balance(&view, &holder, &issuer, &usd).unwrap();
                let final_issuer_iou =
                    read_trustline_holder_balance(&view, &issuer, &holder, &usd).unwrap();
                let expected_rem =
                    STAmount::iou(pay_val - ret_val, 0, usd, AccountId::NO_ACCOUNT).unwrap();
                prop_assert_eq!(final_holder_iou, expected_rem);
                prop_assert_eq!(final_holder_iou.add(&final_issuer_iou).unwrap().signum(), 0);
            }
        } else if res_ts.ter.is_tec_claim() {
            prop_assert!(res_ts.applied);
            let charged = holder_balance - after_ts_holder.balance;
            prop_assert!(charged <= fee_ts);
            prop_assert_eq!(after_ts_holder.owner_count, 0);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        } else {
            prop_assert!(!res_ts.applied);
            prop_assert_eq!(after_ts_holder, initial_holder);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        }
    }

    /// End-to-end stateful property test for `AccountSet` (`asfDisableMaster`), `SetRegularKey`,
    /// and `SignerListSet`:
    /// - `asfDisableMaster` MUST be rejected (`tecNO_ALTERNATIVE_KEY`) when neither a regular key
    ///   nor a signer list exists.
    /// - `SignerListSet` validates `SignerQuorum` (`<= total_weight`), positive weights, and
    ///   no self-signers (atomic rollback on `tem*`), and tracks `OwnerCount` accurately.
    /// - Once `lsfDisableMaster` is set, removing the sole remaining auth method is rejected with
    ///   `tecNO_ALTERNATIVE_KEY`.
    #[test]
    fn prop_live_account_auth_set_regular_key_and_signer_list(
        seed_byte in 1u8..=80u8,
        acct_balance in prop_oneof![
            2 => 500_000u64..=1_100_000u64,
            5 => 1_500_000u64..=20_000_000u64,
        ],
        w1 in prop_oneof![
            5 => 1u16..=5u16,
            1 => Just(0u16), // temBAD_WEIGHT
        ],
        w2 in 1u16..=5u16,
        quorum_delta in prop_oneof![
            4 => 0i32..=0i32,
            2 => -2i32..=-1i32,
            2 => 1i32..=3i32, // quorum > w1 + w2 -> temBAD_QUORUM
        ],
        include_self_signer in prop_oneof![5 => Just(false), 1 => Just(true)],
        reg_key_mode in 0u8..=2u8, // 0 = none, 1 = valid reg key, 2 = self reg key (temBAD_REGKEY)
        fee in 10u64..=500u64,
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (acct, acct_pk) = derive_account(seed_byte);
        let (reg_acct, reg_pk) = derive_account(seed_byte.wrapping_add(81));
        let (s1, _) = derive_account(seed_byte.wrapping_add(121));
        let (s2, _) = derive_account(seed_byte.wrapping_add(161));

        view.raw_insert(
            Keylet::account(&acct).key,
            &create_account_root(acct, acct_balance, 1).unwrap(),
        )
        .unwrap();

        let initial_keys = collect_all_keys(&view);
        let mut seq = 1u32;

        // Step 1: Attempting asfDisableMaster with no regular key and no signer list MUST fail.
        let mut disable_early = STObject::new();
        disable_early
            .set_u16(sf::TRANSACTION_TYPE, TransactionType::AccountSet.as_u16())
            .unwrap();
        disable_early.set_account(sf::ACCOUNT, acct).unwrap();
        disable_early.set_u32(sf::SEQUENCE, seq).unwrap();
        disable_early
            .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
            .unwrap();
        disable_early
            .set_u32(sf::SET_FLAG, ASF_DISABLE_MASTER)
            .unwrap();
        disable_early
            .set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec())
            .unwrap();

        let res_early =
            apply_transaction(&mut view, disable_early, ApplyFlags::PREVERIFIED_SIG).unwrap();
        prop_assert_eq!(res_early.ter, TER::TecNoAlternativeKey);
        seq += 1;
        let acct_sle = view.read(&Keylet::account(&acct)).unwrap().unwrap();
        prop_assert!(!acct_sle.is_flag(LSF_DISABLE_MASTER));

        // Step 2: SignerListSet with randomized weights, quorum, and optional self-signer.
        let total_weight = i32::from(w1) + i32::from(w2);
        let quorum = (total_weight + quorum_delta).max(1) as u32;
        let mut arr = STArray::new();
        let mut e1 = STObject::new();
        e1.set_account(sf::ACCOUNT, if include_self_signer { acct } else { s1 })
            .unwrap();
        e1.set_u16(sf::SIGNER_WEIGHT, w1).unwrap();
        arr.push(sf::SIGNER_ENTRY, e1).unwrap();
        let mut e2 = STObject::new();
        e2.set_account(sf::ACCOUNT, s2).unwrap();
        e2.set_u16(sf::SIGNER_WEIGHT, w2).unwrap();
        arr.push(sf::SIGNER_ENTRY, e2).unwrap();

        let mut sl_tx = STObject::new();
        sl_tx
            .set_u16(sf::TRANSACTION_TYPE, TransactionType::SignerListSet.as_u16())
            .unwrap();
        sl_tx.set_account(sf::ACCOUNT, acct).unwrap();
        sl_tx.set_u32(sf::SEQUENCE, seq).unwrap();
        sl_tx
            .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
            .unwrap();
        sl_tx.set_u32(sf::SIGNER_QUORUM, quorum).unwrap();
        sl_tx.set_array(sf::SIGNER_ENTRIES, arr).unwrap();
        sl_tx
            .set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec())
            .unwrap();

        let before_sl_snap = read_account_snapshot(&view, &acct).unwrap();
        let before_sl_keys = collect_all_keys(&view);
        let res_sl = apply_transaction(&mut view, sl_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

        let mut has_signer_list = false;
        if w1 == 0 || include_self_signer || u64::from(quorum) > u64::from(w1) + u64::from(w2) {
            prop_assert!(res_sl.ter.is_tem_malformed());
            prop_assert!(!res_sl.applied);
            prop_assert_eq!(read_account_snapshot(&view, &acct).unwrap(), before_sl_snap);
            prop_assert_eq!(collect_all_keys(&view), before_sl_keys);
        } else if res_sl.ter.is_tes_success() {
            has_signer_list = true;
            seq += 1;
            let snap = read_account_snapshot(&view, &acct).unwrap();
            prop_assert_eq!(snap.owner_count, 1);
            prop_assert_eq!(snap.balance, before_sl_snap.balance - fee);
            prop_assert!(view.read(&Keylet::signers(&acct)).unwrap().is_some());
        } else if res_sl.ter.is_tec_claim() {
            seq += 1;
            let snap = read_account_snapshot(&view, &acct).unwrap();
            prop_assert_eq!(snap.owner_count, 0);
            prop_assert!(view.read(&Keylet::signers(&acct)).unwrap().is_none());
        }

        // Step 3: Optional SetRegularKey (valid or self -> temBAD_REGKEY).
        let mut has_reg_key = false;
        if reg_key_mode != 0 {
            let target_rk = if reg_key_mode == 1 { reg_acct } else { acct };
            let mut rk_tx = STObject::new();
            rk_tx
                .set_u16(sf::TRANSACTION_TYPE, TransactionType::SetRegularKey.as_u16())
                .unwrap();
            rk_tx.set_account(sf::ACCOUNT, acct).unwrap();
            rk_tx.set_u32(sf::SEQUENCE, seq).unwrap();
            rk_tx
                .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                .unwrap();
            rk_tx.set_account(sf::REGULAR_KEY, target_rk).unwrap();
            rk_tx
                .set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec())
                .unwrap();

            let before_rk = read_account_snapshot(&view, &acct).unwrap();
            let res_rk = apply_transaction(&mut view, rk_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            if reg_key_mode == 2 {
                prop_assert_eq!(res_rk.ter, TER::TemBadRegKey);
                prop_assert!(!res_rk.applied);
                prop_assert_eq!(read_account_snapshot(&view, &acct).unwrap(), before_rk);
            } else {
                prop_assert_eq!(res_rk.ter, TER::TesSuccess);
                has_reg_key = true;
                seq += 1;
                prop_assert_eq!(
                    read_account_snapshot(&view, &acct).unwrap().balance,
                    before_rk.balance - fee
                );
            }
        }

        // Step 4: If at least one alternative key exists, asfDisableMaster must succeed,
        // and removing the sole alternative key while master is disabled must be rejected.
        if has_signer_list || has_reg_key {
            let mut dis_tx = STObject::new();
            dis_tx
                .set_u16(sf::TRANSACTION_TYPE, TransactionType::AccountSet.as_u16())
                .unwrap();
            dis_tx.set_account(sf::ACCOUNT, acct).unwrap();
            dis_tx.set_u32(sf::SEQUENCE, seq).unwrap();
            dis_tx
                .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                .unwrap();
            dis_tx.set_u32(sf::SET_FLAG, ASF_DISABLE_MASTER).unwrap();
            dis_tx
                .set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec())
                .unwrap();

            let res_dis =
                apply_transaction(&mut view, dis_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            prop_assert_eq!(res_dis.ter, TER::TesSuccess);
            seq += 1;
            prop_assert!(
                view.read(&Keylet::account(&acct))
                    .unwrap()
                    .unwrap()
                    .is_flag(LSF_DISABLE_MASTER)
            );

            if has_reg_key && !has_signer_list {
                // Removing the sole regular key while master is disabled -> tecNO_ALTERNATIVE_KEY.
                let mut clear_rk = STObject::new();
                clear_rk
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::SetRegularKey.as_u16())
                    .unwrap();
                clear_rk.set_account(sf::ACCOUNT, acct).unwrap();
                clear_rk.set_u32(sf::SEQUENCE, seq).unwrap();
                clear_rk
                    .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                    .unwrap();
                clear_rk
                    .set_vl(sf::SIGNING_PUB_KEY, reg_pk.as_bytes().to_vec())
                    .unwrap();

                let res_clr =
                    apply_transaction(&mut view, clear_rk, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_clr.ter, TER::TecNoAlternativeKey);
                seq += 1;
            }

            if has_reg_key {
                // Re-enable master key via regular key, then destroy signer list if present.
                let mut reen_tx = STObject::new();
                reen_tx
                    .set_u16(sf::TRANSACTION_TYPE, TransactionType::AccountSet.as_u16())
                    .unwrap();
                reen_tx.set_account(sf::ACCOUNT, acct).unwrap();
                reen_tx.set_u32(sf::SEQUENCE, seq).unwrap();
                reen_tx
                    .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                    .unwrap();
                reen_tx
                    .set_u32(sf::CLEAR_FLAG, ASF_DISABLE_MASTER)
                    .unwrap();
                reen_tx
                    .set_vl(sf::SIGNING_PUB_KEY, reg_pk.as_bytes().to_vec())
                    .unwrap();
                let res_reen =
                    apply_transaction(&mut view, reen_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_reen.ter, TER::TesSuccess);
                seq += 1;

                if has_signer_list {
                    let mut del_sl = STObject::new();
                    del_sl
                        .set_u16(sf::TRANSACTION_TYPE, TransactionType::SignerListSet.as_u16())
                        .unwrap();
                    del_sl.set_account(sf::ACCOUNT, acct).unwrap();
                    del_sl.set_u32(sf::SEQUENCE, seq).unwrap();
                    del_sl
                        .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                        .unwrap();
                    del_sl.set_u32(sf::SIGNER_QUORUM, 0).unwrap();
                    del_sl
                        .set_vl(sf::SIGNING_PUB_KEY, acct_pk.as_bytes().to_vec())
                        .unwrap();
                    let res_del =
                        apply_transaction(&mut view, del_sl, ApplyFlags::PREVERIFIED_SIG).unwrap();
                    prop_assert_eq!(res_del.ter, TER::TesSuccess);
                    prop_assert_eq!(read_account_snapshot(&view, &acct).unwrap().owner_count, 0);
                    prop_assert!(view.read(&Keylet::signers(&acct)).unwrap().is_none());
                    prop_assert_eq!(collect_all_keys(&view), initial_keys);
                }
            }
        }
    }

    /// End-to-end stateful property test for live `PaymentChannelCreate` + `PaymentChannelFund` +
    /// `PaymentChannelClaim` (with real Ed25519 claim signatures and `tfClose`):
    /// - Verifies exact XRP conservation across create, fund, claim, and close/refund,
    ///   channel balance bounds (`0 <= Balance <= Amount`, over-claim rejected), `OwnerCount`
    ///   increment & restoration on close, and zero leaked channel SLEs.
    #[test]
    fn prop_live_paychan_create_fund_claim_invariants(
        seed_byte in 1u8..=100u8,
        src_balance in prop_oneof![
            2 => 500_000u64..=1_500_000u64,
            5 => 2_000_000u64..=25_000_000u64,
        ],
        init_amt in 100u64..=3_000_000u64,
        fund_amt in 100u64..=3_000_000u64,
        claim_pct in prop_oneof![
            6 => 1u64..=100u64,
            2 => 101u64..=150u64, // over-claim > channel Amount -> tecUNFUNDED_PAYMENT
        ],
        settle_delay in 10u32..=3_600u32,
        fee in 10u64..=1_000u64,
    ) {
        let mut view = OpenView::genesis(Rules::empty(), test_fees(), false);
        let (src, src_pk, src_sk) = derive_account_full(seed_byte);
        let (dst, dst_pk, _) = derive_account_full(seed_byte.wrapping_add(101));
        let dst_balance = 5_000_000u64;

        view.raw_insert(
            Keylet::account(&src).key,
            &create_account_root(src, src_balance, 1).unwrap(),
        )
        .unwrap();
        view.raw_insert(
            Keylet::account(&dst).key,
            &create_account_root(dst, dst_balance, 1).unwrap(),
        )
        .unwrap();

        let initial_keys = collect_all_keys(&view);
        let initial_src = read_account_snapshot(&view, &src).unwrap();
        let initial_total = sum_xrp_balances(&view, &[src, dst]);

        // Step 1: PaymentChannelCreate
        let mut create_tx = STObject::new();
        create_tx
            .set_u16(
                sf::TRANSACTION_TYPE,
                TransactionType::PaymentChannelCreate.as_u16(),
            )
            .unwrap();
        create_tx.set_account(sf::ACCOUNT, src).unwrap();
        create_tx.set_account(sf::DESTINATION, dst).unwrap();
        create_tx.set_u32(sf::SEQUENCE, 1).unwrap();
        create_tx
            .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
            .unwrap();
        create_tx
            .set_amount(sf::AMOUNT, STAmount::xrp(init_amt).unwrap())
            .unwrap();
        create_tx.set_u32(sf::SETTLE_DELAY, settle_delay).unwrap();
        create_tx
            .set_vl(sf::PUBLIC_KEY, src_pk.as_bytes().to_vec())
            .unwrap();
        create_tx
            .set_vl(sf::SIGNING_PUB_KEY, src_pk.as_bytes().to_vec())
            .unwrap();

        let res_create =
            apply_transaction(&mut view, create_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
        let after_create_src = read_account_snapshot(&view, &src).unwrap();
        let chan_k = Keylet::paychan(&src, &dst, 1);

        if res_create.ter.is_tes_success() {
            prop_assert!(res_create.applied);
            prop_assert_eq!(after_create_src.owner_count, 1);
            prop_assert!(view.read(&chan_k).unwrap().is_some());
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]) + u128::from(init_amt),
                initial_total - u128::from(fee)
            );

            let mut total_fees = u128::from(fee);
            let mut chan_amount = init_amt;
            let mut chan_balance = 0u64;

            // Step 2: PaymentChannelFund
            let mut fund_tx = STObject::new();
            fund_tx
                .set_u16(
                    sf::TRANSACTION_TYPE,
                    TransactionType::PaymentChannelFund.as_u16(),
                )
                .unwrap();
            fund_tx.set_account(sf::ACCOUNT, src).unwrap();
            fund_tx.set_u32(sf::SEQUENCE, 2).unwrap();
            fund_tx
                .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                .unwrap();
            fund_tx.set_h256(sf::CHANNEL, chan_k.key).unwrap();
            fund_tx
                .set_amount(sf::AMOUNT, STAmount::xrp(fund_amt).unwrap())
                .unwrap();
            fund_tx
                .set_vl(sf::SIGNING_PUB_KEY, src_pk.as_bytes().to_vec())
                .unwrap();

            let src_before_fund = read_account_snapshot(&view, &src).unwrap();
            let res_fund =
                apply_transaction(&mut view, fund_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            if res_fund.ter.is_tes_success() {
                chan_amount += fund_amt;
                total_fees += u128::from(fee);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[src, dst]) + u128::from(chan_amount),
                    initial_total - total_fees
                );
            } else if res_fund.ter.is_tec_claim() {
                let charged = src_before_fund.balance - read_account_snapshot(&view, &src).unwrap().balance;
                prop_assert!(charged <= fee);
                total_fees += u128::from(charged);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[src, dst]) + u128::from(chan_amount),
                    initial_total - total_fees
                );
            }

            // Step 3: PaymentChannelClaim signed by src_sk and submitted by dst
            let claim_amt = ((u128::from(chan_amount) * u128::from(claim_pct)) / 100).max(1) as u64;
            let claim_sig = src_sk
                .sign_prefixed(
                    KeyType::Ed25519,
                    HashPrefix::PaymentChannelClaim,
                    &[chan_k.key.as_bytes(), &claim_amt.to_be_bytes()],
                )
                .unwrap();

            let mut claim_tx = STObject::new();
            claim_tx
                .set_u16(
                    sf::TRANSACTION_TYPE,
                    TransactionType::PaymentChannelClaim.as_u16(),
                )
                .unwrap();
            claim_tx.set_account(sf::ACCOUNT, dst).unwrap();
            claim_tx.set_u32(sf::SEQUENCE, 1).unwrap();
            claim_tx
                .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                .unwrap();
            claim_tx.set_h256(sf::CHANNEL, chan_k.key).unwrap();
            claim_tx
                .set_amount(sf::BALANCE, STAmount::xrp(claim_amt).unwrap())
                .unwrap();
            claim_tx
                .set_amount(sf::AMOUNT, STAmount::xrp(claim_amt).unwrap())
                .unwrap();
            claim_tx
                .set_vl(sf::PUBLIC_KEY, src_pk.as_bytes().to_vec())
                .unwrap();
            claim_tx
                .set_vl(sf::SIGNATURE, claim_sig.as_bytes().to_vec())
                .unwrap();
            claim_tx
                .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                .unwrap();

            let res_claim =
                apply_transaction(&mut view, claim_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            total_fees += u128::from(fee);

            if claim_amt > chan_amount {
                prop_assert_eq!(res_claim.ter, TER::TecUnfundedPayment);
            } else {
                prop_assert_eq!(res_claim.ter, TER::TesSuccess);
                chan_balance = claim_amt;
            }
            prop_assert!(chan_balance <= chan_amount);
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]) + u128::from(chan_amount - chan_balance),
                initial_total - total_fees
            );

            // Step 4: Close channel via dst + TF_CLOSE -> immediate refund + OwnerCount restoration.
            let mut close_tx = STObject::new();
            close_tx
                .set_u16(
                    sf::TRANSACTION_TYPE,
                    TransactionType::PaymentChannelClaim.as_u16(),
                )
                .unwrap();
            close_tx.set_account(sf::ACCOUNT, dst).unwrap();
            close_tx.set_u32(sf::SEQUENCE, 2).unwrap();
            close_tx.set_u32(sf::FLAGS, TF_CLOSE).unwrap();
            close_tx
                .set_amount(sf::FEE, STAmount::xrp(fee).unwrap())
                .unwrap();
            close_tx.set_h256(sf::CHANNEL, chan_k.key).unwrap();
            close_tx
                .set_vl(sf::SIGNING_PUB_KEY, dst_pk.as_bytes().to_vec())
                .unwrap();

            let res_close =
                apply_transaction(&mut view, close_tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            prop_assert_eq!(res_close.ter, TER::TesSuccess);
            total_fees += u128::from(fee);

            prop_assert_eq!(read_account_snapshot(&view, &src).unwrap().owner_count, 0);
            prop_assert!(view.read(&chan_k).unwrap().is_none());
            assert_no_leaked_entries(&view, &initial_keys, &[src, dst])?;
            prop_assert_eq!(sum_xrp_balances(&view, &[src, dst]), initial_total - total_fees);
        } else if res_create.ter.is_tec_claim() {
            prop_assert!(res_create.applied);
            let charged = src_balance - after_create_src.balance;
            prop_assert!(charged <= fee);
            prop_assert_eq!(after_create_src.owner_count, 0);
            prop_assert_eq!(
                sum_xrp_balances(&view, &[src, dst]),
                initial_total - u128::from(charged)
            );
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        } else {
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create_src, initial_src);
            prop_assert_eq!(collect_all_keys(&view), initial_keys);
        }
    }
}
