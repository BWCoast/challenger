# xrpl-shamap-rattle — status

Experimental, research-only. Not part of the Cargo workspace; nothing here is committed or pushed.

**State (2026-12-19): everything below is proved.** `bazel test //...` exits 0 with no `unproved`,
`proved = False` or `axioms` in `BUILD.bazel`, and `rustc` builds the same `.rs` modules for seven
targets with warnings denied.

## Layout: one body of code, two compilers

| Path | What it is |
|---|---|
| `src/nibble.rs`, `src/inner.rs` | The code. Plain Rust, no Rattle syntax; both Rattle and `rustc` compile these exact files. |
| `src/lib.rt` | Rattle root. Carries what a `.rs` file may not: crate-wide `#![total]`, and each function's contract as a clause of the traits `NibbleSpec` and `InnerSpec`. The impls in the `.rs` files owe those clauses. |
| `src/theorems.rt` | Proof wrapper: seven functions that compose the `.rs` code, whose `ensures` are the round-trip laws. Rattle only. |
| `src/tests.rt` | Nine run-time tests (Rust dialect, `#[partial]`). |
| `specs/Lib.antt` | The mathematical definitions the contracts are stated in. |
| `proofs/` | `Invariants.antt` (12 loop invariants and measures), `Lib.antt` (default tactic and 6 hand-answered goals), `Bits.antt`, `Lists.antt`, `NibbleTheorems.antt`, `InnerTheorems.antt`. |
| `rust/lib.rs`, `rust/tests.rs` | What `rustc` compiles. **Generated** by `rust/gen.py` from `src/lib.rt` and `src/tests.rt` (strips the `ensures` lines and Rattle-only marks, and `#[path]`s to `src/*.rs`). |
| `rust/check.sh` | The `rustc` portability check. |

Because both compilers type-check the single impl against their copy of the trait, the two trait
copies cannot drift apart silently; `rust/gen.py --check` (run by `check.sh`) fails if the generated
files are stale.

`src/lib.rt` has no `#![targets(..)]` line, so every proof holds for a 32-bit `usize` as well as a
64-bit one (this matters for `wasm32`).

## What is proved of the code

Every function of `nibble.rs` and `inner.rs` is proved **total**: it terminates, and no bounds
check, shift check, overflow check or cast in it can fire, for all inputs. That is the "panic-free,
zero out-of-bounds reads" claim. Each is also proved to meet these contracts (`src/lib.rt`):

### `nibble` — `Nibbles: NibbleSpec`

| Function | Proved contract |
|---|---|
| `select_branch(key: &[u8; 32], depth: usize) -> u8` | `result < 16`; `result ≡ nibble_at key depth` (high half of byte `depth/2` for even depth, low half for odd; `0` for `depth ≥ 64`) |
| `shared_prefix_len(a, b) -> usize` | `result ≤ 64`; every nibble below `result` agrees; if `result < 64`, nibble `result` differs (so it is the exact common-prefix depth) |
| `branch_bit(branch: u8) -> u16` | `2 ^ branch` for `branch < 16`, else `0` |
| `has_branch(mask: u16, branch: u8) -> bool` | `branch < 16 ∧ bit mask branch = 1` |
| `slot_index(mask, branch) -> u8` | `result ≡ rank mask (min branch 16)` (set bits below `branch`); `result ≤ 16` |
| `popcount(mask) -> u8` | `result ≡ rank mask 16`; `result ≤ 16` |
| `nth_branch(mask, slot) -> Option<u8>` | `Some b` ⟹ `b < 16`, bit `b` set, `rank mask b ≡ slot`; `None` ⟹ `rank mask 16 ≤ slot` |

### `inner` — `InnerNodes: InnerSpec`

A body is the 16 child hashes end to end, `[u8; 512]`; an all-zero hash is an empty branch.

| Function | Proved contract |
|---|---|
| `serialize_inner(children: &[u8; 512]) -> [u8; 516]` | `result ≡ [77, 73, 78, 0] ++ children` (`MIN\0` + 16 × 32 bytes) |
| `parse_inner(bytes: &[u8]) -> Option<[u8; 512]>` | `Some c` ⟹ `bytes ≡ MIN\0 ++ c`; `None` ⟹ `bytes` is not `MIN\0 ++ c` for any 512-byte `c`. So it is exactly the inverse of `serialize_inner`. |
| `branch_mask(children) -> u16` | `result ≡ mask_upto children 16` (bit `i` set iff hash `i` is non-zero) |
| `compress_inner(children) -> Vec<u8>` | `result ≡ compress children`: big-endian mask, then the non-empty hashes in branch order |
| `decompress_inner(bytes: &[u8]) -> Option<[u8; 512]>` | `Some c` ⟹ `Valid bytes ∧ c ≡ unpack bytes`; `None` ⟹ `¬ Valid bytes`. `Valid`: at least 2 bytes, length exactly `2 + 32 × popcount(mask)`, and no set branch holds an all-zero hash. |
| helpers `range_is_zero`, `push_range`, `push_zeros`, `to_body` | exact list-level contracts; out-of-range windows are refused, never read |

