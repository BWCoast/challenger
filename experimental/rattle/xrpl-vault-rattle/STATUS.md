# xrpl-vault-rattle — status

Verified XRPL Vault (XLS-65/66) share accounting and Escrow time-lock kernel, in pure Rattle
(`.rt`) with AnTT specs and proofs. Research-only; not part of the Cargo workspace.

- **State:** every goal proved. No axioms, no `proved = False`, no `unproved` modules, no holes.
- **Checked:** 2026-12-20, on a Linux build host, with the Rattle checkout at `$HOME/rattle`
  (`MODULE.bazel` points at its `rattle/` folder) and an isolated Bazel output base.
- **Target:** `#![targets("x86_64-linux")]`. All 14 functions are `#[total]`: they never panic,
  never overflow, never divide by zero, and terminate.

## Results

| Command | Result |
|---|---|
| `bazel build //...` | exit 0 — "Build completed successfully" (this is the proof verdict) |
| `bazel test //...` | exit 0 — `//:xrpl_vault_test` PASSED, 14 passed, 0 failed |
| `bazel run //:xrpl_vault.dev` | "xrpl_vault passes its trial" |
| `tools/mutants.py` | 20 of 20 planted bugs refused by the prover |

## What is proved

Each row is an `ensures` clause that the build checks for all `u64` (vault) or `u32` (escrow)
inputs, or a theorem in `proofs/` about the definitions in `specs/Lib.antt`. Arithmetic in
clauses is on unbounded naturals: `/` rounds down and `-` stops at 0. Below, `a` is an asset
amount, `s` a share amount, `A` the vault's total assets and `S` its outstanding shares.

### 1. `vault` (`src/vault.rt`)

Every conversion returns `Option<u64>`; `None` is a refusal. Products are taken in `u128`.

| Function | Result | Rounds | Refuses |
|---|---|---|---|
| `preview_deposit(a, A, S)` | shares `a * S / A`; `a` in an empty vault | down | zero shares, `a = 0`, `A = 0 < S`, result over `u64` |
| `preview_mint(s, A, S)` | assets `(s * A + S - 1) / S`; `s` in an empty vault | up | `s = 0`, exactly one of `A`, `S` zero, result over `u64` |
| `preview_withdraw(a, A, S)` | shares `(a * S + A - 1) / A` | up | `a = 0`, `a > A`, `S = 0` |
| `preview_redeem(s, A, S)` | assets `s * A / S` | down | `s = 0`, `s > S` |

**Rounding direction** (two-sided, so the result is exactly the floor or the ceiling):

| Function | Clauses | Theorem |
|---|---|---|
| `preview_deposit` | `rounds_down`, `tight` | `sh * A ≤ a * S < (sh + 1) * A` — the user gets at most the exact shares |
| `preview_redeem` | `rounds_down`, `tight` | `out * S ≤ s * A < (out + 1) * S` — the user gets at most the exact assets |
| `preview_mint` | `rounds_up`, `tight` | `s * A ≤ cost * S < s * A + S` — the user pays at least the exact assets |
| `preview_withdraw` | `rounds_up`, `tight` | `a * S ≤ sh * A < a * S + A` — the user burns at least the exact shares |

Each function also has `priced` (the result equals the `specs` definition) and `accepts` /
`rejects` clauses, which together fix the result for every input.

**No free shares / no round-trip extraction:**

| Where | Theorem |
|---|---|
| `round_trip_quote.no_extraction` | the code `preview_redeem(preview_deposit(a))` at one price returns `out ≤ a` |
| `round_trip.no_extraction` | deposit, then redeem the minted shares from the vault as the deposit left it: `out ≤ a` |
| `round_trip.vault_keeps` | after that round trip the vault holds `na ≥ A`, with `na + out ≡ A + a` and the supply unchanged |
| `VaultTheorems.no_free_shares` | `redeem_assets (deposit_shares a A S) A S ≤ a`, for **every** `a`, `A`, `S` (no validity premise needed) |
| `VaultTheorems.no_extraction` | the same against the state `(A + a, S + shares)` |
| `VaultTheorems.mint_then_redeem` | minting `s` shares and redeeming them returns at most the mint's cost |
| `VaultTheorems.deposit_never_beats_mint` | `mint_assets (deposit_shares a A S) A S ≤ a` |
| `VaultTheorems.withdraw_burns_enough` | the shares a withdrawal burns are worth at least `a` |
| `VaultTheorems.redeem_never_beats_withdraw` | `withdraw_shares (redeem_assets s A S) A S ≤ s` |

