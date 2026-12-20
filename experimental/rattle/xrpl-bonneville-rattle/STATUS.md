# xrpl-bonneville-rattle — status

Experimental, research-only. Rattle (`.rt`) kernels of three pure pieces of Bonneville flat-state storage
(`crates/xrpl-bonneville`), with AnTT specifications and machine-checked proofs. Not part of the Cargo workspace;
nothing here is wired into Challenger.

Last verified: 2026-12-20 01:08 UTC on the Linux build host (Rattle checkout `3237c1496` at `$HOME/rattle`,
Bazel 9.3.1, isolated `--output_base=/tmp/bazel-bonneville`).

## Results

| Check | Command | Result |
|---|---|---|
| Proofs (library and its tests) | `bazel --output_base=/tmp/bazel-bonneville build //:xrpl_bonneville` | exit 0, "Build completed successfully", no axioms listed |
| Run-time tests | `bazel --output_base=/tmp/bazel-bonneville test //...` | `//:xrpl_bonneville_test PASSED`, 16 passed, 0 failed |
| False theorem planted on purpose | `length (frame body) ≡ 13 + length body` added to `proofs/WalTheorems.antt` | build refused it ("Checking the theorem ... failed"); removed again |
| Mutation checks (35 deliberate bugs) | `tools/mutation.sh --output_base=/tmp/bazel-bonneville` | 35 killed, 0 survived |

`BUILD.bazel` has no `proved = False`, no `unproved` modules and no `axioms`. All 16 functions in `src/*.rt` are
`#[total]`. No contract was weakened to get a pass. Only one function has a `requires` (`get_u32_le`: the four bytes
must exist); every decoder entry point (`decode_header`, `decode_frame`, `scan`) has none and is total on all inputs.

Sizes: 289 lines of `.rt`, 147 lines of specs, 55 named lemmas and theorems in `proofs/*Theorems.antt`, 16 tests.

## What is proved

`#[total]` means Rattle proves the function never panics, never overflows, never indexes out of bounds and
terminates. Each `ensures` states that the result equals a function in `specs/`, so a theorem about that function is a
theorem about the compiled code.

### 1. `wal` — `src/wal.rt`, `specs/Wal.antt`, `proofs/WalTheorems.antt`

Mirrors `Entry::frame` and `parse_entries` of `crates/xrpl-bonneville/src/journal.rs`. Frame layout:
`"XFJE" | body_len u32 LE | body | crc32c(body) u32 LE`, body limit `1 << 31`.

| Code | Proved equal to |
|---|---|
| `crc32c(body)` (bitwise, reflected, polynomial `0x82F63B78`) | `crc32c` |
| `put_u32_le`, `get_u32_le` | `le32`, `u32_at` |
| `encode_header`, `decode_header(bytes, pos) -> Option<u32>` | `header`, `header_at` |
| `encode_frame(body) -> Option<Vec<u8>>` (`None` above the limit) | `encode` |
| `decode_frame(bytes, pos) -> Frame` (`Valid(len)`, `Truncated`, `Corrupt`) | `parse_at` |
| `scan(bytes) -> (count, end)` | `Chain bytes count end`, and no `Valid` frame at `end` |

| Theorem | Statement |
|---|---|
| total, no out-of-bounds read | `#[total]` with no `requires` on `decode_header`, `decode_frame`, `scan`: for every byte string and every offset, including offsets past the end |
| `short_truncated` | fewer than 12 bytes left at `p` (or `p` past the end) gives `Truncated` |
| `torn_tail` | for a body within the limit and any `n < 12 + length body`: `parse_at (pre ++ take n (frame body)) (length pre) ≡ Truncated`. A journal that ends anywhere inside a frame decodes as `Truncated` there, never `Valid`, never `Corrupt` |
| `frame_parses` | `parse_at (pre ++ frame body ++ rest) (length pre) ≡ Valid (length body)`: an encoded frame decodes at any offset, whatever follows |
| `frame_body`, `frame_round_trip` | the bytes that the decoder then reads back are exactly `body` |
| `encode_some`, `encode_none`, `encode_decodes` | the encoder succeeds exactly within the limit, and its output decodes back to the body |
| `frame_injective` | `frame a ≡ frame b → a ≡ b` |
| `valid_sound` | `Valid len` only if the frame lies inside the bytes, has the magic, announces exactly `len ≤ 2^31`, and stores the CRC-32C of exactly its `len` body bytes |
| `valid_canonical` | if every element is a byte and the decoder answers `Valid len` at `p`, then the `12 + len` bytes at `p` are `frame (body_at bs p len)` |
| `chain_next`, `chain_unique` | a chain extends by one valid frame; the number of frames fixes where the chain ends |

