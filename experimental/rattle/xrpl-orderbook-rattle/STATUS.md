# xrpl-orderbook-rattle — status

Experimental, research-only. Rattle (`.rt`) kernels of the three pure decisions behind offer crossing in
`crates/xrpl-tx-engine/src/tx/offer.rs` and `crates/xrpl-tx-engine/src/tx/flow/`, with AnTT specifications and
machine-checked proofs. Not part of the Cargo workspace; nothing here is wired into Challenger.

Last verified: 2026-12-20 01:00 UTC, on the Linux build host (Rattle checkout `3237c1496` at `$HOME/rattle`,
Bazel 9.3.1, isolated `--output_base=/tmp/bazel-orderbook`).

## Results

| Check | Command | Result |
|---|---|---|
| Proofs (library and its tests) | `bazel --output_base=/tmp/bazel-orderbook build //:xrpl_orderbook` | exit 0, "Build completed successfully", no axioms listed |
| Run-time tests | `bazel --output_base=/tmp/bazel-orderbook test //...` | `//:xrpl_orderbook_test PASSED`, 10 passed, 0 failed |
| Mutation checks (27 deliberate bugs) | `bazel run //:xrpl_orderbook.dev` on each mutant | 26 refused by the prover; 1 accepted, and it is an equivalent mutant (see below) |

`BUILD.bazel` has no `proved = False`, no `unproved` modules and no `axioms`. No contract was weakened and no
`requires` was strengthened to get a pass. All 9 functions are `#[total]`.

To reproduce, point `MODULE.bazel`'s `local_path_override` at `$HOME/rattle/rattle` and run the two commands above
from this folder.

## Naming

Amounts are `u64`. An offer `(pays, gets)` is the ledger's `(TakerPays, TakerGets)`: its owner receives `pays` and
delivers `gets`. Its quality is the rate `pays / gets`, as in `rippled`, and a smaller rate is better for whoever
takes the offer. So:

- the taker delivers up to `taker_gets` and wants `taker_pays` for it;
- the maker delivers `maker_gets` (the asset of `taker_pays`) and wants `maker_pays` (the asset of `taker_gets`);
- a fill is `(filled_maker_gets, filled_taker_pays)`: what the maker delivers, and what the taker pays for it.

In the proofs these are `tg`, `tp`, `mg`, `mp`, `out` and `inp`.

## What is proved

Every function is `#[total]`: Rattle proves that it never panics, never overflows, never divides by zero and
terminates, for all inputs that meet its `requires`. Only `ceil_div` (`0 < d`) and `settle` have one. Each `ensures`
states that the result equals a function in `specs/`, so a theorem about that function is a theorem about the
compiled code.

### 1. `quality` — `src/quality.rt`, `specs/Quality.antt`, `proofs/QualityTheorems.antt`

Code: `wide_mul(a, b) -> u128`, proved equal to `a * b` with no overflow; `quality_le`, `quality_lt`, `quality_eq`,
proved equal to `le`, `lt`, `same`, that is `a_pays * b_gets ≤ / < / = b_pays * a_gets` on unbounded naturals.

| Theorem | Statement |
|---|---|
| `le_sound`, `le_complete`, `le_refutes` (and for `lt`, `same`) | the Boolean result decides the proposition `Le` / `Lt` / `Same` |
| `le_refl` | reflexive |
| `le_total` | total: `Le a b ⊎ Le b a` |
| `le_trans` | transitive, when the middle offer has `0 < gets` |
| `le_trans_needs_gets` | that premise is necessary: `(1,1) ≤ (0,0) ≤ (0,1)` but not `(1,1) ≤ (0,1)` |
| `le_antisym`, `same_le` | antisymmetric up to equivalence: `Le a b → Le b a → Same a b`, and back |
| `same_refl`, `same_sym`, `same_trans` | `Same` is an equivalence (transitive for `0 < gets` in the middle) |
| `le_same_left`, `le_same_right` | `Le` respects `Same` |
| `lt_is_not_ge`, `lt_not_ge`, `not_ge_lt`, `trichotomy` | `lt a b` is exactly `not (le b a)`; exactly one of `<`, same, `>` |
| `lt_irrefl`, `lt_le`, `lt_trans`, `lt_of_le_of_lt`, `lt_of_lt_of_le` | the strict order (`lt_trans` needs no premise) |
| `quality_le_refl`, `quality_le_total`, `quality_le_trans`, `quality_le_antisym` | the same laws for what the compiled `quality_le` returns |

