//! Extended stateful property-based tests (`proptest`) covering remaining `xrpl-tx-engine`
//! transactors and subsystems:
//! - `NFTokenMint` + `NFTokenBurn`
//! - `MPTokenIssuanceCreate` + `MPTokenIssuanceDestroy`
//! - `AMMCreate` + `AMMDeposit` + `AMMWithdraw` + `AMMVote`
//! - `DIDSet` + `DIDDelete`, `DepositPreauth`, `OracleSet` + `OracleDelete`
//! - `AccountDelete`
//! - `directory` multi-page insert/remove round-trip and `Rules` amendment invariants

use std::collections::BTreeSet;

use proptest::prelude::*;
use xrpl_codec::{
    sf, Currency, Hash192, Issue, LedgerEntryType, STAmount, STArray, STObject, TransactionType,
};
use xrpl_crypto::{AccountId, Hash256, KeyType, PublicKey, Seed};
use xrpl_tx_engine::amendments::{build_amendments_sle, feature_ids, Rules, AMENDMENTS_96};
use xrpl_tx_engine::directory::{dir_add, dir_for_each_key, dir_is_empty, dir_remove};
use xrpl_tx_engine::fees::FeeSettings;
use xrpl_tx_engine::flags::{
    ApplyFlags, LSF_DEFAULT_RIPPLE, TF_BURNABLE, TF_MPT_CAN_CLAWBACK, TF_MPT_CAN_ESCROW,
    TF_MPT_CAN_LOCK, TF_MPT_CAN_TRADE, TF_MPT_CAN_TRANSFER, TF_MPT_REQUIRE_AUTH, TF_SINGLE_ASSET,
    TF_TRANSFERABLE, TF_TWO_ASSET, TF_WITHDRAW_ALL,
};
use xrpl_tx_engine::helpers::create_account_root;
use xrpl_tx_engine::keylet::Keylet;
use xrpl_tx_engine::ter::TER;
use xrpl_tx_engine::tx::amm_math::lp_token_currency;
use xrpl_tx_engine::tx::apply_transaction;
use xrpl_tx_engine::tx::nftoken::{create_nftoken_id, find_token};
use xrpl_tx_engine::tx::oracle::K_EPOCH_OFFSET_SECS;
use xrpl_tx_engine::view::{OpenView, ReadView, Sandbox};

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
fn collect_all_keys(view: &dyn ReadView) -> BTreeSet<Hash256> {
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

/// Snapshot of an `AccountRoot` ledger entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AccountSnapshot {
    balance: u64,
    sequence: u32,
    owner_count: u32,
    minted_nftokens: u32,
    burned_nftokens: u32,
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
        minted_nftokens: sle.get_u32(&sf::MINTED_NFTOKENS).unwrap_or(0),
        burned_nftokens: sle.get_u32(&sf::BURNED_NFTOKENS).unwrap_or(0),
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
) -> Hash256 {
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
    key
}

/// Reads an account's IOU balance on its trustline with `issuer` for `currency`.
fn read_iou_balance(
    view: &OpenView,
    acct: &AccountId,
    issuer: &AccountId,
    currency: &Currency,
) -> Option<STAmount> {
    let sle = view
        .read(&Keylet::ripple_state(acct, issuer, currency))
        .unwrap()?;
    let bal = sle.get_amount(&sf::BALANCE)?;
    Some(if acct < issuer { bal } else { bal.neg() })
}

/// Builds a base transaction `STObject` with common fields populated.
fn base_tx(
    tx_type: TransactionType,
    acct: AccountId,
    pk: &PublicKey,
    seq: u32,
    fee_drops: u64,
) -> STObject {
    let mut tx = STObject::new();
    tx.set_u16(sf::TRANSACTION_TYPE, tx_type.as_u16()).unwrap();
    tx.set_account(sf::ACCOUNT, acct).unwrap();
    tx.set_u32(sf::SEQUENCE, seq).unwrap();
    tx.set_amount(sf::FEE, STAmount::xrp(fee_drops).unwrap())
        .unwrap();
    tx.set_vl(sf::SIGNING_PUB_KEY, pk.as_bytes().to_vec())
        .unwrap();
    tx
}

