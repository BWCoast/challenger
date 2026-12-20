//! Run-time tests (Rust dialect: arithmetic is checked at run time, so no proofs here).
//! The escrow vectors follow the unit tests of `crates/xrpl-tx-engine/src/tx/escrow.rs`.

use crate::Phase;
use crate::escrow::{can_cancel, can_finish, create_open, is_after, phase, times_ordered};
use crate::vault::{
    U64_MAX, apply_deposit, apply_redeem, preview_deposit, preview_mint, preview_redeem, preview_withdraw,
    round_trip, round_trip_quote,
};

#[test]
fn deposit_rounds_down() {
    assert!(matches!(preview_deposit(100, 1000, 500), Some(50)));
    assert!(matches!(preview_deposit(3, 1000, 500), Some(1)));
    assert!(matches!(preview_deposit(1999, 1000, 500), Some(999)));
    assert!(matches!(preview_deposit(100, 0, 0), Some(100)));
}

#[test]
fn deposit_refusals() {
    // No shares for a deposit worth less than one share.
    assert!(matches!(preview_deposit(1, 1000, 500), None));
    assert!(matches!(preview_deposit(0, 1000, 500), None));
    assert!(matches!(preview_deposit(0, 0, 0), None));
    // Shares outstanding against no assets: no price.
    assert!(matches!(preview_deposit(5, 0, 10), None));
    // Assets with no shares outstanding: any deposit would mint nothing.
    assert!(matches!(preview_deposit(5, 10, 0), None));
    // More shares than a u64 holds.
    assert!(matches!(preview_deposit(U64_MAX, 1, U64_MAX), None));
    assert!(matches!(preview_deposit(U64_MAX, U64_MAX, U64_MAX), Some(U64_MAX)));
}

#[test]
fn inflation_attack_is_refused() {
    // The attacker mints one share, then donates 10,000 to the vault.
    assert!(matches!(apply_deposit(1, 0, 0), Some((1, 1, 1))));
    let (assets, shares) = (10_001u64, 1u64);
    // The victim's deposit would mint no shares, so it is refused instead of taken.
    assert!(matches!(preview_deposit(10_000, assets, shares), None));
    assert!(matches!(apply_deposit(10_000, assets, shares), None));
    assert!(matches!(round_trip(10_000, assets, shares), None));
    // A deposit worth two shares gets two.
    assert!(matches!(preview_deposit(20_002, assets, shares), Some(2)));
    assert!(matches!(preview_deposit(20_001, assets, shares), Some(1)));
}

#[test]
fn mint_rounds_up() {
    assert!(matches!(preview_mint(50, 1000, 500), Some(100)));
    assert!(matches!(preview_mint(1, 1000, 3), Some(334)));
    assert!(matches!(preview_mint(3, 1000, 3), Some(1000)));
    assert!(matches!(preview_mint(7, 0, 0), Some(7)));
    assert!(matches!(preview_mint(0, 1000, 500), None));
    assert!(matches!(preview_mint(1, 0, 5), None));
    assert!(matches!(preview_mint(1, 5, 0), None));
    assert!(matches!(preview_mint(U64_MAX, U64_MAX, 1), None));
    assert!(matches!(preview_mint(U64_MAX, U64_MAX, U64_MAX), Some(U64_MAX)));
}

#[test]
fn withdraw_rounds_up() {
    assert!(matches!(preview_withdraw(100, 1000, 500), Some(50)));
    assert!(matches!(preview_withdraw(3, 1000, 500), Some(2)));
    assert!(matches!(preview_withdraw(1, 1000, 500), Some(1)));
    assert!(matches!(preview_withdraw(1000, 1000, 500), Some(500)));
    assert!(matches!(preview_withdraw(1001, 1000, 500), None));
    assert!(matches!(preview_withdraw(0, 1000, 500), None));
    assert!(matches!(preview_withdraw(1, 1000, 0), None));
    assert!(matches!(preview_withdraw(U64_MAX, U64_MAX, U64_MAX), Some(U64_MAX)));
}

#[test]
fn redeem_rounds_down() {
    assert!(matches!(preview_redeem(50, 1000, 500), Some(100)));
    assert!(matches!(preview_redeem(1, 1001, 500), Some(2)));
    assert!(matches!(preview_redeem(499, 1001, 500), Some(998)));
    // The last shares take everything.
    assert!(matches!(preview_redeem(500, 1001, 500), Some(1001)));
    assert!(matches!(preview_redeem(501, 1001, 500), None));
    assert!(matches!(preview_redeem(0, 1001, 500), None));
    assert!(matches!(preview_redeem(1, 1001, 0), None));
    // Worthless shares can still be burned.
    assert!(matches!(preview_redeem(1, 0, 5), Some(0)));
    assert!(matches!(preview_redeem(U64_MAX, U64_MAX, U64_MAX), Some(U64_MAX)));
}

