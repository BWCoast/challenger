# xrpl-consensus-rattle — status

Experimental, research-only. Rattle (`.rt`) kernels of four pure pieces of `crates/xrpl-consensus`, with AnTT
specifications and machine-checked proofs. Not part of the Cargo workspace; nothing here is wired into Challenger.

Last verified: 2026-12-19 16:12 UTC, on an x86-64 Linux host (
Rattle checkout `3237c1496`, Bazel 9.3.1, isolated `--output_base=/tmp/bazel-consensus`).

## Results

| Check | Command | Result |
|---|---|---|
| Proofs (library and its tests) | `bazel --output_base=/tmp/bazel-consensus build //:xrpl_consensus` | exit 0, "Build completed successfully", no axioms listed |
| Run-time tests | `bazel --output_base=/tmp/bazel-consensus test //...` | `//:xrpl_consensus_test PASSED`, 10 passed, 0 failed |
| Plain-Rust mirror, same unit tests | `cd differential && cargo test --offline` | 10 passed, 0 failed |
| Differential vs. production `xrpl-consensus` | same command, `tests/differential.rs` | 6 passed, 0 failed |
| Mutation checks (11 deliberate bugs) | `.dev` on a scratch copy | all 11 refused by the prover |

`BUILD.bazel` has no `proved = False`, no `unproved` modules and no `axioms`. No contract was weakened to get a pass.

Mutations that the prover refused: rounding by `res / 3`; wrong saturation value; `n / 4` in the quorum; tally that
forgets to mark a validator; tally that counts position `unl_size`; swapped comparison; wrong salt index; `Late`
threshold 75; `>` instead of `>=` on the time cutoff; no counter reset on a transition; and a spec with
`pct Stuck = 60`, which breaks the tightening theorems.

## What is proved

Every function below is `#[total]`: Rattle proves it never panics, never overflows, never indexes out of bounds and
terminates, for all inputs that meet its `requires` (only `tick` has one). Each `ensures` states that the result equals
a function in `specs/`, so a theorem about that function is a theorem about the compiled code.

### 1. `timing` — `src/timing.rt`, `specs/Timing.antt`, `proofs/TimingTheorems.antt`

Code: `round_close_time(close_time: u32, resolution: u8) -> u32` and `eff_close_time(..)`, proved equal to
`round` and `eff`.

| Theorem | Statement |
|---|---|
| total, panic-free | `#[total]` on both functions, no `requires` |
| `round_zero` | `round 0 r ≡ 0` (the disagreement sentinel is kept) |
| `round_fits` | `round t r ≤ 4294967295` |
| `round_multiple` | unless saturated, `round t r % res r ≡ 0` |
| `round_error` | for `t ≤ u32::MAX`: `round t r ≤ t + res r / 2` and `t ≤ round t r + res r / 2` |
| `round_mono` | `a ≤ b → round a r ≤ round b r` |
| `round_idempotent` | for `t ≤ u32::MAX`: `round (round t r) r ≡ round t r` |
| `eff_zero`, `eff_fits` | `eff 0 r p ≡ 0`; `eff t r p ≤ 4294967295` |
| `eff_after_parent` | `0 < t → parent < u32::MAX → parent < eff t r parent` |

Helpers: `floor_eq`, `floor_mod`, `floor_mono`, `floor_add`, `res_pos`, `half_small`, `raw_mono`.
`res r = max r 1`, so the error bound is half of the effective resolution. The bound holds through saturation too.

### 2. `quorum` — `src/quorum.rt`, `specs/Quorum.antt`, `proofs/QuorumLemmas.antt`, `proofs/QuorumTheorems.antt`

Code: `quorum(n) = n - n / 5`, proved equal to `(n * 80 + 99) / 100` for every `usize` with no overflow;
`calculate_quorum(unl, effective)`, proved equal to `rippled`'s `max(ceil(0.8·eff), ceil(0.6·unl))` with its
`0` and `1` cases; `tally(signers, unl_size)`, a bitmap-deduplicated count, proved equal to
`count unl_size (member signers)` — the number of UNL positions below `unl_size` that occur in `signers`;
`is_quorum_met`, proved equal to `met`.

