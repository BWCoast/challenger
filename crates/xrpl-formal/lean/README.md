# Challenger Lean 4 Formal Verification Suite (`ChallengerFormal`)

Self-contained, machine-checked Lean 4 formal proofs (core/stdlib only — **zero Mathlib**, **zero `sorry`**, **zero `axiom`**) for Challenger's RCPA Consensus (`crates/xrpl-consensus`) and Transaction Engine (`crates/xrpl-tx-engine`).

## Toolchain & Build

- **Lean**: `v4.37.1` (`lean-toolchain`)
- **Lake**: `v5.0.0` (`lakefile.toml`)

```bash
export PATH="$HOME/.elan/bin:$PATH"
cd /home/luke/xrpl-rs/crates/xrpl-formal/lean
lake build
```

Verify zero `sorry` / `axiom` declarations:

```bash
grep -rnE '\b(sorry|axiom)\b' ChallengerFormal.lean ChallengerFormal/ || echo "0 sorry/axiom"
```

## Proven Theorems

### `ChallengerFormal.Consensus` (`crates/xrpl-consensus`)

| Theorem | Property Proven | Rust Mirror |
|---|---|---|
| `rustQuorum80_eq_quorum80` | `(n * 80 + 99) / 100 = (4 * n + 4) / 5` (`ceil(4n/5)`) | `validation.rs::calculate_quorum` |
| `rustQuorum60_eq_quorum60` | `(n * 60 + 99) / 100 = (3 * n + 4) / 5` (`ceil(3n/5)`) | `validation.rs::calculate_quorum` |
| `quorum80_mul_five_ge`, `quorum80_le_n`, `quorum80_mono` | `5 * quorum80 n ≥ 4n`, `quorum80 n ≤ n`, monotonic in `n` | `validation.rs::calculate_quorum` |
| `quorum_intersection_gt_byzantine` | Any two 80% UNL quorums intersect in strictly more than `f` validators when `5f < n` (`f < n/5`) | `validation.rs` / RCPA BFT bound |
| `quorum_intersection_has_honest` | Under `|B| ≤ f` with `5f < n`, any two 80% quorums contain at least one honest validator | `validation.rs` / RCPA safety |
| `no_conflicting_finality` | Under `< 20%` Byzantine validators and honest non-equivocation, two distinct ledger hashes cannot both achieve 80% UNL quorum | `engine.rs` / `validation.rs` |
| `calculateQuorum_ge_quorum60`, `calculateQuorum_ge_eff_quorum80` | Negative-UNL-adjusted `calculateQuorum n (n - d)` always satisfies both `≥ ceil(3n/5)` and `≥ ceil(4(n-d)/5)` | `validation.rs::calculate_quorum` |
| `calculateQuorum_negative_unl_mono` | `calculateQuorum` is monotonic with respect to Negative UNL disabled count `d` | `validation.rs::calculate_quorum` |
| `negative_unl_quorum_intersection` | Any two Negative-UNL-adjusted quorums intersect in `> f` validators when `5f < n` | `validation.rs::ValidationTracker` |
| `negative_unl_active_intersection_bound` | For active quorums disjoint from disabled set `D` (`|D| = d ≤ n/4`), `5 * |Q1 ∩ Q2| ≥ 3 * (n - d)` | `validation.rs::ValidationTracker` |
| `negative_unl_no_conflicting_finality` | Safety (no conflicting finality) is preserved under Negative UNL adjustment | `validation.rs::ValidationTracker` |
| `phaseStep_monotone`, `phaseStepStar_monotone` | Single-step and multi-step consensus phase progression is monotonic (`Open -> Establish -> Processing -> Accepted`) | `engine.rs::PhaseState` |
| `accepted_hash_immutable`, `no_conflicting_revalidation` | Once `Accepted` with hash `h`, no conflicting hash can be re-validated in the same round | `engine.rs::PhaseState` |

### `ChallengerFormal.TxEngine` (`crates/xrpl-tx-engine`)

| Theorem | Property Proven | Rust Mirror |
|---|---|---|
| `accountReserve_mono_owner`, `accountReserve_mono_account` | `accountReserve(ownerCount, accountCount)` is monotonically non-decreasing in both arguments | `fees.rs::FeeSettings::account_reserve` |
| `xrpLiquid_le_balance`, `xrpLiquid_add_min` | `xrpLiquid b r ≤ b` and `xrpLiquid b r + min b r = b` | `fees.rs::xrp_liquid` |
| `xrp_conservation_step` | `sum(balances) + feeBurned = INITIAL_SUPPLY` (`10^17` drops) preserved across `Payment`, `AccountCreate`, and `FeeBurn` | `view.rs` / `kani_tx_engine.rs` |
| `no_balance_overflow_step`, `balance_le_max_of_invariant` | Every account balance remains non-negative and `≤ MAX_XRP_DROPS` (`10^17` drops) | `xrpl-codec::K_MAX_NATIVE_N` |
| `no_underflow_payment` | Validated `Payment` satisfies exact sender debit equation without underflow | `view.rs` / `tx/payment.rs` |
| `reserve_enforcement_payment`, `reserve_enforcement_accountCreate` | Non-fee balance reductions respect `accountReserve(ownerCount, 1)`; `AccountCreate` enforces `accountReserve(0, 1)` on destination | `fees.rs` / `tx/payment.rs` |
| `sequence_strictly_increments`, `accounts_sequence_monotone_step` | Every validated non-ticket transaction strictly increments sender's `sequence` by `1` and never decreases any account's `sequence` | `view.rs` / `tx/` |
| `replay_protection_immediate`, `no_future_replay` | A validated transaction can never be validly replayed immediately or after any finite trace of subsequent valid transactions | `view.rs` / sequence enforcement |
| `multi_step_invariant_preservation` | Inductive preservation of XRP conservation, monotonic fee burn, sequence monotonicity, and `MAX_XRP_DROPS` bound across arbitrary `List (Tx N)` | `view.rs` / ledger execution |
