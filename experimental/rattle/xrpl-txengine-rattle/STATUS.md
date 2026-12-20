# xrpl-txengine-rattle — status

Verified XRPL transaction-engine arithmetic kernel, in pure Rattle (`.rt`) with AnTT specs and proofs.
Research-only; not part of the Cargo workspace.

- **State:** every goal proved. No axioms, no `proved = False`, no `unproved` modules.
- **Checked:** 2026-12-19, in the `rattle-dev` container at `/work/experimental-txengine/`, with
  `bazel --output_base=/tmp/bazel-txengine`.
- **Target:** `#![targets("x86_64-linux")]`. Every function is `#[total]`: it never panics, never
  overflows, never divides by zero, and terminates.

## Results

| Command | Result |
|---|---|
| `bazel build //...` | exit 0 — "Build completed successfully" (this is the proof verdict) |
| `bazel test //...` | exit 0 — `//:xrpl_txengine_test` PASSED, 9 passed, 0 failed |
| `bazel run //:xrpl_txengine.dev` | "xrpl_txengine passes its trial" |

Tests: `supply_is_conserved_only_with_the_fee`, `supply_above_the_cap_is_refused`, `fee_burn`,
`reserves`, `fee_levels`, `escalation`, `medians`, `queue`, `swaps`.

## What is proved

Each row is an `ensures` clause that the build checks for all inputs. `sum`, `reserve`, `fee_level`,
`escalated`, `after_fee` and `swap_out` are the definitions in `specs/Lib.antt`;
`max_drops` is 10^17 and `u64_max` is 2^64 − 1. Arithmetic in clauses is on unbounded naturals,
where `-` stops at 0.

### 1. `invariants` (`src/invariants.rt`)

| Function | Clause | Theorem |
|---|---|---|
| `total_drops` | `some` | `result ≡ Some s → s ≡ sum balances × s ≤ 10^17` |
| | `none` | `result ≡ None → 10^17 < sum balances` |
| `xrp_conserved` | `sound` | `result ≡ true → sum after + fee_burned ≡ sum before × sum before ≤ 10^17` |
| | `complete` | `sum after + fee_burned ≡ sum before → sum before ≤ 10^17 → result ≡ true` |
| `burn_fee` (requires `total_before ≤ 10^17`) | `some` | `result ≡ Some t → t + fee_burned ≡ total_before × t ≤ 10^17` |
| | `none` | `result ≡ None → total_before < fee_burned` |
| | `enough` | `fee_burned ≤ total_before → result ≡ Some (total_before - fee_burned)` |
| `account_reserve` | `value` | `result ≡ min (base_reserve + owner_count * inc_reserve) u64_max` |
| | `exact` | if that sum fits in a `u64`, `result` is exactly it |
| | `at_least_base` | `base_reserve ≤ result` |
| `spendable` | `value` | `result ≡ balance - reserve` |
| | `bounded` | `result ≤ balance` |
| | `split` | `reserve ≤ balance → result + reserve ≡ balance` |
| | `locked` | `balance ≤ reserve → result ≡ 0` |
| `spendable_balance` | `value` | `result ≡ balance - reserve base inc owners` (the unsaturated reserve) |
| | `bounded` | `result ≤ balance` |
| | `covered` | `0 < result → result + reserve base inc owners ≡ balance` |
| `can_spend` | `sound` + `complete` | `result ≡ true` exactly when `amount + fee + reserve base inc owners ≤ balance` |

`xrp_conserved` is the supply-conservation statement asked for: it holds exactly when
`total_drops_after + fee_burned == total_drops_before` and the supply is at most 10^17 drops.

### 2. `fees` (`src/fees.rt`)

| Function | Clause | Theorem |
|---|---|---|
| `to_fee_level` | `normal` | `0 < base_fee → result ≡ min (fee_drops * 256 / base_fee) u64_max` |
| | `free` | `base_fee ≡ 0 → result ≡ min ((fee_drops + 1) * 256) u64_max` (no division by zero) |
| | `pays_base` | `base_fee ≤ fee_drops → 256 ≤ result` |
| | `underpays` | `0 < base_fee → fee_drops < base_fee → result < 256` |
| `fee_for_level` | `value` | `result ≡ min (level * base_fee / 256) u64_max` |
| | `base` | `level ≡ 256 → result ≡ base_fee` |
| `escalated_fee_level` | `calm` | `tx_in_ledger ≤ txns_expected → result ≡ 256` |
| | `surge` | beyond a non-zero target, `result ≡ min (multiplier * tx_in_ledger² / txns_expected²) u64_max` |
| | `never_below_multiplier` | `txns_expected < tx_in_ledger → multiplier ≤ result` |
| | `no_target` | a zero target under load gives `u64_max`, not a division by zero |
| `median_fee_level` | `empty` | an empty ledger gives 0 |
| | `middle` | for the middle elements `low`, `high`: `result ≡ (low + high + 1) / 2` and `min low high ≤ result ≤ max low high` |
| `escalation_multiplier` | `floor` | `128000 ≤ result` |
| | `empty` | an empty ledger gives 128000 |
| | `middle` | `result ≡ max ((low + high + 1) / 2) 128000` |
| `required_retry_level` | `value` | `result ≡ min (queued_level * 125 / 100) u64_max` |
| | `raises` | `queued_level ≤ result` |
| `admit` | `open` | `required ≤ paid → OpenLedger` |
| | `queued` | below `required`, at least 256, and (queue has room or `paid` beats the cheapest entry) `→ Queued` |
| | `too_cheap` | below `required` and below 256 `→ Rejected` |
| | `full` | below `required`, queue full, and `paid ≤ lowest_queued` `→ Rejected` |