## Theorems

### Executable round trips (`src/theorems.rt`, proved of the compiled code)

| Function | Proved `ensures` |
|---|---|
| `slot_round_trip(mask, branch)` | for a set `branch < 16`: `nth_branch(mask, slot_index(mask, branch)) ≡ Some branch` |
| `branch_round_trip(mask, slot)` | for `slot < popcount(mask)`: `nth_branch` finds a branch whose `slot_index` is `slot` |
| `same_key(a, b)` | `shared_prefix_len(a, b) == 64` ⟺ `a ≡ b` |
| `inner_round_trip(children)` | `parse_inner(serialize_inner(children)) ≡ Some children` |
| `inner_reserialize(bytes)` | if `parse_inner(bytes)` is `Some(c)`, `serialize_inner(c) ≡ bytes` |
| `sparse_round_trip(children)` | `decompress_inner(compress_inner(children)) ≡ Some children`, for every body |
| `sparse_recompress(bytes)` | if `decompress_inner(bytes)` is `Some(c)`, `compress_inner(c) ≡ bytes` |

The two `slot`/`branch` laws are the bitmask bijection between set branches and slots
`0 .. popcount`. The two `inner_*` laws and the two `sparse_*` laws are round-trip bijectivity in
both directions: encoding is injective, and the decoder accepts exactly the encoder's image.

### Specification theorems (`proofs/NibbleTheorems.antt`)

- `byte_of_nibbles` — `nibble_at key (2i) * 16 + nibble_at key (2i+1) ≡ key[i]` for `i < 32`
- `same_nibbles_same_key` — two 32-byte keys with the same 64 nibbles are equal
- `popcount_le` — `rank mask 16 ≤ 16`
- `slot_in_range` — a set branch's slot is `< rank mask 16`
- `slot_injective` — two set branches with the same slot are the same branch
- `slot_onto` — every slot `< rank mask n` belongs to some set branch `< n`

### Specification theorems (`proofs/InnerTheorems.antt`)

- `unpack_compress` — `length c ≡ 512 → unpack (compress c) ≡ c`
- `compress_valid` — `length c ≡ 512 → Valid (compress c)`
- `compress_unpack` — `Valid bs` (with byte-sized header bytes) `→ compress (unpack bs) ≡ bs`
- supporting: `mask_test`, `mask_bit` (mask bit `i` ⟺ branch `i` non-empty), `packed_len`,
  `packed_slot`, `slot_compress`, `wire_mask_compress`, `unpack_take`, `unpack_len`, `chunk_unpack`,
  `mask_unpack`, `packed_unpack`, `mod_set`, `mod_clear`, `all_zero_is_zeros`, `all_zero_zeros`,
  `window_front`, `window_back`, and smaller lemmas

Also `proofs/Bits.antt` (`mask4`, `rank_next`, `rank_le`, `rank_more`, `rank_mono`, `rank_set_lt`)
and `proofs/Lists.antt` (`at_shift`, `window_next`, `window_nonzero`, `all_zero_append`,
`all_zero_snoc`, `all_zero_nonzero`, `zeros_next`, `packed_next`, `mask_next`, `unpack_next`).

## `bazel test` result

In the `rattle-dev` container, `/work/experimental-shamap`, Bazel 9.3.1, Rattle at
`/work/rattle/rattle`:

```
$ bazel --output_base=/tmp/bazel-shamap test //... --test_output=all --nocache_test_results
ok      xrpl_shamap::tests::select_branch_matches_xrpl_shamap
ok      xrpl_shamap::tests::shared_prefix_counts_nibbles
ok      xrpl_shamap::tests::masks_count_and_index
ok      xrpl_shamap::tests::slots_and_branches_are_inverse_for_every_branch
ok      xrpl_shamap::tests::inner_node_round_trips
ok      xrpl_shamap::tests::inner_node_rejects_other_bytes
ok      xrpl_shamap::tests::sparse_node_round_trips
ok      xrpl_shamap::tests::sparse_node_of_empty_and_full_bodies
ok      xrpl_shamap::tests::sparse_node_rejects_what_is_not_canonical
9 passed, 0 failed
INFO: Build completed successfully
//:xrpl_shamap_test                                                      PASSED in 0.1s
Executed 1 out of 1 test: 1 test passes.
```