`frame_parses` with `valid_canonical` is the bijection: encoding and decoding are inverse maps between bodies of at
most `2^31` bytes and the byte strings that the decoder accepts.

Helpers: `take_count`, `drop_count`, `get_mid`, `u32_mid`, `le32_length`, `u32_le32`, `crc32c_small`, `frame_length`,
`frame_magic`, `frame_len`, `frame_len0`, `frame_crc`, `pre_take`, `take4`, `word4`, `cut4`.

### 2. `retention` — `src/retention.rt`, `specs/Retention.antt`, `proofs/RetentionTheorems.antt`

Mirrors the retention window of `store.rs` and `crates/xrpl-formal/specs/OnlineDelete.tla`.
`prune_cutoff(validated_seq, retention) = validated_seq - retention`, saturating at 0;
`is_prunable(seq, validated_seq, retention, pinned_seq) = seq < cutoff && seq != pinned_seq`;
`is_prunable_all(.., pins: &[u32])` checks every reader's pin.

| Theorem | Statement |
|---|---|
| `window_safe` | `v - r ≤ s → prunable s v r p ≡ false`: no ledger at or above `validated_seq - retention` is prunable |
| `pinned_safe` | `prunable p v r p ≡ false`: the pinned ledger is never prunable |
| `tip_safe` | the validated tip is never prunable, even with a retention of 0 |
| `cutoff_mono` | `v ≤ w → cutoff v r ≤ cutoff w r` |
| `cutoff_antitone`, `cutoff_le` | a longer retention never raises the cutoff; `cutoff v r ≤ v` |
| `prunable_iff` | `prunable s v r p ≡ true` exactly when `s < cutoff v r` and `s ≢ p` (the boundary is not vacuous) |
| `prunable_stable` | once prunable, still prunable after the tip advances (same pin) |
| `tla_guard` | `prunable` implies the guard of `OnlineDelete(s)` in `OnlineDelete.tla`: `r < v`, `s ≤ v - r`, `s < v`, `s ≢ p` |
| `window_safe_all`, `pinned_safe_all`, `pinned_at` | the same two safety facts for a list of pins: nothing any reader pins is prunable |
| `prunable_single` | one reader is the one-element case |

### 3. `checkpoint` — `src/checkpoint.rt`, `specs/Checkpoint.antt`, `proofs/CheckpointTheorems.antt`

A model of how `recover.rs` restores the durable ledger sequence. `apply_checkpoint(durable, ckpt_seq)` is the
maximum. `replay(durable, entries)` walks journal entries `(prev_seq, seq)` in order: an entry with
`seq ≤ durable` is skipped, one with `prev_seq == durable` advances the watermark to `seq`, and anything else is a
gap that stops replay. `recover` is `apply_checkpoint` followed by `replay`.

| Theorem | Statement |
|---|---|
| `apply_ge`, `apply_covers` | `d ≤ apply d c` and `c ≤ apply d c`: the watermark never moves backwards |
| `apply_idem` | `apply (apply d c) c ≡ apply d c` |
| `apply_comm`, `apply_mono`, `apply_stale` | two checkpoints commute; monotone in the old watermark; a stale checkpoint is a no-op |
| `replay_ge` | `d ≤ replay d es`, for every journal, in any order |
| `replay_idem` | `replay (replay d es) es ≡ replay d es` |
| `replay_resume` | `replay (replay d xs) (xs ++ ys) ≡ replay d (xs ++ ys)`: a crash in the middle of replay, then a restart over the whole journal, ends where an uninterrupted replay ends |
| `replay_le` | `replay d es ≤ max d (top es)`: replay never claims a ledger beyond what the journal holds |
| `replay_skip` | entries that the watermark covers are skipped |
| `recover_ge`, `recover_idem` | recovery never moves backwards, and recovering twice equals recovering once |