The four `admit` clauses cover every input, so the decision is fully determined.

### 3. `amm` (`src/amm.rt`)

Valid inputs: reserves `0 < x`, `0 < y`, and `fee ≤ 1000` in units of 1/100,000. This includes
the requested `0 ≤ f < 1000` and also the XLS-30 maximum of exactly 1000. `x`, `y` and `dx` are
any `u64`.

| Function | Clause | Theorem |
|---|---|---|
| `after_fee` | `value` | `result ≡ dx * (100000 - fee) / 100000` |
| | `bounded` | `result ≤ dx` |
| `swap_out` | `value` | `result ≡ y * dx' / (x + dx')`, where `dx'` is `after_fee dx fee` |
| | `never_drains` | `result < y` — stronger than "`dy` never exceeds `y`" |
| | `no_value_created` | `x * y ≤ (x + dx) * (y - result)` |
| | `fee_costs` | `result ≤ y * dx / (x + dx)` — a fee never raises the output |
| `swap` | `some` | `result ≡ Some (nx, ny) → nx ≡ x + dx × ny + swap_out x y dx fee ≡ y × 0 < ny × x * y ≤ nx * ny` |
| | `none` | `result ≡ None → u64_max < x + dx` |

Supporting lemmas, in `proofs/Math.antt` (they cite no goal):

- `out_le`: `y * e / (x + e) ≤ y`
- `out_covered`: `e ≤ dx → y * e / (x + e) * (x + dx) ≤ y * dx`
- `product_kept`: `e ≤ dx → x * y ≤ (x + dx) * (y - y * e / (x + e))`
- `fee_lowers`: `0 < x → e ≤ dx → y * e / (x + e) ≤ y * dx / (x + dx)`

The only loop invariant is `total_drops`'s, in `proofs/Invariants.antt`. All other goals,
including every overflow, cast and division goal, are closed by the default tactic `auto`.

## Design decisions worth reviewing

- **The fee is taken from the input before the swap, in two rounded-down steps.** `rippled`
  computes `swapAssetIn` in one step on its own number type. The one-step integer form
  `y * dx * (100000 - fee)` can exceed `u128` near 10^17, so this kernel rounds `dx'` down first.
  Both roundings favor the pool, and the result can differ from `rippled`'s by rounding. This
  models the invariant; it is not a bit-exact port.
- **There is no AMM swap code in `crates/xrpl-tx-engine` to mirror yet**, so `amm.rt` is written
  from XLS-30. `invariants.rt` and `fees.rt` follow the crate where it has the arithmetic
  (`XRPNotCreated`, `account_reserve`, `xrp_liquid`); the `TxQ` escalation follows `rippled`,
  since the crate has none.
- **`to_fee_level` with a zero base fee** shifts both sides by one drop, a simplification of
  `rippled`'s `getFeeLevelPaid`, which uses the default base fee when it is non-zero.
- **`xrp_conserved` takes balances as two `u64` lists**, not ledger entries. Extracting those
  balances from `AccountRoot`, `PayChannel`, `Escrow` and `Sponsorship` entries is outside this
  kernel.
- **`median_fee_level` doesn't require its input sorted.** Its theorem is about the two middle
  elements, whatever the order.

## Checks beyond the build

- **A bug the prover found:** the first `can_spend` compared the spend against the saturated
  spendable balance, and accepted a zero spend from an account below its reserve. The `sound`
  goal failed with the counterexample `balance = 0, base_reserve = 1`. It now compares widened
  sums, and a test pins the case.
- **Planted bugs:** ten mutants were each refused by the prover: an off-by-one supply cap, a
  conservation check that ignores the fee, a reserve without the owner term, a fee level scaled
  by 255, a missing zero-target guard, a median rounded past `high`, a full queue that admits a
  tie, a swap output rounded up, a swap that ignores the input in its denominator, and a fee that
  is added instead of taken.
- One test vector of mine was wrong (`90_074` for `90_081`) and failed the first `bazel test`
  run; the code was right.

## Layout

| Path | Contents |
|---|---|
| `src/lib.rt` | modules and the `Admission` enum |
| `src/{invariants,fees,amm}.rt` | code and contracts |
| `src/tests.rs` | 9 run-time tests |
| `specs/Lib.antt` | the definitions that contracts use (trusted; 45 lines) |
| `proofs/Invariants.antt` | the loop invariant of `total_drops` |
| `proofs/Lib.antt` | default tactic and the two answered AMM goals |
| `proofs/Math.antt` | the swap lemmas |

## Reproduce

```sh
cd /work/experimental-txengine
bazel --output_base=/tmp/bazel-txengine build //...
bazel --output_base=/tmp/bazel-txengine test //...
```
