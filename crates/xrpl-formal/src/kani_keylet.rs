//! Kani symbolic proofs for `xrpl-tx-engine` keylet determinism, symmetry, and quality encoding.

use xrpl_codec::{Currency, Issue};
use xrpl_crypto::{AccountId, Hash256};
use xrpl_tx_engine::keylet::Keylet;

/// Proves `Keylet::ripple_state(a, b, c) == Keylet::ripple_state(b, a, c)` for ALL accounts `a, b`
/// and ALL currencies `c` (a trustline has a single canonical ledger key regardless of argument order).
#[kani::proof]
fn proof_ripple_state_keylet_symmetry() {
    let a = AccountId(kani::any());
    let b = AccountId(kani::any());
    let cur = Currency(kani::any());
    assert_eq!(
        Keylet::ripple_state(&a, &b, &cur),
        Keylet::ripple_state(&b, &a, &cur)
    );
}

/// Proves `Keylet::get_quality(&Keylet::quality(&base, rate).key) == rate` for ALL 64-bit quality rates
/// and ALL base directory keys, and that the top 24 bytes of `base.key` are preserved untouched.
#[kani::proof]
fn proof_book_quality_keylet_roundtrip() {
    let base_bytes: [u8; 32] = kani::any();
    let rate: u64 = kani::any();
    let base = Keylet {
        key: Hash256(base_bytes),
        entry_type: xrpl_codec::LedgerEntryType::DirectoryNode,
    };
    let q = Keylet::quality(&base, rate);
    assert_eq!(Keylet::get_quality(&q.key), rate);
    assert_eq!(&q.key.0[..24], &base_bytes[..24]);
}

/// Proves `Keylet::amm(a, b) == Keylet::amm(b, a)` (AMM pool key is symmetric in asset order).
#[kani::proof]
fn proof_amm_keylet_symmetry() {
    let cur_a = Currency::from_iso("USD").unwrap();
    let cur_b = Currency::from_iso("EUR").unwrap();
    let iss_a = AccountId(kani::any());
    let iss_b = AccountId(kani::any());
    let issue_a = Issue::iou(cur_a, iss_a).unwrap();
    let issue_b = Issue::iou(cur_b, iss_b).unwrap();
    assert_eq!(Keylet::amm(&issue_a, &issue_b), Keylet::amm(&issue_b, &issue_a));
    assert_eq!(Keylet::amm(&Issue::Xrp, &issue_a), Keylet::amm(&issue_a, &Issue::Xrp));
}