`replay_idem` and `replay_resume` hold for arbitrary entry lists (unordered, duplicated, inconsistent), not only for
well-formed journals.

## Mutation checks

`tools/mutation.sh` plants one bug at a time, runs the verifying build, and restores the files. It prints the first
refusal, and every kill was a proof refusal ("has goals that its tactic doesn't prove", or a failed theorem), none a
syntax error.

- 28 code mutants: CRC polynomial, missing final inversion, byte order, wrong magic byte, header and frame reads one
  byte short, checksum read out of range, exact-fit frame rejected, length limit dropped (decoder and encoder),
  bad checksum accepted, checksum over the wrong range, torn tail reported as corrupt, checksum not written, wrong scan
  stride and count, cutoff off by one, inclusive boundary, pin ignored (single and list), window ignored, checkpoint
  taking the minimum, replay accepting any `prev_seq`, moving backwards, skipping gaps, recovery ignoring the checkpoint.
- 7 spec mutants: cutoff off by one, pin dropped from `prunable`, `apply` as minimum, replay that skips gaps,
  `parse_at` that ignores the checksum or the length limit, `frame` that writes length 0.

## Limits and differences from production

- **Retention boundary is one ledger more conservative than `OnlineDelete.tla`.** Here a ledger is prunable only if
  `seq < validated_seq - retention`, as this task states it. The TLA+ model and `store.rs` (which keeps `retention`
  versions) also allow `seq == validated_seq - retention`. `tla_guard` shows that every ledger this kernel marks
  prunable is one that the TLA+ model may delete, so its three safety properties carry over.
- **Decoder outcomes are finer than production's.** `parse_entries` stops silently at the first frame that is short,
  has the wrong magic, exceeds the limit or fails its checksum. `decode_frame` reports the first case as `Truncated`
  and the others as `Corrupt`; `scan` stops on both, as production does.
- **Frame layer only.** The entry body (`Entry::encode` / `Entry::decode`: kind, roots, undo list) is not modelled, nor
  is the 16-byte file header `"XFSJNL01"`.
- **CRC-32C is proved against a bitwise definition,** not against the table or hardware code of the `crc32c` crate.
  The run-time tests check it against five known vectors (RFC 3720 B.4 and `"123456789"` → `0xE3069283`).
- **No error-detection theorem.** `valid_sound` says an accepted frame stores the checksum of its body. That a
  corrupted body changes the checksum is not proved (it is false in general for any 32-bit checksum); a run-time test
  checks all 416 single-bit flips of one frame.
- **The checkpoint module is an abstract model.** It tracks only sequence numbers. State roots, entry kinds, the
  `FLAG_*` bits, compaction generations and reseed epochs of `recover.rs` / `BonnevilleCrash.tla` are out of scope.
- **No differential test against the production crate** has been written for this kernel.

## Layout

```
BUILD.bazel          rattle_library + rattle_test
src/lib.rt           Frame enum, modules
src/{wal,retention,checkpoint}.rt
src/tests.rs         16 run-time tests (Rust dialect)
specs/               Wal, Retention, Checkpoint
proofs/Invariants.antt   5 loop invariants, 1 measure
proofs/Lib.antt          default tactic (no goal needed a hand-written answer)
proofs/*Theorems.antt    the theorems above
tools/mutation.sh    mutation checks
```

## Reproduce

On a Linux build host with the Rattle checkout at `$HOME/rattle` (so that `MODULE.bazel`'s
`local_path_override` resolves; adjust its `path` if the checkout lives elsewhere):

```sh
bazel --output_base=/tmp/bazel-bonneville build //:xrpl_bonneville
bazel --output_base=/tmp/bazel-bonneville test //...
tools/mutation.sh --output_base=/tmp/bazel-bonneville
```