proptest! {
    /// 1. Randomized `NFTokenMint` + `NFTokenBurn` stateful invariants:
    /// - Exact XRP fee conservation on `tesSUCCESS` and bounded fee claiming on `tec*`.
    /// - Atomic rollback (`!res.applied`, zero state diff) on `tem*`/`tef*`/`tel*`/`ter*`.
    /// - Clean `NFTokenPage`, `MintedNFTokens`, `BurnedNFTokens`, and `OwnerCount` accounting
    ///   returning to initial state once all minted NFTs are burned.
    #[test]
    fn prop_live_nftoken_mint_and_burn_invariants(
        seed_byte in 1u8..=100u8,
        initial_balance in prop_oneof![
            1 => 500_000u64..=1_150_000u64,
            4 => 2_000_000u64..=30_000_000u64,
        ],
        initial_seq in 1u32..=500u32,
        mint_count in 1usize..=4usize,
        taxon in any::<u32>(),
        transferable in any::<bool>(),
        burnable in any::<bool>(),
        transfer_fee in prop_oneof![
            4 => Just(0u16),
            3 => 1u16..=50_000u16,
            1 => 50_001u16..=60_000u16,
        ],
        uri_len in prop_oneof![
            2 => Just(0usize),
            4 => 1usize..=64usize,
            1 => 257usize..=270usize,
        ],
        include_uri in any::<bool>(),
        fee_drops in prop_oneof![
            1 => 0u64..=9u64,
            6 => 10u64..=1_000u64,
        ],
        bogus_burn_byte in any::<u8>(),
    ) {
        let mut view = OpenView::genesis(Rules::mainnet_defaults(), test_fees(), true);
        let (acct, pk) = derive_account(seed_byte);
        let sle = create_account_root(acct, initial_balance, initial_seq).unwrap();
        view.raw_insert(Keylet::account(&acct).key, &sle).unwrap();

        let initial_keys = collect_all_keys(&view);
        let mut minted_ids: Vec<Hash256> = Vec::new();
        let mut cur_seq = initial_seq;

        let mut flags = 0u32;
        if transferable {
            flags |= TF_TRANSFERABLE;
        }
        if burnable {
            flags |= TF_BURNABLE;
        }

        for i in 0..mint_count {
            let before_keys = collect_all_keys(&view);
            let before = read_account_snapshot(&view, &acct).unwrap();

            let mut tx = base_tx(TransactionType::NFTokenMint, acct, &pk, cur_seq, fee_drops);
            tx.set_u32(sf::NFTOKEN_TAXON, taxon.wrapping_add(i as u32)).unwrap();
            if flags != 0 {
                tx.set_u32(sf::FLAGS, flags).unwrap();
            }
            if transfer_fee > 0 {
                tx.set_u16(sf::TRANSFER_FEE, transfer_fee).unwrap();
            }
            if include_uri {
                tx.set_vl(sf::URI, vec![b'a'; uri_len]).unwrap();
            }

            let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_keys = collect_all_keys(&view);
            let after = read_account_snapshot(&view, &acct).unwrap();

            if res.ter.is_tes_success() {
                prop_assert!(res.applied);
                prop_assert!(transfer_fee <= 50_000);
                if transfer_fee > 0 {
                    prop_assert!(transferable);
                }
                if include_uri {
                    prop_assert!(uri_len >= 1 && uri_len <= 256);
                }
                // Exact XRP fee conservation
                prop_assert_eq!(after.balance, before.balance - fee_drops);
                prop_assert_eq!(after.sequence, before.sequence + 1);
                prop_assert_eq!(after.minted_nftokens, before.minted_nftokens + 1);
                prop_assert_eq!(after.burned_nftokens, before.burned_nftokens);
                prop_assert!(after.owner_count >= 1);

                // Compute the deterministic NFTokenID and verify it is stored in an NFTokenPage
                let token_seq = initial_seq.wrapping_add(before.minted_nftokens);
                let nft_id = create_nftoken_id(
                    (flags & 0xFFFF) as u16,
                    transfer_fee,
                    &acct,
                    taxon.wrapping_add(i as u32),
                    token_seq,
                );
                prop_assert!(find_token(&view, &acct, &nft_id).unwrap().is_some());
                minted_ids.push(nft_id);
                cur_seq = after.sequence;
            } else if res.ter.is_tec_claim() {
                prop_assert!(res.applied);
                prop_assert!(after.balance <= before.balance);
                let fee_charged = before.balance - after.balance;
                prop_assert!(fee_charged <= fee_drops);
                prop_assert_eq!(after.sequence, before.sequence + 1);
                prop_assert_eq!(after.minted_nftokens, before.minted_nftokens);
                prop_assert_eq!(after.owner_count, before.owner_count);
                prop_assert_eq!(after_keys, before_keys);
                cur_seq = after.sequence;
            } else {
                // Atomic rollback on non-applied failure
                prop_assert!(!res.applied);
                prop_assert_eq!(after, before);
                prop_assert_eq!(after_keys, before_keys);
            }
        }

        // Attempt burning a bogus/non-existent NFTokenID (should tecNO_ENTRY or rollback if fee too low)
        {
            let before_keys = collect_all_keys(&view);
            let before = read_account_snapshot(&view, &acct).unwrap();
            let bogus_id = Hash256([bogus_burn_byte; 32]);
            if !minted_ids.contains(&bogus_id) {
                let mut tx = base_tx(TransactionType::NFTokenBurn, acct, &pk, cur_seq, fee_drops);
                tx.set_h256(sf::NFTOKEN_ID, bogus_id).unwrap();
                let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
                let after_keys = collect_all_keys(&view);
                let after = read_account_snapshot(&view, &acct).unwrap();
                prop_assert!(!res.ter.is_tes_success());
                if res.ter.is_tec_claim() {
                    prop_assert_eq!(res.ter, TER::TecNoEntry);
                    prop_assert!(after.balance <= before.balance);
                    prop_assert!(before.balance - after.balance <= fee_drops);
                    prop_assert_eq!(after.sequence, before.sequence + 1);
                    prop_assert_eq!(after.burned_nftokens, before.burned_nftokens);
                    prop_assert_eq!(after_keys, before_keys);
                    cur_seq = after.sequence;
                } else {
                    prop_assert!(!res.applied);
                    prop_assert_eq!(after, before);
                    prop_assert_eq!(after_keys, before_keys);
                }
            }
        }

        // Burn every minted NFToken and assert clean page & OwnerCount restoration
        let mut all_burned = true;
        for nft_id in &minted_ids {
            let before_keys = collect_all_keys(&view);
            let before = read_account_snapshot(&view, &acct).unwrap();
            let burn_fee = fee_drops.max(10);
            let mut tx = base_tx(TransactionType::NFTokenBurn, acct, &pk, cur_seq, burn_fee);
            tx.set_h256(sf::NFTOKEN_ID, *nft_id).unwrap();
            let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_keys = collect_all_keys(&view);
            let after = read_account_snapshot(&view, &acct).unwrap();

            if res.ter.is_tes_success() {
                prop_assert!(res.applied);
                prop_assert_eq!(after.balance, before.balance - burn_fee);
                prop_assert_eq!(after.sequence, before.sequence + 1);
                prop_assert_eq!(after.burned_nftokens, before.burned_nftokens + 1);
                prop_assert!(find_token(&view, &acct, nft_id).unwrap().is_none());
                cur_seq = after.sequence;
            } else {
                all_burned = false;
                if res.ter.is_tec_claim() {
                    prop_assert!(before.balance - after.balance <= burn_fee);
                    cur_seq = after.sequence;
                } else {
                    prop_assert_eq!(after, before);
                    prop_assert_eq!(after_keys, before_keys);
                }
            }
        }

        if all_burned {
            let final_snap = read_account_snapshot(&view, &acct).unwrap();
            prop_assert_eq!(final_snap.owner_count, 0);
            prop_assert_eq!(final_snap.minted_nftokens, final_snap.burned_nftokens);
            prop_assert_eq!(&collect_all_keys(&view), &initial_keys);
        }
    }

    /// 2. Randomized `MPTokenIssuanceCreate` + `MPTokenIssuanceDestroy` invariants:
    /// - Exact XRP fee conservation and bounded `tec*` fee claiming.
    /// - `OwnerCount` increments by 1 on create and returns to 0 on destroy.
    /// - Zero leaked issuance or owner-directory SLEs after destroy; atomic rollback on failure.
    #[test]
    fn prop_live_mptoken_issuance_create_and_destroy_invariants(
        seed_byte in 1u8..=100u8,
        initial_balance in prop_oneof![
            1 => 500_000u64..=1_150_000u64,
            4 => 2_000_000u64..=25_000_000u64,
        ],
        initial_seq in 1u32..=500u32,
        can_lock in any::<bool>(),
        require_auth in any::<bool>(),
        can_escrow in any::<bool>(),
        can_trade in any::<bool>(),
        can_transfer in any::<bool>(),
        can_clawback in any::<bool>(),
        transfer_fee in prop_oneof![
            4 => Just(0u16),
            3 => 1u16..=50_000u16,
            1 => 50_001u16..=60_000u16,
        ],
        asset_scale in 0u8..=10u8,
        max_amount in prop_oneof![
            2 => Just(None),
            4 => (1u64..=1_000_000_000u64).prop_map(Some),
        ],
        meta_len in prop_oneof![
            3 => Just(0usize),
            3 => 1usize..=64usize,
            1 => 1025usize..=1040usize,
        ],
        include_meta in any::<bool>(),
        fee_drops in prop_oneof![
            1 => 0u64..=9u64,
            6 => 10u64..=1_000u64,
        ],
    ) {
        let rules = Rules::from_ids([feature_ids::MP_TOKENS_V1]);
        let mut view = OpenView::genesis(rules, test_fees(), false);
        let (acct, pk) = derive_account(seed_byte);
        let sle = create_account_root(acct, initial_balance, initial_seq).unwrap();
        view.raw_insert(Keylet::account(&acct).key, &sle).unwrap();

        let initial_keys = collect_all_keys(&view);
        let before = read_account_snapshot(&view, &acct).unwrap();

        let mut flags = 0u32;
        if can_lock {
            flags |= TF_MPT_CAN_LOCK;
        }
        if require_auth {
            flags |= TF_MPT_REQUIRE_AUTH;
        }
        if can_escrow {
            flags |= TF_MPT_CAN_ESCROW;
        }
        if can_trade {
            flags |= TF_MPT_CAN_TRADE;
        }
        if can_transfer {
            flags |= TF_MPT_CAN_TRANSFER;
        }
        if can_clawback {
            flags |= TF_MPT_CAN_CLAWBACK;
        }

        let mut tx_create = base_tx(
            TransactionType::MPTokenIssuanceCreate,
            acct,
            &pk,
            initial_seq,
            fee_drops,
        );
        if flags != 0 {
            tx_create.set_u32(sf::FLAGS, flags).unwrap();
        }
        if transfer_fee > 0 {
            tx_create.set_u16(sf::TRANSFER_FEE, transfer_fee).unwrap();
        }
        if asset_scale > 0 {
            tx_create.set_u8(sf::ASSET_SCALE, asset_scale).unwrap();
        }
        if let Some(max_amt) = max_amount {
            tx_create.set_u64(sf::MAXIMUM_AMOUNT, max_amt).unwrap();
        }
        if include_meta {
            tx_create
                .set_vl(sf::MPTOKEN_METADATA, vec![b'm'; meta_len])
                .unwrap();
        }

        let res_create = apply_transaction(&mut view, tx_create, ApplyFlags::PREVERIFIED_SIG).unwrap();
        let after_create = read_account_snapshot(&view, &acct).unwrap();
        let after_create_keys = collect_all_keys(&view);
        let mpt_id = Keylet::make_mpt_id(initial_seq, &acct);
        let iss_k = Keylet::mptoken_issuance(&mpt_id);

        if res_create.ter.is_tes_success() {
            prop_assert!(res_create.applied);
            prop_assert!(transfer_fee <= 50_000);
            if transfer_fee > 0 {
                prop_assert!(can_transfer);
            }
            prop_assert_eq!(after_create.balance, before.balance - fee_drops);
            prop_assert_eq!(after_create.sequence, before.sequence + 1);
            prop_assert_eq!(after_create.owner_count, before.owner_count + 1);
            prop_assert!(view.exists(&iss_k).unwrap());

            // Now destroy the issuance and verify full cleanup & OwnerCount restoration
            let destroy_fee = fee_drops.max(10);
            let mut tx_destroy = base_tx(
                TransactionType::MPTokenIssuanceDestroy,
                acct,
                &pk,
                after_create.sequence,
                destroy_fee,
            );
            tx_destroy
                .set_h192(sf::MPTOKEN_ISSUANCE_ID, Hash192(mpt_id))
                .unwrap();

            let res_destroy =
                apply_transaction(&mut view, tx_destroy, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_destroy = read_account_snapshot(&view, &acct).unwrap();

            if res_destroy.ter.is_tes_success() {
                prop_assert!(res_destroy.applied);
                prop_assert_eq!(after_destroy.balance, after_create.balance - destroy_fee);
                prop_assert_eq!(after_destroy.sequence, after_create.sequence + 1);
                prop_assert_eq!(after_destroy.owner_count, before.owner_count);
                prop_assert!(!view.exists(&iss_k).unwrap());
                // Zero leaked issuance or owner-dir SLEs
                prop_assert_eq!(&collect_all_keys(&view), &initial_keys);
            } else if res_destroy.ter.is_tec_claim() {
                prop_assert!(after_create.balance - after_destroy.balance <= destroy_fee);
            } else {
                prop_assert!(!res_destroy.applied);
                prop_assert_eq!(after_destroy, after_create);
                prop_assert_eq!(collect_all_keys(&view), after_create_keys);
            }
        } else if res_create.ter.is_tec_claim() {
            prop_assert!(res_create.applied);
            prop_assert!(after_create.balance <= before.balance);
            prop_assert!(before.balance - after_create.balance <= fee_drops);
            prop_assert_eq!(after_create.sequence, before.sequence + 1);
            prop_assert_eq!(after_create.owner_count, before.owner_count);
            prop_assert!(!view.exists(&iss_k).unwrap());
            prop_assert_eq!(after_create_keys, initial_keys);
        } else {
            prop_assert!(!res_create.applied);
            prop_assert_eq!(after_create, before);
            prop_assert!(!view.exists(&iss_k).unwrap());
            prop_assert_eq!(after_create_keys, initial_keys);
        }
    }

    /// 3. Randomized `AMMCreate` + `AMMVote` + `AMMDeposit` + `AMMWithdraw` invariants:
    /// - Trading fee `<= 1000` bps enforced on both `AMMCreate` and `AMMVote` (`temBAD_FEE` above).
    /// - Exact XRP conservation across creator + issuer + AMM pseudo-account at every step.
    /// - LP token balance accounting across create, deposit, and withdraw (including full withdraw).
    /// - Atomic rollback on invalid inputs.
    #[test]
    fn prop_live_amm_create_deposit_withdraw_invariants(
        seed_byte in 1u8..=80u8,
        creator_xrp in 5_000_000u64..=80_000_000u64,
        create_xrp in 1_000_000u64..=10_000_000u64,
        create_iou_units in 100u64..=10_000u64,
        create_trading_fee in prop_oneof![
            5 => 0u16..=1_000u16,
            2 => 1_001u16..=5_000u16,
        ],
        create_fee_drops in prop_oneof![
            1 => 10u64..=199_999u64,
            6 => 200_000u64..=250_000u64,
        ],
        vote_fee in prop_oneof![
            4 => 0u16..=1_000u16,
            2 => 1_001u16..=3_000u16,
        ],
        deposit_xrp in 100_000u64..=2_000_000u64,
        deposit_iou_units in 10u64..=2_000u64,
        deposit_two_asset in any::<bool>(),
        withdraw_all in any::<bool>(),
        withdraw_xrp in 50_000u64..=500_000u64,
    ) {
        let rules = Rules::from_ids([feature_ids::AMM]);
        let mut view = OpenView::genesis(rules, test_fees(), false);
        let (creator, creator_pk) = derive_account(seed_byte);
        let (issuer, _) = derive_account(seed_byte.wrapping_add(101));

        let creator_sle = create_account_root(creator, creator_xrp, 1).unwrap();
        view.raw_insert(Keylet::account(&creator).key, &creator_sle).unwrap();

        let mut issuer_sle = create_account_root(issuer, 10_000_000, 1).unwrap();
        issuer_sle.set_u32(sf::FLAGS, LSF_DEFAULT_RIPPLE).unwrap();
        view.raw_insert(Keylet::account(&issuer).key, &issuer_sle).unwrap();

        let usd = Currency::from_iso("USD").unwrap();
        let iou_issue = Issue::Iou { currency: usd, issuer };
        let initial_iou = STAmount::iou(100_000, 0, usd, issuer).unwrap();
        insert_trustline(&mut view, creator, issuer, usd, initial_iou);

        let amm_kl = Keylet::amm(&Issue::Xrp, &iou_issue);
        let lp_cur = lp_token_currency(&Issue::Xrp, &iou_issue);

        // --- Step 1: AMMCreate ---
        let before_keys = collect_all_keys(&view);
        let total_before = sum_xrp_balances(&view, &[creator, issuer]);
        let creator_before = read_account_snapshot(&view, &creator).unwrap();

        let mut tx_create = base_tx(
            TransactionType::AMMCreate,
            creator,
            &creator_pk,
            1,
            create_fee_drops,
        );
        tx_create
            .set_amount(sf::AMOUNT, STAmount::xrp(create_xrp).unwrap())
            .unwrap();
        tx_create
            .set_amount(
                sf::AMOUNT2,
                STAmount::iou(i128::from(create_iou_units), 0, usd, issuer).unwrap(),
            )
            .unwrap();
        tx_create
            .set_u16(sf::TRADING_FEE, create_trading_fee)
            .unwrap();

        let res_create = apply_transaction(&mut view, tx_create, ApplyFlags::PREVERIFIED_SIG).unwrap();

        if create_trading_fee > 1_000 {
            prop_assert_eq!(res_create.ter, TER::TemBadFee);
            prop_assert!(!res_create.applied);
            prop_assert_eq!(collect_all_keys(&view), before_keys);
            prop_assert_eq!(read_account_snapshot(&view, &creator).unwrap(), creator_before);
            return Ok(());
        }

        if !res_create.ter.is_tes_success() {
            if res_create.ter.is_tec_claim() {
                let creator_after = read_account_snapshot(&view, &creator).unwrap();
                let fee_charged = creator_before.balance - creator_after.balance;
                prop_assert!(fee_charged <= create_fee_drops);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[creator, issuer]),
                    total_before - u128::from(fee_charged)
                );
                prop_assert!(!view.exists(&amm_kl).unwrap());
            } else {
                prop_assert!(!res_create.applied);
                prop_assert_eq!(collect_all_keys(&view), before_keys);
                prop_assert_eq!(read_account_snapshot(&view, &creator).unwrap(), creator_before);
            }
            return Ok(());
        }

        // AMMCreate succeeded
        prop_assert!(res_create.applied);
        prop_assert!(create_trading_fee <= 1_000);
        let amm_sle = view.read(&amm_kl).unwrap().expect("AMM SLE must exist");
        let amm_acct = amm_sle.get_account(&sf::ACCOUNT).expect("AMM pseudo-account");
        let lp_bal_create = amm_sle
            .get_amount(&sf::LP_TOKEN_BALANCE)
            .expect("LPTokenBalance must exist");
        prop_assert!(!lp_bal_create.is_zero());

        let creator_lp_create = read_iou_balance(&view, &creator, &amm_acct, &lp_cur)
            .expect("creator must hold LP trustline");
        prop_assert_eq!(creator_lp_create, lp_bal_create);

        // Exact XRP conservation across creator + issuer + AMM pseudo-account
        let total_after_create = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
        prop_assert_eq!(total_after_create, total_before - u128::from(create_fee_drops));
        let amm_xrp_create = read_account_snapshot(&view, &amm_acct).unwrap().balance;
        prop_assert_eq!(amm_xrp_create, create_xrp);

        let mut cur_seq = read_account_snapshot(&view, &creator).unwrap().sequence;

        // --- Step 2: AMMVote ---
        {
            let before_keys_v = collect_all_keys(&view);
            let total_before_v = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
            let vote_tx_fee = 100u64;
            let mut tx_vote = base_tx(
                TransactionType::AMMVote,
                creator,
                &creator_pk,
                cur_seq,
                vote_tx_fee,
            );
            tx_vote.set_issue(sf::ASSET, Issue::Xrp).unwrap();
            tx_vote.set_issue(sf::ASSET2, iou_issue).unwrap();
            tx_vote.set_u16(sf::TRADING_FEE, vote_fee).unwrap();

            let res_vote = apply_transaction(&mut view, tx_vote, ApplyFlags::PREVERIFIED_SIG).unwrap();
            if vote_fee > 1_000 {
                prop_assert_eq!(res_vote.ter, TER::TemBadFee);
                prop_assert!(!res_vote.applied);
                prop_assert_eq!(collect_all_keys(&view), before_keys_v);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[creator, issuer, amm_acct]),
                    total_before_v
                );
            } else {
                prop_assert_eq!(res_vote.ter, TER::TesSuccess);
                prop_assert_eq!(
                    sum_xrp_balances(&view, &[creator, issuer, amm_acct]),
                    total_before_v - u128::from(vote_tx_fee)
                );
                let amm_after_vote = view.read(&amm_kl).unwrap().unwrap();
                prop_assert_eq!(
                    amm_after_vote.get_u16(&sf::TRADING_FEE).unwrap_or(0),
                    vote_fee
                );
                cur_seq = read_account_snapshot(&view, &creator).unwrap().sequence;
            }
        }

        // --- Step 3: AMMDeposit ---
        {
            let before_keys_d = collect_all_keys(&view);
            let total_before_d = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
            let creator_before_d = read_account_snapshot(&view, &creator).unwrap();
            let lp_before_d = view
                .read(&amm_kl)
                .unwrap()
                .unwrap()
                .get_amount(&sf::LP_TOKEN_BALANCE)
                .unwrap();

            let dep_fee = 100u64;
            let mut tx_dep = base_tx(
                TransactionType::AMMDeposit,
                creator,
                &creator_pk,
                cur_seq,
                dep_fee,
            );
            tx_dep.set_issue(sf::ASSET, Issue::Xrp).unwrap();
            tx_dep.set_issue(sf::ASSET2, iou_issue).unwrap();
            if deposit_two_asset {
                tx_dep.set_u32(sf::FLAGS, TF_TWO_ASSET).unwrap();
                tx_dep
                    .set_amount(sf::AMOUNT, STAmount::xrp(deposit_xrp).unwrap())
                    .unwrap();
                tx_dep
                    .set_amount(
                        sf::AMOUNT2,
                        STAmount::iou(i128::from(deposit_iou_units), 0, usd, issuer).unwrap(),
                    )
                    .unwrap();
            } else {
                tx_dep.set_u32(sf::FLAGS, TF_SINGLE_ASSET).unwrap();
                tx_dep
                    .set_amount(sf::AMOUNT, STAmount::xrp(deposit_xrp).unwrap())
                    .unwrap();
            }

            let res_dep = apply_transaction(&mut view, tx_dep, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let total_after_d = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
            let creator_after_d = read_account_snapshot(&view, &creator).unwrap();

            if res_dep.ter.is_tes_success() {
                prop_assert!(res_dep.applied);
                prop_assert_eq!(total_after_d, total_before_d - u128::from(dep_fee));
                let lp_after_d = view
                    .read(&amm_kl)
                    .unwrap()
                    .unwrap()
                    .get_amount(&sf::LP_TOKEN_BALANCE)
                    .unwrap();
                prop_assert!(lp_after_d > lp_before_d);
                let creator_lp_d = read_iou_balance(&view, &creator, &amm_acct, &lp_cur).unwrap();
                prop_assert_eq!(creator_lp_d, lp_after_d);
                cur_seq = creator_after_d.sequence;
            } else if res_dep.ter.is_tec_claim() {
                let fee_charged = creator_before_d.balance - creator_after_d.balance;
                prop_assert!(fee_charged <= dep_fee);
                prop_assert_eq!(total_after_d, total_before_d - u128::from(fee_charged));
                cur_seq = creator_after_d.sequence;
            } else {
                prop_assert!(!res_dep.applied);
                prop_assert_eq!(total_after_d, total_before_d);
                prop_assert_eq!(collect_all_keys(&view), before_keys_d);
            }
        }

        // --- Step 4: AMMWithdraw ---
        {
            let before_keys_w = collect_all_keys(&view);
            let total_before_w = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
            let creator_before_w = read_account_snapshot(&view, &creator).unwrap();
            let lp_before_w = view
                .read(&amm_kl)
                .unwrap()
                .unwrap()
                .get_amount(&sf::LP_TOKEN_BALANCE)
                .unwrap();

            let w_fee = 100u64;
            let mut tx_w = base_tx(
                TransactionType::AMMWithdraw,
                creator,
                &creator_pk,
                cur_seq,
                w_fee,
            );
            tx_w.set_issue(sf::ASSET, Issue::Xrp).unwrap();
            tx_w.set_issue(sf::ASSET2, iou_issue).unwrap();
            if withdraw_all {
                tx_w.set_u32(sf::FLAGS, TF_WITHDRAW_ALL).unwrap();
            } else {
                tx_w.set_u32(sf::FLAGS, TF_SINGLE_ASSET).unwrap();
                tx_w.set_amount(sf::AMOUNT, STAmount::xrp(withdraw_xrp).unwrap())
                    .unwrap();
            }

            let res_w = apply_transaction(&mut view, tx_w, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let total_after_w = sum_xrp_balances(&view, &[creator, issuer, amm_acct]);
            let creator_after_w = read_account_snapshot(&view, &creator).unwrap();

            if res_w.ter.is_tes_success() {
                prop_assert!(res_w.applied);
                prop_assert_eq!(total_after_w, total_before_w - u128::from(w_fee));
                if withdraw_all {
                    // Full withdrawal by sole LP deletes the AMM pool & pseudo-account
                    prop_assert!(!view.exists(&amm_kl).unwrap());
                    prop_assert!(read_account_snapshot(&view, &amm_acct).is_none());
                } else if let Some(amm_after_w) = view.read(&amm_kl).unwrap() {
                    let lp_after_w = amm_after_w.get_amount(&sf::LP_TOKEN_BALANCE).unwrap();
                    prop_assert!(lp_after_w < lp_before_w);
                }
            } else if res_w.ter.is_tec_claim() {
                let fee_charged = creator_before_w.balance - creator_after_w.balance;
                prop_assert!(fee_charged <= w_fee);
                prop_assert_eq!(total_after_w, total_before_w - u128::from(fee_charged));
            } else {
                prop_assert!(!res_w.applied);
                prop_assert_eq!(total_after_w, total_before_w);
                prop_assert_eq!(collect_all_keys(&view), before_keys_w);
            }
        }
    }

    /// 4. Randomized `DIDSet`+`DIDDelete`, `DepositPreauth` authorize+unauthorize, and
    /// `OracleSet`+`OracleDelete` lifecycle invariants:
    /// - Exact XRP fee conservation and atomic rollback on failure.
    /// - `OwnerCount` increases appropriately on create and returns to initial value after delete.
    /// - Zero leaked SLEs after each create/delete cycle.
    #[test]
    fn prop_live_did_deposit_preauth_oracle_lifecycle_invariants(
        seed_byte in 1u8..=100u8,
        initial_balance in 5_000_000u64..=30_000_000u64,
        did_uri_len in prop_oneof![
            1 => Just(0usize),
            4 => 1usize..=64usize,
            1 => 257usize..=270usize,
        ],
        did_doc_len in 0usize..=32usize,
        preauth_self in prop_oneof![
            4 => Just(false),
            1 => Just(true),
        ],
        oracle_doc_id in any::<u32>(),
        oracle_pair_count in 1usize..=10usize,
        oracle_time_delta in prop_oneof![
            4 => -250i64..=250i64,
            1 => 350i64..=600i64,
        ],
        fee_drops in 10u64..=500u64,
    ) {
        let rules = Rules::from_ids([
            feature_ids::DID,
            feature_ids::PRICE_ORACLE,
            feature_ids::FIX_PRICE_ORACLE_ORDER,
        ]);
        let mut view = OpenView::genesis(rules, test_fees(), false);
        let ledger_close_time: u32 = 800_000_000;
        view.header_mut().close_time = ledger_close_time;
        view.header_mut().parent_close_time = ledger_close_time - 10;

        let (acct, pk) = derive_account(seed_byte);
        let (peer, _) = derive_account(seed_byte.wrapping_add(101));

        let acct_sle = create_account_root(acct, initial_balance, 1).unwrap();
        let peer_sle = create_account_root(peer, 2_000_000, 1).unwrap();
        view.raw_insert(Keylet::account(&acct).key, &acct_sle).unwrap();
        view.raw_insert(Keylet::account(&peer).key, &peer_sle).unwrap();

        let initial_keys = collect_all_keys(&view);
        let mut cur_seq = 1u32;

        // --- Phase A: DIDSet + DIDDelete ---
        {
            let before = read_account_snapshot(&view, &acct).unwrap();
            let mut tx_set = base_tx(TransactionType::DIDSet, acct, &pk, cur_seq, fee_drops);
            tx_set.set_vl(sf::URI, vec![b'u'; did_uri_len]).unwrap();
            if did_doc_len > 0 {
                tx_set.set_vl(sf::DID_DOCUMENT, vec![b'd'; did_doc_len]).unwrap();
            }

            let res_set = apply_transaction(&mut view, tx_set, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_set = read_account_snapshot(&view, &acct).unwrap();

            if res_set.ter.is_tes_success() {
                prop_assert_eq!(after_set.balance, before.balance - fee_drops);
                prop_assert_eq!(after_set.owner_count, 1);
                prop_assert!(view.exists(&Keylet::did(&acct)).unwrap());
                cur_seq = after_set.sequence;

                let tx_del = base_tx(TransactionType::DIDDelete, acct, &pk, cur_seq, fee_drops);
                let res_del =
                    apply_transaction(&mut view, tx_del, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_del.ter, TER::TesSuccess);
                let after_del = read_account_snapshot(&view, &acct).unwrap();
                prop_assert_eq!(after_del.balance, after_set.balance - fee_drops);
                prop_assert_eq!(after_del.owner_count, 0);
                prop_assert!(!view.exists(&Keylet::did(&acct)).unwrap());
                // `DIDDelete` keeps the empty owner-directory root (`keep_root = true`),
                // so the owner directory must be empty and no DID SLE may remain.
                prop_assert!(dir_is_empty(&view, &Keylet::owner_dir(&acct)).unwrap());
                let mut allowed_keys = initial_keys.clone();
                allowed_keys.insert(Keylet::owner_dir(&acct).key);
                prop_assert!(collect_all_keys(&view).is_subset(&allowed_keys));
                cur_seq = after_del.sequence;
            } else if res_set.ter.is_tec_claim() {
                prop_assert!(before.balance - after_set.balance <= fee_drops);
                prop_assert_eq!(after_set.owner_count, 0);
                prop_assert_eq!(&collect_all_keys(&view), &initial_keys);
                cur_seq = after_set.sequence;
            } else {
                prop_assert!(!res_set.applied);
                prop_assert_eq!(after_set, before);
                prop_assert_eq!(&collect_all_keys(&view), &initial_keys);
            }
        }

        // --- Phase B: DepositPreauth authorize + unauthorize ---
        {
            let before = read_account_snapshot(&view, &acct).unwrap();
            let target = if preauth_self { acct } else { peer };
            let mut tx_auth = base_tx(
                TransactionType::DepositPreauth,
                acct,
                &pk,
                cur_seq,
                fee_drops,
            );
            tx_auth.set_account(sf::AUTHORIZE, target).unwrap();

            let res_auth =
                apply_transaction(&mut view, tx_auth, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_auth = read_account_snapshot(&view, &acct).unwrap();

            if preauth_self {
                prop_assert_eq!(res_auth.ter, TER::TemCannotPreauthSelf);
                prop_assert!(!res_auth.applied);
                prop_assert_eq!(after_auth, before);
                prop_assert!(!view.exists(&Keylet::deposit_preauth(&acct, &target)).unwrap());
            } else {
                prop_assert_eq!(res_auth.ter, TER::TesSuccess);
                prop_assert_eq!(after_auth.balance, before.balance - fee_drops);
                prop_assert_eq!(after_auth.owner_count, 1);
                prop_assert!(view.exists(&Keylet::deposit_preauth(&acct, &peer)).unwrap());
                cur_seq = after_auth.sequence;

                let mut tx_unauth = base_tx(
                    TransactionType::DepositPreauth,
                    acct,
                    &pk,
                    cur_seq,
                    fee_drops,
                );
                tx_unauth.set_account(sf::UNAUTHORIZE, peer).unwrap();
                let res_unauth =
                    apply_transaction(&mut view, tx_unauth, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_unauth.ter, TER::TesSuccess);
                let after_unauth = read_account_snapshot(&view, &acct).unwrap();
                prop_assert_eq!(after_unauth.balance, after_auth.balance - fee_drops);
                prop_assert_eq!(after_unauth.owner_count, 0);
                prop_assert!(!view.exists(&Keylet::deposit_preauth(&acct, &peer)).unwrap());
                prop_assert_eq!(&collect_all_keys(&view), &initial_keys);
                cur_seq = after_unauth.sequence;
            }
        }

        // --- Phase C: OracleSet + OracleDelete ---
        {
            let before = read_account_snapshot(&view, &acct).unwrap();
            let last_update =
                (i64::from(ledger_close_time) + K_EPOCH_OFFSET_SECS as i64 + oracle_time_delta)
                    as u32;

            let mut series = STArray::new();
            let quote = Currency::from_iso("USD").unwrap();
            for idx in 0..oracle_pair_count {
                let code = [b'A', b'A' + (idx as u8), b'X'];
                let base = Currency::from_iso(std::str::from_utf8(&code).unwrap()).unwrap();
                let mut entry = STObject::new();
                entry.set_currency(sf::BASE_ASSET, base).unwrap();
                entry.set_currency(sf::QUOTE_ASSET, quote).unwrap();
                entry.set_u64(sf::ASSET_PRICE, 1000 + (idx as u64)).unwrap();
                entry.set_u8(sf::SCALE, 2).unwrap();
                series.push(sf::PRICE_DATA, entry).unwrap();
            }

            let mut tx_oset = base_tx(TransactionType::OracleSet, acct, &pk, cur_seq, fee_drops);
            tx_oset.set_u32(sf::ORACLE_DOCUMENT_ID, oracle_doc_id).unwrap();
            tx_oset.set_u32(sf::LAST_UPDATE_TIME, last_update).unwrap();
            tx_oset.set_vl(sf::PROVIDER, b"provider".to_vec()).unwrap();
            tx_oset.set_vl(sf::ASSET_CLASS, b"currency".to_vec()).unwrap();
            tx_oset.set_array(sf::PRICE_DATA_SERIES, series).unwrap();

            let res_oset =
                apply_transaction(&mut view, tx_oset, ApplyFlags::PREVERIFIED_SIG).unwrap();
            let after_oset = read_account_snapshot(&view, &acct).unwrap();

            if oracle_time_delta.abs() > 300 {
                prop_assert_eq!(res_oset.ter, TER::TecInvalidUpdateTime);
                prop_assert!(before.balance - after_oset.balance <= fee_drops);
                prop_assert_eq!(after_oset.owner_count, 0);
                prop_assert!(!view.exists(&Keylet::oracle(&acct, oracle_doc_id)).unwrap());
                let mut allowed_keys = initial_keys.clone();
                allowed_keys.insert(Keylet::owner_dir(&acct).key);
                prop_assert!(collect_all_keys(&view).is_subset(&allowed_keys));
            } else {
                prop_assert_eq!(res_oset.ter, TER::TesSuccess);
                let expected_owner_count = if oracle_pair_count > 5 { 2 } else { 1 };
                prop_assert_eq!(after_oset.balance, before.balance - fee_drops);
                prop_assert_eq!(after_oset.owner_count, expected_owner_count);
                prop_assert!(view.exists(&Keylet::oracle(&acct, oracle_doc_id)).unwrap());
                cur_seq = after_oset.sequence;

                let mut tx_odel =
                    base_tx(TransactionType::OracleDelete, acct, &pk, cur_seq, fee_drops);
                tx_odel.set_u32(sf::ORACLE_DOCUMENT_ID, oracle_doc_id).unwrap();
                let res_odel =
                    apply_transaction(&mut view, tx_odel, ApplyFlags::PREVERIFIED_SIG).unwrap();
                prop_assert_eq!(res_odel.ter, TER::TesSuccess);
                let after_odel = read_account_snapshot(&view, &acct).unwrap();
                prop_assert_eq!(after_odel.balance, after_oset.balance - fee_drops);
                prop_assert_eq!(after_odel.owner_count, 0);
                prop_assert!(!view.exists(&Keylet::oracle(&acct, oracle_doc_id)).unwrap());
                // `OracleDelete` keeps the empty owner-directory root (`keep_root = true`),
                // so the owner directory must be empty and no Oracle SLE may remain.
                prop_assert!(dir_is_empty(&view, &Keylet::owner_dir(&acct)).unwrap());
                let mut allowed_keys = initial_keys.clone();
                allowed_keys.insert(Keylet::owner_dir(&acct).key);
                prop_assert!(collect_all_keys(&view).is_subset(&allowed_keys));
            }
        }
    }

    /// 5. Randomized `AccountDelete` invariants:
    /// - Enforces sequence distance (`Account.Sequence + 255 <= ledger_seq`; too soon -> `tecTOO_SOON`)
    ///   and zero obligation objects (`OwnerCount == 0` / no trustline obligations).
    /// - Exact XRP conservation on `tesSUCCESS`: `dest_after - dest_before == acct_before - fee_drops`.
    /// - `AccountRoot` is removed if and only if `tesSUCCESS`.
    #[test]
    fn prop_live_account_delete_invariants(
        seed_byte in 1u8..=100u8,
        acct_balance in prop_oneof![
            1 => 100_000u64..=199_999u64,
            5 => 200_000u64..=20_000_000u64,
        ],
        dst_balance in 1_000_000u64..=10_000_000u64,
        acct_seq in 1u32..=1_000u32,
        seq_gap in prop_oneof![
            2 => 0u32..=254u32,
            1 => Just(255u32),
            4 => 256u32..=500u32,
        ],
        has_obligation in prop_oneof![
            3 => Just(false),
            1 => Just(true),
        ],
        dst_exists in prop_oneof![
            4 => Just(true),
            1 => Just(false),
        ],
        fee_drops in prop_oneof![
            1 => 10u64..=199_999u64,
            5 => 200_000u64..=250_000u64,
        ],
    ) {
        let mut view = OpenView::genesis(Rules::mainnet_defaults(), test_fees(), true);
        let ledger_seq = acct_seq.saturating_add(seq_gap);
        view.header_mut().ledger_seq = ledger_seq;

        let (acct, pk) = derive_account(seed_byte);
        let (dst, _) = derive_account(seed_byte.wrapping_add(101));

        let mut acct_sle = create_account_root(acct, acct_balance, acct_seq).unwrap();
        if has_obligation {
            acct_sle.set_u32(sf::OWNER_COUNT, 1).unwrap();
        }
        view.raw_insert(Keylet::account(&acct).key, &acct_sle).unwrap();

        if dst_exists {
            let dst_sle = create_account_root(dst, dst_balance, 1).unwrap();
            view.raw_insert(Keylet::account(&dst).key, &dst_sle).unwrap();
        }

        if has_obligation {
            // Add a RippleState obligation into acct's owner directory
            let (issuer, _) = derive_account(seed_byte.wrapping_add(202));
            let usd = Currency::from_iso("USD").unwrap();
            let tl_key = insert_trustline(
                &mut view,
                acct,
                issuer,
                usd,
                STAmount::iou(50, 0, usd, issuer).unwrap(),
            );
            let owner_dir_k = Keylet::owner_dir(&acct);
            let mut root = STObject::new();
            root.set_u16(
                sf::LEDGER_ENTRY_TYPE,
                LedgerEntryType::DirectoryNode.as_u16(),
            )
            .unwrap();
            root.set_u32(sf::FLAGS, 0).unwrap();
            root.set_h256(sf::ROOT_INDEX, owner_dir_k.key).unwrap();
            root.set_account(sf::OWNER, acct).unwrap();
            root.set_vector256(sf::INDEXES, vec![tl_key]).unwrap();
            view.raw_insert(Keylet::page(owner_dir_k.key, 0).key, &root)
                .unwrap();
        }

        let before_keys = collect_all_keys(&view);
        let acct_before = read_account_snapshot(&view, &acct).unwrap();
        let dst_before = read_account_snapshot(&view, &dst);
        let total_before = sum_xrp_balances(&view, &[acct, dst]);

        let mut tx = base_tx(TransactionType::AccountDelete, acct, &pk, acct_seq, fee_drops);
        tx.set_account(sf::DESTINATION, dst).unwrap();

        let res = apply_transaction(&mut view, tx, ApplyFlags::PREVERIFIED_SIG).unwrap();

        let acct_after = read_account_snapshot(&view, &acct);
        let dst_after = read_account_snapshot(&view, &dst);
        let total_after = sum_xrp_balances(&view, &[acct, dst]);

        // AccountRoot removed iff tesSUCCESS
        prop_assert_eq!(acct_after.is_none(), res.ter.is_tes_success());

        if res.ter.is_tes_success() {
            prop_assert!(res.applied);
            prop_assert!(acct_seq.saturating_add(255) <= ledger_seq);
            prop_assert!(!has_obligation);
            prop_assert_eq!(acct_before.owner_count, 0);
            prop_assert!(dst_exists);
            prop_assert!(fee_drops >= test_fees().reserve_increment_drops);
            prop_assert!(acct_balance >= fee_drops);

            let d_before = dst_before.unwrap();
            let d_after = dst_after.unwrap();
            // Exact XRP conservation: dest_after - dest_before == acct_before - fee_drops
            prop_assert_eq!(
                d_after.balance - d_before.balance,
                acct_before.balance - fee_drops
            );
            prop_assert_eq!(total_after, total_before - u128::from(fee_drops));
        } else if res.ter.is_tec_claim() {
            prop_assert!(res.applied);
            let a_after = acct_after.expect("AccountRoot must remain on tec*");
            let fee_charged = acct_before.balance - a_after.balance;
            prop_assert!(fee_charged <= fee_drops);
            prop_assert_eq!(total_after, total_before - u128::from(fee_charged));
            prop_assert_eq!(dst_after, dst_before);
        } else {
            prop_assert!(!res.applied);
            prop_assert_eq!(acct_after, Some(acct_before));
            prop_assert_eq!(dst_after, dst_before);
            prop_assert_eq!(total_after, total_before);
            prop_assert_eq!(collect_all_keys(&view), before_keys);
        }

        // Positive liveness check: when all preconditions hold (including +256 gap), must succeed
        if seq_gap >= 256
            && !has_obligation
            && dst_exists
            && fee_drops >= test_fees().reserve_increment_drops
            && acct_balance >= fee_drops
        {
            prop_assert_eq!(res.ter, TER::TesSuccess);
        }
    }

    /// 6. Randomized `directory` multi-page insert/remove round-trip and `Rules` amendment
    /// enable/disable invariants:
    /// - Multi-page directory (`1..=96` keys across up to 3 pages) preserves every inserted key,
    ///   removes every deleted key in arbitrary permutation order, and cleans all empty pages.
    /// - `Rules` `enable` / `disable` / `set_ledger_amendments` / `from_amendments_sle` obey
    ///   exact set-algebra invariants.
    #[test]
    fn prop_directory_insert_remove_roundtrip_and_rules_invariants(
        seed_byte in 1u8..=100u8,
        entry_count in 1usize..=96usize,
        sorted_dirs in any::<bool>(),
        preserve_order in any::<bool>(),
        remove_stride in 1usize..=17usize,
        preset_indices in prop::collection::vec(0usize..AMENDMENTS_96.len(), 0..=16),
        ledger_indices in prop::collection::vec(0usize..AMENDMENTS_96.len(), 0..=16),
        disable_indices in prop::collection::vec(0usize..AMENDMENTS_96.len(), 0..=8),
    ) {
        // --- Part A: Multi-page directory insert/remove round-trip ---
        let dir_rules = if sorted_dirs {
            Rules::from_ids([feature_ids::SORTED_DIRECTORIES])
        } else {
            Rules::empty()
        };
        let view = OpenView::genesis(dir_rules, test_fees(), false);
        let mut sb = Sandbox::new(&view, ApplyFlags::NONE);

        let (owner, _) = derive_account(seed_byte);
        let dir_k = Keylet::owner_dir(&owner);

        let mut inserted: Vec<(Hash256, u64)> = Vec::with_capacity(entry_count);
        let mut expected_set: BTreeSet<Hash256> = BTreeSet::new();

        for i in 0..entry_count {
            let mut raw = [0u8; 32];
            raw[0] = seed_byte;
            raw[1] = (i >> 8) as u8;
            raw[2] = (i & 0xFF) as u8;
            raw[31] = (i as u8).wrapping_mul(37).wrapping_add(13);
            let key = Hash256(raw);
            let page = dir_add(&mut sb, preserve_order, &dir_k, key, |sle| {
                sle.set_account(sf::OWNER, owner)?;
                Ok(())
            })
            .unwrap()
            .expect("directory insert must succeed");
            inserted.push((key, page));
            expected_set.insert(key);
        }

        prop_assert!(!dir_is_empty(&sb, &dir_k).unwrap());
        let mut found_vec = Vec::new();
        dir_for_each_key(&sb, &dir_k, |k| {
            found_vec.push(*k);
            Ok(true)
        })
        .unwrap();
        let found_after_insert: BTreeSet<Hash256> = found_vec.iter().copied().collect();
        prop_assert_eq!(found_vec.len(), found_after_insert.len(), "duplicate key in directory");
        prop_assert_eq!(&found_after_insert, &expected_set);

        // Remove all inserted entries in a pseudo-permuted order
        let mut visited = vec![false; entry_count];
        let mut removal_order = Vec::with_capacity(entry_count);
        let mut idx = 0usize;
        while removal_order.len() < entry_count {
            while visited[idx] {
                idx = (idx + 1) % entry_count;
            }
            visited[idx] = true;
            removal_order.push(idx);
            idx = (idx + remove_stride) % entry_count;
        }

        let midpoint = entry_count / 2;
        for (step, &slot) in removal_order.iter().enumerate() {
            let (key, page) = inserted[slot];
            let removed = dir_remove(&mut sb, &dir_k, page, &key, false).unwrap();
            prop_assert!(removed, "existing key must be removed");
            expected_set.remove(&key);

            // Re-removing an already removed key must return false
            let removed_again = dir_remove(&mut sb, &dir_k, page, &key, false).unwrap();
            prop_assert!(!removed_again);

            if step == midpoint {
                let mut mid_keys = BTreeSet::new();
                dir_for_each_key(&sb, &dir_k, |k| {
                    mid_keys.insert(*k);
                    Ok(true)
                })
                .unwrap();
                prop_assert_eq!(&mid_keys, &expected_set);
            }
        }

        prop_assert!(dir_is_empty(&sb, &dir_k).unwrap());
        let mut after_clear = BTreeSet::new();
        dir_for_each_key(&sb, &dir_k, |k| {
            after_clear.insert(*k);
            Ok(true)
        })
        .unwrap();
        prop_assert!(after_clear.is_empty());
        // Every empty directory page (including root) must be cleaned up
        prop_assert!(collect_all_keys(&sb).is_empty());

        // --- Part B: Rules amendment enable/disable invariants ---
        let preset_set: BTreeSet<Hash256> =
            preset_indices.iter().map(|&i| AMENDMENTS_96[i].id).collect();
        let ledger_set: BTreeSet<Hash256> =
            ledger_indices.iter().map(|&i| AMENDMENTS_96[i].id).collect();
        let disable_set: BTreeSet<Hash256> =
            disable_indices.iter().map(|&i| AMENDMENTS_96[i].id).collect();

        let empty_rules = Rules::empty();
        prop_assert!(empty_rules.all_enabled().is_empty());

        let mut rules = Rules::from_ids(preset_set.iter().copied());
        prop_assert_eq!(&rules.all_enabled(), &preset_set);

        rules.set_ledger_amendments(ledger_set.iter().copied());
        let union_set: BTreeSet<Hash256> = preset_set.union(&ledger_set).copied().collect();
        prop_assert_eq!(&rules.all_enabled(), &union_set);

        // Round-trip through Amendments SLE
        let ledger_vec: Vec<Hash256> = ledger_set.iter().copied().collect();
        let sle = build_amendments_sle(&ledger_vec, &[]).unwrap();
        let from_sle = Rules::from_amendments_sle(&sle, preset_set.clone());
        prop_assert_eq!(&from_sle.all_enabled(), &union_set);

        // Disabling removes from both preset and ledger sets without affecting other IDs
        let mut expected_after_disable = union_set.clone();
        for id in &disable_set {
            rules.disable(id);
            expected_after_disable.remove(id);
            prop_assert!(!rules.enabled(id));
        }
        prop_assert_eq!(&rules.all_enabled(), &expected_after_disable);

        // Re-enabling restores membership cleanly
        for id in &disable_set {
            rules.enable(*id);
            prop_assert!(rules.enabled(id));
            expected_after_disable.insert(*id);
        }
        prop_assert_eq!(&rules.all_enabled(), &expected_after_disable);
    }
}