Exit status 0. The build is what checks the proofs (`Checking the theorem of //:xrpl_shamap`).
The final sources were rebuilt after the last edit, and the local and container trees have the same
SHA-256 over `src/ specs/ proofs/ rust/ BUILD.bazel`.

### The build refuses broken code

Three deliberate bugs, each reverted afterwards:

| Mutation | Result |
|---|---|
| `select_branch`: `byte >> 4` → `byte >> 3` | `bazel build //:xrpl_shamap` fails, exit 1: goal `returns` (`result < 16`, `result ≡ nibble_at …`) unproved |
| `decompress_inner`: drop the empty-hash rejection | check fails: the proof of `decompress_inner`'s goals no longer goes through (`grind` finds no proof of the invariant that set branches are non-empty) |
| `range_is_zero`: bound check `start > len - 32` → `start > len` (an out-of-bounds read) | check fails: loop invariant `start + 32 ≤ length bytes` unproved |

A false lemma added to `proofs/NibbleTheorems.antt` was also refused.

## `rustc` portability check

`rust/check.sh`, on the host (`rustc 1.100.0`), for each target:
`rustc --edition 2024 --crate-type lib -D warnings --target T -C opt-level=2 rust/lib.rs`

```
ok  lib   x86_64-unknown-linux-gnu
ok  lib   aarch64-unknown-linux-gnu
ok  lib   aarch64-apple-darwin
ok  lib   aarch64-apple-ios
ok  lib   aarch64-linux-android
ok  lib   wasm32-unknown-unknown
ok  lib   wasm32-wasip1
test result: ok. 9 passed; 0 failed   (rustc --test, native x86_64, same vectors as src/tests.rt)
```

`src/nibble.rs` and `src/inner.rs` name `crate::NibbleSpec` / `crate::InnerSpec`, so they compile
as modules of `rust/lib.rs` rather than as stand-alone crate roots.

## Limits and choices to know about

- **Flat body.** The node is `[u8; 512]`, not `[[u8; 32]; 16]`. In Rust, `as_flattened()` converts
  for free; the proofs are over one flat byte list.
- **Which sparse form.** `compress_inner` is the bitmask form (big-endian `u16` mask + present
  hashes, the body layout of `INR\0` in `crates/xrpl-shamap/src/node.rs`), since the task asked for
  bitmask slot-indexing. The wire type-3 form (`hash ‖ branch byte` per child) is not implemented.
- **Empty node.** The all-zero body compresses to `[0, 0]` and decompresses back, so the round trip
  holds for every body. `xrpl-shamap` itself rejects empty inner nodes on decode.
- **`select_branch` out of range.** Argument order is `(key, depth)` as the task specified, and
  `depth ≥ 64` returns `0` instead of panicking as `xrpl-shamap`'s does. This is in the contract.
- **Allocation.** `compress_inner` returns a `Vec<u8>` and `decompress_inner` builds a `Vec` before
  copying into the array, so the `rustc` build needs `std` (or `alloc`); it is not `no_std`.
- **No hashing.** Only serialization is covered; SHA-512-Half over the 516 bytes is out of scope.
- **No differential test** against `crates/xrpl-shamap`: the main workspace was not touched. The
  `select_branch` vectors are those of `node_id.rs`'s own unit test.
- **What the proofs are about.** Rattle proves its own compilation of the `.rs` files (x86-64
  Linux). The `rustc` builds share the source but not the verdict: they rely on `rustc` giving that
  source the same meaning.
- **Trust.** Rattle is an unaudited research preview; see its `docs/THREAT_MODEL.md`.

## Side effects outside this directory

- `rustup target add aarch64-apple-ios aarch64-linux-android wasm32-wasip1 aarch64-apple-darwin`
  on the host toolchain, needed for the portability check.
- Bazel output base `/tmp/bazel-shamap` in the container; scratch files under `/tmp/shamap-w` on
  the host.

## Reproduce

```sh
# Proofs and tests (inside the rattle-dev container)
cd /work/experimental-shamap && bazel --output_base=/tmp/bazel-shamap test //...
# Fast iteration on open goals
bazel --output_base=/tmp/bazel-shamap run //:xrpl_shamap.dev -- --only inner
# rustc portability (on the host, from this directory)
./rust/check.sh
```