| Theorem | Statement |
|---|---|
| `quorum_ceil` | `4n ≤ 5·quorum n < 4n + 5`, so `quorum n` is exactly `ceil(0.8 n)` |
| `quorum_le`, `quorum_code` | `quorum n ≤ n`; `quorum n ≡ n - n / 5` |
| `calculate_full` | `0 < n → calculate n n ≡ quorum n` |
| `tally_le_unl` | the tally never exceeds the UNL size |
| `tally_le_signers` | the tally never exceeds the number of signatures |
| `tally_repeat` | a signature from a validator already present changes nothing |
| `tally_outside` | a signature from outside the UNL changes nothing |
| `tally_new` | a first signature from a trusted validator adds exactly 1 |
| `overlap` | `count n p + count n q ≤ n + count n (both p q)` |
| `quorum_overlap` | two quorums share at least 60% of the UNL: `3n ≤ 5·count n (both p q)` |
| `no_two_quorums` | if every validator in both sets is Byzantine and `5·count n byzantine < n`, two sets cannot both reach quorum |
| `byzantine_safety` | the same for the compiled `is_quorum_met` on two signer lists: `met n a ≡ true → met n b ≡ true → ⊥` |

Lemmas: `count_le`, `count_ext`, `count_mono`, `count_union`, `count_bump`, `count_mark`, `count_unseen`,
`count_fresh`, `count_done`, `count_one`, `replicate_next`, `step_marked`, `step_outside`, `step_repeat`.

`byzantine_safety` reads: honest validators sign at most one of two conflicting ledgers, so everyone who signed both
is Byzantine; with fewer than 20% Byzantine the two ledgers cannot both be fully validated. The counting argument
would hold up to 60%; the theorem is stated at the 20% the task asked for.

### 3. `canonical` — `src/canonical.rt`, `specs/Canonical.antt`, `proofs/CanonicalLemmas.antt`, `proofs/CanonicalTheorems.antt`

Code: `account_key(account, salt)`, proved equal to `xor_bytes`; `key_less(a, b)`, proved equal to `lex_lt`;
`canonical_less(a, b, salt)`, proved equal to `less salt a b = lex_lt (a ^ salt) (b ^ salt)`. All on `[u8; 20]`.

| Theorem | Statement |
|---|---|
| `lex_irreflexive`, `less_irreflexive` | `less salt a a ≡ false` |
| `lex_asymmetric`, `less_asymmetric` | `less salt a b ≡ true → less salt b a ≡ false` |
| `lex_transitive`, `less_transitive` | `a < b → b < c → a < c` |
| `lex_connected`, `less_connected` | if neither is less, the accounts are equal |
| `less_trichotomy` | `a < b`, or `a ≡ b`, or `b < a` |
| `xor_involutive`, `xor_injective`, `xor_length` | salting is its own inverse, so distinct accounts get distinct keys |
| `sorted_unique` | two `Sorted salt` lists holding the same accounts are the same list |

Determinism has two parts. The comparator is a total function of `(salt, a, b)` by its `ensures`. And
`sorted_unique` shows the canonical order of a set of accounts under a salt is unique, whatever order they arrived in.

### 4. `dispute` — `src/dispute.rt`, `specs/Dispute.antt`, `proofs/DisputeTheorems.antt`

Code: `cutoff_time_pct`, `cutoff_pct`, `next_state`, `is_terminal`, `get_needed_weight`, `tick` (one `update_vote`
round of the stage machine) and `new_position` (the proposing vote rule), each proved equal to its spec. Stages
`Init → Mid → Late → Stuck` at `0 / 50 / 85 / 200`% of round time, thresholds `50 → 65 → 70 → 95`%.

| Theorem | Statement |
|---|---|
| `pct_bounds` | `50 ≤ pct s ≤ 95` |
| `pct_next`, `pct_next_strict` | the next stage never needs less, and strictly more before `Stuck` |
| `pct_monotone`, `pct_strict`, `time_monotone` | thresholds and time cutoffs rise with the stage |
| `needed_tightens` | `get_needed_weight` never returns less than the current stage's threshold |
| `needed_moves`, `needed_stays` | a transition goes only to the next stage, after `minimum_rounds` and past its cutoff |
| `tick_step`, `tick_required`, `tick_tightens` | one round raises the stage by at most one and the threshold never drops |
| `tick_stuck`, `run_stuck` | `Stuck` is absorbing |
| `run_rank`, `run_tightens` | over any run of rounds, stage and threshold never go back |
| `transitions_rank`, `transitions_bound` | over any run, `rank s + transitions ≤ 3`: at most three transitions ever |
| `tick_progress`, `rounds_left`, `left_le`, `left_zero` | each late round uses up one of a bounded number of rounds |
| `stuck_within` | from any stage and counter, `3 · max minr 1` rounds at ≥ 200% end in `Stuck` |
| `position_tightens`, `position_stage` | a YES that survives a higher threshold survives every lower one |
| `weight_le`, `unanimous_yes`, `unanimous_no` | weight is at most 100; unanimous support passes every stage; none passes none |