The order is a total preorder on offers with a non-zero `gets`. The empty offer `(0, 0)` compares both ways with
everything, so no cross-multiplied order can be transitive through it; `le_trans_needs_gets` records that.

### 2. `crossing` — `src/crossing.rt`, `specs/Crossing.antt`, `proofs/CrossingTheorems.antt`

Code: `offers_cross(taker_gets, taker_pays, maker_gets, maker_pays, is_passive)`, proved equal to `cross`: all four
amounts non-zero, and the maker's offer `(maker_pays, maker_gets)` compared with the taker's limit
`(taker_gets, taker_pays)` by `lt` if passive and `le` otherwise.

| Theorem | Statement |
|---|---|
| `zero_taker_gets`, `zero_taker_pays`, `zero_maker_gets`, `zero_maker_pays` | a zero amount never crosses, passive or not |
| `cross_live` | crossing implies all four amounts are non-zero |
| `normal_weak`, `normal_complete` | a normal offer crosses iff live and `mp * tp ≤ tg * mg` |
| `passive_strict`, `passive_complete` | a passive offer crosses iff live and `mp * tp < tg * mg` |
| `equal_rate_normal`, `equal_rate_passive` | at exactly the taker's rate a normal offer crosses and a passive one does not |
| `passive_implies_normal` | passive is the stricter test |
| `passive_is_normal_and_not_same` | the two differ only at equal rates |
| `cross_weak` | either way, the maker's rate is within the taker's limit |
| `cross_better_maker` | an offer that crosses a maker crosses every live maker of at least as good a rate |

This is the exact-rational form of `OfferCreate`'s threshold, which is the taker's rate stepped by
`Quality::next_better` under `tfPassive`.

### 3. `fill` — `src/fill.rt`, `specs/Fill.antt`, `proofs/FillLemmas.antt`, `proofs/FillTheorems.antt`

Code: `ceil_div(n, d)` on `u128`; `compute_fill(taker_gets, taker_pays, maker_funded_gets, maker_funded_pays)`,
proved equal to `(out, inp)`; `cross_fill`, which fills only if `offers_cross`; and `settle`, which moves a fill
between four balances.

The fill is `out = min(taker_pays, maker_funded_gets)`, unless its cost exceeds `taker_gets`, and then
`out = floor(taker_gets * maker_funded_gets / maker_funded_pays)`. In both cases
`inp = ceil(out * maker_funded_pays / maker_funded_gets)`. A funded offer with a zero side fills nothing. All products
are taken in `u128`.

`compute_fill`'s own contract carries `funded`, `wanted`, `budget`, `asked` and `no_value_created`, so those five are
proved directly on the compiled code as well as on the specification.

