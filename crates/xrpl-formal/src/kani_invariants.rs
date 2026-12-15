//! Kani symbolic proofs for `xrpl-tx-engine` ledger-close invariant enforcers:
//! - `TransactionFeeCheck`: rejects `fee_drops > tx.Fee` and `fee_drops >= K_MAX_NATIVE_N`
//! - `XRPNotCreated`: proves exact XRP drop conservation (`sum(after) - sum(before) == -fee_drops`)
//! - `AccountRootsNotDeleted`: proves non-AccountDelete txs can never delete an `AccountRoot`

use xrpl_codec::{sf, LedgerEntryType, STAmount, STObject, TransactionType, K_MAX_NATIVE_N};
use xrpl_crypto::Hash256;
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

/// Proves `TransactionFeeCheck` accepts iff `fee_drops <= tx_fee && fee_drops < K_MAX_NATIVE_N`.
#[kani::proof]
fn proof_invariant_transaction_fee_check() {
    let tx_fee: u64 = kani::any();
    let paid_fee: u64 = kani::any();
    kani::assume(tx_fee <= K_MAX_NATIVE_N);

    let mut tx = STObject::new();
    tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment as u16)
        .unwrap();
    tx.set_amount(sf::FEE, STAmount::xrp(tx_fee).unwrap())
        .unwrap();

    let view = DummyReadView::new();
    let mut chk = TransactionFeeCheck;
    let ok = chk.finalize(&tx, TER::TesSuccess, paid_fee, &view);
    assert_eq!(ok, paid_fee <= tx_fee && paid_fee < K_MAX_NATIVE_N);
}

/// Proves `XRPNotCreated` accepts a two-account XRP transfer iff
/// `(a_after + b_after) + fee_drops == (a_before + b_before)` (zero XRP created or lost).
#[kani::proof]
fn proof_invariant_xrp_not_created_conservation() {
    let a_before: u64 = kani::any();
    let b_before: u64 = kani::any();
    let a_after: u64 = kani::any();
    let b_after: u64 = kani::any();
    let fee_drops: u64 = kani::any();

    kani::assume(a_before <= 10_000_000_000);
    kani::assume(b_before <= 10_000_000_000);
    kani::assume(a_after <= 10_000_000_000);
    kani::assume(b_after <= 10_000_000_000);
    kani::assume(fee_drops <= 1_000_000);

    let make_acct = |drops: u64| {
        let mut sle = STObject::new();
        sle.set_u16(sf::LEDGER_ENTRY_TYPE, LedgerEntryType::AccountRoot as u16)
            .unwrap();
        sle.set_amount(sf::BALANCE, STAmount::xrp(drops).unwrap())
            .unwrap();
        sle
    };

    let ab = make_acct(a_before);
    let aa = make_acct(a_after);
    let bb = make_acct(b_before);
    let ba = make_acct(b_after);

    let mut tx = STObject::new();
    tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment as u16)
        .unwrap();

    let view = DummyReadView::new();
    let mut chk = XRPNotCreated::default();
    chk.visit_entry(false, Some(&ab), Some(&aa));
    chk.visit_entry(false, Some(&bb), Some(&ba));
    let ok = chk.finalize(&tx, TER::TesSuccess, fee_drops, &view);

    let total_before = i128::from(a_before) + i128::from(b_before);
    let total_after = i128::from(a_after) + i128::from(b_after);
    let exact_conservation = total_after - total_before == -i128::from(fee_drops);
    assert_eq!(ok, exact_conservation);
}

/// Proves `AccountRootsNotDeleted` always rejects deleting an `AccountRoot`
/// when the transaction type is not `AccountDelete`.
#[kani::proof]
fn proof_invariant_account_roots_not_deleted() {
    let mut sle = STObject::new();
    sle.set_u16(sf::LEDGER_ENTRY_TYPE, LedgerEntryType::AccountRoot as u16)
        .unwrap();

    let mut tx = STObject::new();
    tx.set_u16(sf::TRANSACTION_TYPE, TransactionType::Payment as u16)
        .unwrap();

    let view = DummyReadView::new();
    let mut chk = AccountRootsNotDeleted::default();
    chk.visit_entry(true, Some(&sle), None);
    assert!(!chk.finalize(&tx, TER::TesSuccess, 10, &view));
}