## Differential testing

`tools/mirror.py` strips the Rattle-only syntax (contract clauses, `#[total]`, `#![targets]`) from `src/*.rt` and
writes plain Rust to `differential/src/`. The function bodies are byte-for-byte the verified ones. `differential/`
is a stand-alone Cargo package (own `[workspace]`, own lock file) that depends on `crates/xrpl-consensus` by path.

- `round_close_time` and `eff_close_time` against `xrpl_consensus::timing`: all 256 resolutions, edges and random inputs.
- `quorum` and `calculate_quorum` against `validation::calculate_quorum`: UNL sizes to 3,000 and a few large ones.
- `tally` and `is_quorum_met` against a `BTreeSet`.
- `account_key`, `key_less`, `canonical_less` against XOR then array comparison, as `decode_ordered_tx` sorts.
- `get_needed_weight` and cutoffs against `ConsensusParms::rippled_modern()`.
- `tick` plus `new_position` against a live `DisputedTx::update_vote` over 4,000 random 40-round disputes.

## Differences from the production code, and limits

- **Fixed parameters.** `dispute` hard-codes the `rippled_modern()` progression. The crate's `Default` parameters
  (`75%`, `85%`) are not covered.
- **`percent_time` is `u32`**, not `i32`. Negative values are not modelled.
- **`tick` has `requires { counter < 4294967295 }`.** Production uses `usize += 1`.
- **`quorum` specs are unsaturated.** Production uses `saturating_mul(80)`; the two differ only above
  `usize::MAX / 80` validators.
- **Validators are UNL positions**, not 20-byte node IDs, and the tally takes one ledger's signer list. Negative UNL,
  trust changes, sequence enforcement and signature checks are not modelled.
- **`canonical` covers the 20 account bytes.** Production pads the key to 32 bytes; the padding is the same salt tail
  for every transaction, so it never decides. The `SeqProxy` and `tx_id` tie-breakers and the sort itself are not here.
- **`round_error` and `round_idempotent` assume `t ≤ u32::MAX`**, which the code's `u32` argument guarantees.
- **Not covered:** `get_next_ledger_time_resolution`, `median_close_offset`, `ConsensusTimer`,
  `participants_needed`, `DisputedTx::stalled`, the non-proposing vote rule, and vote bookkeeping (`set_vote`).
- **Trust.** A verdict rests on the Rattle compiler, the AnTT checker and what the specs say. Rattle is an unaudited
  research preview. Stack and heap exhaustion are outside the `#[total]` guarantee.

## Layout

| Path | Contents |
|---|---|
| `src/{timing,quorum,canonical,dispute}.rt`, `src/lib.rt` | verified code and contracts |
| `src/tests.rs` | 10 run-time tests (Rust dialect; proved safe, run by `bazel test`) |
| `specs/*.antt` | the mathematical definitions that contracts name |
| `proofs/Invariants.antt`, `proofs/Lib.antt` | loop invariants, default tactic, one goal answered by hand |
| `proofs/*Lemmas.antt`, `proofs/*Theorems.antt` | lemmas for the loops, and the theorems above |
| `tools/mirror.py`, `differential/` | plain-Rust mirror and differential tests |

## Reproduce

```sh
# on x86-64 Linux with Rattle
cd experimental/rattle/xrpl-consensus-rattle
bazel --output_base=/tmp/bazel-consensus build //:xrpl_consensus     # proofs
bazel --output_base=/tmp/bazel-consensus test //...                  # run-time tests
bazel --output_base=/tmp/bazel-consensus run //:xrpl_consensus.dev   # incremental check while editing

# differential check against production xrpl-consensus
python3 tools/mirror.py
cd differential && CARGO_TARGET_DIR=/tmp/xrpl-consensus-rattle-target cargo test --offline
```