| Theorem | Statement |
|---|---|
| `fill_funded` | funded clamping: `out ≤ mg` |
| `fill_wanted`, `fill_budget`, `fill_asked` | `out ≤ tp`, `inp ≤ tg`, `inp ≤ mp` |
| `fill_no_value_created` | `out * mp ≤ inp * mg`: the taker pays at least the maker's rate |
| `fill_rounding_tight`, `fill_inp_least` | conservative rounding is exact: `inp * mg < out * mp + mg`, and `inp` is the least payment that covers `out` |
| `fill_no_payment_for_nothing`, `fill_no_output_for_nothing` | `out ≡ 0` iff `inp ≡ 0` |
| `fill_zero_maker_gets`, `fill_zero_maker_pays`, `fill_zero_taker_gets`, `fill_zero_taker_pays` | a zero amount on either offer fills `(0, 0)` |
| `fill_maximal` | `out ≡ min tp mg`, or one more unit would cost more than the taker has |
| `fill_remainder_quality` | what is left of the maker's offer is at least as good a rate as the offer was |
| `fill_cross_full` | if the offers cross, the taker is never the limit: `out ≡ min tp mg`, and `0 < out`, `0 < inp` |
| `fill_cross_limit` | if the offers cross, the taker pays within its own limit rate: `inp * tp ≤ tg * out` |
| `fill_cross_exhausts` | if the offers cross, the taker gets all of `tp`, or the maker's funded offer is consumed at exactly `(mg, mp)` |
| `cross_fill_rests`, `cross_fill_passive_equal`, `cross_fill_trades`, `cross_fill_safe` | `cross_fill` moves nothing unless the offers cross (so nothing for a passive offer at an equal rate), and otherwise has every guarantee above |

Conservation is `settle`'s contract: `conserves_x` and `conserves_y` state that each asset's total over the two
parties is unchanged, and `taker_paid`, `taker_got`, `maker_got`, `maker_paid` state where each amount went. It needs
the fill to be covered by the balances and each asset's total to fit in a `u64`; given those, no subtraction
underflows and no addition overflows.

Lemmas: `ceil_upper`, `ceil_tight`, `ceil_le`, `ceil_pos`, `cost_le_asked`, `cost_of_all`, `limited_lt`, `fill_cases`.

## Mutation checks

Each mutant was checked alone with `bazel run //:xrpl_orderbook.dev`, and the sources were then restored and rebuilt.

Refused (26):

- `quality`: `<` for `<=` in `quality_le`; the wrong pairs multiplied; `wide_mul` multiplying in `u64` (overflow goal);
  `quality_lt` reversed.
- `crossing`: passive accepting an equal rate; normal requiring a strictly better rate; the passive flag inverted; the
  zero test on `maker_pays` removed; the zero test on `taker_pays` removed; the wrong cross product.
- `fill`: `ceil_div` rounding down; no funded clamp; either zero test removed (division by zero); the limited fill
  dividing by the wrong side; the payment rounded down; the budget test off by one; the taker charged its whole
  budget when limited; `settle` crediting the wrong amount; `settle` not debiting the maker; `cross_fill` filling
  without crossing.
- Specification and code changed together, so that only the theorems can object: passive crossing at an equal rate;
  payment rounded down; no funded clamp.
- False theorems: transitivity with no premise on the middle offer; "the payment is never rounded".

Accepted (1): removing the `taker_gets == 0` test from `offers_cross`. This mutant is equivalent. With the other three
amounts non-zero, `maker_pays * taker_pays > 0 = taker_gets * maker_gets`, so neither comparison holds and the
function still returns `false`. The prover is right to accept it, and the test is kept for clarity.

## Limits

- Amounts are plain `u64` integers. The production code works on `STAmount` (a 54-bit mantissa and an exponent) and on
  a packed, rounded `Quality`. This crate models the exact rational order and the direction of rounding, not
  `STAmount`'s normalization or `Quality`'s loss of precision.
- `compute_fill` covers one taker against one maker. Transfer fees, `tfSell`, `tfFillOrKill`, `tfImmediateOrCancel`,
  tick sizes, multi-offer strands and AMM offers are out of scope.
- There is no differential test against the production crate yet, unlike `xrpl-consensus-rattle`. The run-time tests
  check the kernels against their stated properties over small grids and at the `u64` extremes.
- `le_trans` and `same_trans` hold only for a middle offer with a non-zero `gets`; this is a fact about the
  mathematics, and `le_trans_needs_gets` proves it.