#[test]
fn state_transitions() {
    assert!(matches!(apply_deposit(100, 1000, 500), Some((1100, 550, 50))));
    assert!(matches!(apply_redeem(50, 1100, 550), Some((1000, 500, 100))));
    assert!(matches!(apply_redeem(550, 1100, 550), Some((0, 0, 1100))));
    assert!(matches!(apply_redeem(551, 1100, 550), None));
    // The vault's totals can't pass a u64.
    assert!(matches!(apply_deposit(10, U64_MAX - 5, U64_MAX - 5), None));
    assert!(matches!(apply_deposit(5, U64_MAX - 5, U64_MAX - 5), Some((U64_MAX, U64_MAX, 5))));
}

#[test]
fn round_trips() {
    assert!(matches!(round_trip(100, 1000, 500), Some((1000, 500, 100))));
    // 999 buys 2 shares (2.997 rounded down), which redeem for 799: the vault keeps 200.
    assert!(matches!(round_trip(999, 1000, 3), Some((1200, 3, 799))));
    assert!(matches!(round_trip_quote(999, 1000, 3), Some(666)));
    assert!(matches!(round_trip(7, 1000, 3), None));
    assert!(matches!(round_trip(42, 0, 0), Some((0, 0, 42))));
}

#[test]
fn no_round_trip_extracts_value() {
    // Every state and deposit up to 40.
    let mut total_assets = 0u64;
    while total_assets <= 40 {
        let mut total_shares = 0u64;
        while total_shares <= 40 {
            let mut assets = 0u64;
            while assets <= 40 {
                if let Some(out) = round_trip_quote(assets, total_assets, total_shares) {
                    assert!(out <= assets);
                    assert!(out <= total_assets);
                }
                if let Some((left, supply, out)) = round_trip(assets, total_assets, total_shares) {
                    assert!(out <= assets);
                    assert!(left >= total_assets);
                    assert!(supply == total_shares);
                }
                if let Some(shares) = preview_deposit(assets, total_assets, total_shares) {
                    assert!(shares > 0);
                    if let Some(cost) = preview_mint(shares, total_assets, total_shares) {
                        assert!(cost <= assets);
                    }
                }
                if let Some(burned) = preview_withdraw(assets, total_assets, total_shares) {
                    assert!(burned <= total_shares);
                    if let Some(worth) = preview_redeem(burned, total_assets, total_shares) {
                        assert!(worth >= assets);
                    }
                }
                assets += 1;
            }
            total_shares += 1;
        }
        total_assets += 1;
    }
}

#[test]
fn after_is_strict() {
    assert!(is_after(21, 20));
    assert!(!is_after(20, 20));
    assert!(!is_after(19, 20));
    assert!(is_after(u32::MAX, 0));
    assert!(!is_after(u32::MAX, u32::MAX));
}

#[test]
fn create_checks() {
    assert!(!times_ordered(None, None));
    assert!(times_ordered(Some(20), None));
    assert!(times_ordered(None, Some(40)));
    assert!(times_ordered(Some(20), Some(40)));
    assert!(!times_ordered(Some(40), Some(40)));
    assert!(!times_ordered(Some(41), Some(40)));
    assert!(create_open(10, Some(20), Some(40)));
    assert!(create_open(20, Some(20), Some(40)));
    assert!(!create_open(21, Some(20), Some(40)));
    assert!(!create_open(41, None, Some(40)));
    assert!(create_open(40, None, Some(40)));
}

#[test]
fn finish_window() {
    // finish_after = 20, cancel_after = 40.
    assert!(!can_finish(10, Some(20), Some(40)));
    assert!(!can_finish(20, Some(20), Some(40)));
    assert!(can_finish(21, Some(20), Some(40)));
    assert!(can_finish(25, Some(20), Some(40)));
    assert!(can_finish(40, Some(20), Some(40)));
    assert!(!can_finish(41, Some(20), Some(40)));
    assert!(!can_finish(60, Some(20), Some(40)));
    // Without a cancel time, the window never closes.
    assert!(can_finish(u32::MAX, Some(20), None));
    // Without a finish time (a conditional escrow), it is open until expiry.
    assert!(can_finish(0, None, Some(40)));
    assert!(!can_finish(41, None, Some(40)));
}

#[test]
fn cancel_only_after_expiry() {
    assert!(!can_cancel(25, Some(40)));
    assert!(!can_cancel(40, Some(40)));
    assert!(can_cancel(41, Some(40)));
    assert!(can_cancel(60, Some(40)));
    assert!(!can_cancel(u32::MAX, None));
}

#[test]
fn phases_never_overlap() {
    assert!(matches!(phase(10, Some(20), Some(40)), Phase::Locked));
    assert!(matches!(phase(20, Some(20), Some(40)), Phase::Locked));
    assert!(matches!(phase(21, Some(20), Some(40)), Phase::Finishable));
    assert!(matches!(phase(40, Some(20), Some(40)), Phase::Finishable));
    assert!(matches!(phase(41, Some(20), Some(40)), Phase::Cancellable));
    assert!(matches!(phase(10, Some(20), None), Phase::Locked));
    assert!(matches!(phase(u32::MAX, Some(20), None), Phase::Finishable));
    let mut now = 0u32;
    while now <= 60 {
        let finish = can_finish(now, Some(20), Some(40));
        let cancel = can_cancel(now, Some(40));
        assert!(!(finish && cancel));
        // After finish_after, one of the two always passes.
        assert!(now <= 20 || finish || cancel);
        now += 1;
    }
}