**Zero-share / inflation-attack guard and solvency:**

| Where | Theorem |
|---|---|
| `preview_deposit.zero_share_guard` | `0 < A → a * S / A ≡ 0 → result ≡ None` |
| `preview_deposit.nonzero` | `result ≡ Some sh → 0 < sh × 0 < a` — an accepted deposit always mints shares |
| `VaultTheorems.dust_mints_nothing`, `nothing_minted_is_dust` | the refused case is exactly `a * S < A`: a deposit worth less than one share |
| `VaultTheorems.deposit_loss_bound` | an accepted deposit loses less than one share's price to rounding |
| `preview_redeem.solvent` | `out ≤ A` (`assets_out ≤ total_assets`) |
| `preview_redeem.last_out` | redeeming the whole supply pays exactly `A` |
| `preview_withdraw.bounded` | `0 < sh ≤ S` |
| `apply_deposit.price_never_falls` | `A * S' ≤ A' * S` — a deposit never dilutes existing holders |
| `apply_redeem.price_never_falls` | the same after a redemption |
| `apply_redeem.solvent`, `some` | `out ≤ A`, `A' + out ≡ A`, `S' + s ≡ S` |
| `apply_redeem.nothing_stranded` | `S' ≡ 0 → A' ≡ 0` — no assets are left without shares |
| `apply_deposit.backed` | after a deposit, `0 < A'` and `0 < S'` |

### 2. `escrow` (`src/escrow.rt`)

`now` is the parent ledger's close time; `None` is an absent `FinishAfter` / `CancelAfter`.

| Function | Clause | Theorem |
|---|---|---|
| `is_after` | `strict`, `not_yet` | `true` exactly when `mark < now` |
| `can_finish` | `not_early` | `finish_after ≡ Some fa → result ≡ true → fa < now` — cannot finish before `FinishAfter` |
| | `not_expired` | `cancel_after ≡ Some ca → result ≡ true → now ≤ ca` — cannot finish after expiry |
| | `too_early`, `too_late` | the same two facts, as refusals |
| | `complete` | if both locks allow it, the result is `true` |
| `can_cancel` | `not_early` | `cancel_after ≡ Some ca → result ≡ true → ca < now` — cannot cancel before `CancelAfter` |
| | `needs_expiry` | without `CancelAfter`, never |
| | `too_early`, `complete` | `true` exactly when `ca < now` |
| `times_ordered` | `some_lock`, `window` | `EscrowCreate` needs one of the times, and `fa < ca` if both |
| `create_open` | `finish_ahead`, `cancel_ahead`, `not_cancellable`, `not_finishable` | a creatable escrow is neither expired nor finishable yet |
| `phase` | `finishable`, `cancellable`, `locked` | each of the three phases holds **iff** its side of `can_finish` / `can_cancel` does; they never overlap |

Theorems on the definitions (`proofs/EscrowTheorems.antt`):

- `exclusive`: `can_finish now fa ca ≡ true → can_cancel now ca ≡ true → ⊥`, for all times and
  all combinations of present and absent fields.
- `finish_not_early`, `finish_not_after_expiry`, `cancel_not_early`, `cancel_needs_expiry`.
- `expiry_final`: once cancellable, an escrow stays cancellable at every later close time and
  is never finishable again.
- `locked_before`: at or before `FinishAfter`, it cannot finish.
- `finish_window`, `window_nonempty`: an escrow that `times_ordered` accepts can finish at
  `FinishAfter + 1`, and throughout `(FinishAfter, CancelAfter]`.
- `never_stuck`: with both times, after `FinishAfter` one of the two transactions always passes.

### How the proofs go

The default tactic `auto` closes every goal except two, including all overflow, cast and
division goals and the code-level `no_extraction` clauses. The two answered by hand are the
`price_never_falls` clauses of `apply_redeem` and `round_trip` (`proofs/Lib.antt`, with three
lemmas in `proofs/Math.antt`). There are no loops, so `proofs/Invariants.antt` isn't needed.

## Design decisions worth reviewing

- **This models the integral path, not `Number`.** `deposit_withdraw.rs` has an exact path for
  XRP and MPT assets (`integral_shares`: `outstanding * assets / total` in `u128`, rounded down),
  and `preview_deposit` is that formula. IOU vaults go through `Number` with 16–19 significant
  digits and `TowardsZero`; that arithmetic is not modeled, and nothing here is a bit-exact port.
- **`preview_mint` and `preview_withdraw` have no direct counterpart in the transactors.**
  `VaultDeposit` takes assets and `VaultWithdraw` takes either; the withdraw-by-assets path
  converts with `assets_to_shares` (`ToNearest`, or truncation under `fix340`) and then pays
  `shares_to_assets` of the result. The kernel uses the ERC-4626 rule instead: rounding up
  whenever the user names the output. `redeem_never_beats_withdraw` and `withdraw_burns_enough`
  say why that is the safe direction.
- **An empty vault mints 1:1.** The crate mints `assets * 10^Scale`; `Scale` only applies to IOUs
  and is left out.
- **Refusals follow the crate.** Shares outstanding against zero assets is `tecPRECISION_LOSS`
  there and `None` here; a deposit that mints no shares is refused in both. Assets with no
  shares outstanding (`A > 0`, `S = 0`) also refuses every deposit, in both.
- **`preview_redeem` may pay zero** (worthless shares can be burned). `VaultWithdraw` refuses
  a zero payout from a funded vault under `fix340`; a caller that wants that adds the check.
- **Withdrawal fees, `LossUnrealized`, `AssetsAvailable` vs `AssetsTotal`, `AssetsMaximum` and
  the final-withdrawal payout are outside the kernel.** `total_assets` is whatever total the
  caller prices against.
- **The escrow kernel covers only the time checks.** Conditions, bytecode, authorization and
  balances are not modeled. `times_ordered` leaves out the rule that an escrow without
  `FinishAfter` needs a condition or bytecode.

## Checks beyond the build

- **Planted bugs:** `tools/mutants.py` plants 20 bugs one at a time and runs the prover on each;
  all 20 are refused. Vault: deposit rounded up, no zero-share guard, a first deposit that mints
  one share, a deposit priced against zero assets, mint rounded down, withdraw rounded down,
  withdraw beyond the vault's assets, redeem rounded up, redeem beyond the supply, a deposit
  not credited, a redeem that doesn't burn, a redeem that doesn't debit. Escrow: a non-strict
  `after`, finish ignoring expiry, finish before `FinishAfter`, cancel without `CancelAfter`,
  cancel at any time, create with equal times, create with no time, a locked escrow reported
  finishable.
- **Not vacuous:** each `Some`-guarded clause is paired with an `accepts` clause that forces
  `Some` on valid input, so the guarded clauses can't hold by never applying.
- **Tests:** 14 run-time tests, including the donation attack step by step and an exhaustive
  sweep of every state and amount up to 40 for the round-trip properties.
- The first run had one contract error (a clause called a Rattle function, which clauses can't)
  and two proof-file errors; no counterexample to any stated property was found.

## Layout

| Path | Contents |
|---|---|
| `src/lib.rt` | modules and the `Phase` enum |
| `src/vault.rt` | the four previews, `apply_deposit`, `apply_redeem`, `round_trip_quote`, `round_trip` |
| `src/escrow.rt` | `is_after`, `times_ordered`, `create_open`, `can_finish`, `can_cancel`, `phase` |
| `src/tests.rs` | 14 run-time tests |
| `specs/Lib.antt` | the definitions that contracts use (trusted; 81 lines) |
| `proofs/Lib.antt` | default tactic and the two answered goals |
| `proofs/Math.antt` | lemmas for those two goals |
| `proofs/VaultTheorems.antt` | rounding, round-trip, guard and solvency theorems |
| `proofs/EscrowTheorems.antt` | mutual exclusion and liveness theorems |
| `tools/mutants.py` | the mutation check |

## Reproduce

On a Linux build host with Rattle at `$HOME/rattle` (adjust the `local_path_override` in
`MODULE.bazel` if the checkout is elsewhere):

```sh
cd xrpl-vault-rattle
bazel --output_base=/tmp/bazel-vault build //...
bazel --output_base=/tmp/bazel-vault test //...
BAZEL="bazel --output_base=/tmp/bazel-vault" python3 tools/mutants.py
```
