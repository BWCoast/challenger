# Rattle + AnTT experiment: status

Experimental, research-only. Nothing here is in the Cargo workspace or wired into Challenger; nothing was
committed or pushed. This file covers `xrpl-codec-rattle/`, `xrpl-light-rattle/` and `diff-harness/` (the
sibling `xrpl-consensus-rattle/`, `xrpl-shamap-rattle/`, `xrpl-txengine-rattle/` come from other runs and have
their own status files).

Last verified 2026-12-19 on an x86-64 Linux host (Rattle checkout
`3237c1496`, Bazel 9.3.1); `cargo` parts on Linux build host with rustc 1.100.0. Log: `results/bazel-final.log`.
`xrpl-light-rattle/` was verified again on 2026-12-20, after its functional theorems were closed (Milestone 3).
Log: `results/light-merkle-final.log`.

## Results

| Check | Command | Result |
|---|---|---|
| Proofs, both crates | `bazel build //xrpl-codec-rattle:xrpl_codec //xrpl-light-rattle:xrpl_light` | exit 0. No `axioms`, `unproved` or `proved = False` anywhere |
| Codec run-time tests | `bazel test //xrpl-codec-rattle:xrpl_codec_test` | 13 passed, 0 failed |
| Light run-time tests (Rattle) | `bazel test //xrpl-light-rattle/checks:xrpl_light_test` | 10 passed, 0 failed |
| Light run-time tests (rustc, same file) | `cd xrpl-light-rattle && cargo test --offline` | 10 passed, 0 failed |
| Kernel under rustc, `no_std` | `cargo build --release --target T` | builds for wasm32-unknown-unknown, aarch64, armv7, riscv64gc and x86_64 Linux. iOS and Android targets are not installed here and were not built |
| Codec differential | `diff-harness/run-codec.sh`, `codec_cli`, `compare.py` | 1,007,477 cases, **0 mismatches** |
| Light differential | `diff-harness/run-light.sh`, `light_cli`, `compare-light.py` | 56,627 cases, **0 mismatches**, for the Rattle build and for the rustc build |
| Planted bugs, codec | 14 one-line bugs in `.rt` code | all 14 refused by the proof build |
| Planted bugs, light | 26 functional bugs, one at a time, in `src/kernel.rs` | all 26 refused by the proof build (see Milestone 3). Before 2026-12-20 the functional ones passed the proofs |
| `rust/lib.rs` is current | `cd xrpl-light-rattle && python3 rust/gen.py --check` | exit 0 |

## Milestone 1: `vl` and `field_id` (`crates/xrpl-codec/src/{vl,field}.rs`)

Every function is `#[total]`: proved to return without panic, overflow or out-of-bounds access, on every input.

Code contracts (`src/vl.rt`, `src/field.rt`; specs in `specs/{Vl,Field}.antt`):

- `encode_vl`: appends exactly `specs.vl.encode len`; status is `specs.vl.encode_status len`.
- `decode_vl(buf, pos)`: equals `specs.vl.decode (drop pos buf)`, and on `Ok` stays inside `buf`.
- `encode_field_id`, `decode_field_id`: the same two shapes against `specs.field`.
- `sort_key`: equals `specs.field.sort_key` (`(type << 16) | field`).

Theorems about the specs (`proofs/VlTheorems.antt`, `proofs/FieldTheorems.antt`):

| Theorem | Statement |
|---|---|
| `vl.roundtrip` | `len ≤ 918744 → decode (encode len ++ rest) ≡ Ok (len, length (encode len))` |
| `vl.canonical` | an accepted prefix is the encoder's output: `decode bs ≡ Ok (len, n) → take n bs ≡ encode len` |
| `vl.encode_injective` | distinct lengths have distinct prefixes |
| `vl.decode_bounds`, `encode_length`, `encode_is_bytes` | `len ≤ 918744`, prefix of 1 to 3 bytes inside the input, all bytes |
| `field.roundtrip` | for codes in 1..=255, `decode (encode t f ++ rest) ≡ Ok (t, f, length (encode t f))` |
| `field.canonical` | an accepted header is `encode t f`, with both codes in 1..=255 |
| `field.encode_injective`, `decode_bounds`, `encode_length`, `encode_is_bytes` | as for `vl` |
| `field.sort_key_order` | `sort_key t f < sort_key t2 f2 ↔ (t < t2) ⊎ (t ≡ t2 × f < f2)` |
| `field.sort_key_injective` | equal keys mean equal `(type, field)` |

The canonicality theorems assume `IsBytes bs` (every element below 256), which holds of any `&[u8]`.

## Milestone 2: `STObject` framing and amounts (`ser.rs`, `amount.rs`)

Code contracts (`src/ser.rt`, `src/amount.rt`; specs in `specs/{Ser,Amount}.antt`), all `#[total]`:

- `serialize_fields(fields, for_signing, out)`: on `Ok`, appends exactly `specs.ser.encode for_signing fields`,
  and the keys written are strictly ascending. It refuses unsorted input at run time.
- `signing_bytes`: the same with the `STX\0` prefix and the signing filter.
- `scan_object(buf)`: on `Ok spans`, the spans index all of `buf` back to back (`Indexed buf 0 (length buf) spans`:
  each span's header decodes to its codes at its start and its value lies inside it) and their keys are strictly
  ascending.
- `skip_container`, `leaf_len` and the length helpers: results stay inside the buffer; nesting never exceeds 10.
- `normalize_iou`: on `Ok v`, `v` is canonical (zero is `(0, -100, positive)`, otherwise mantissa in
  `10^15..10^16-1` and exponent in `-96..80`), the sign is kept unless the result is zero, and a value already in
  range is returned unchanged.
- `encode_xrp`, `decode_xrp`: equal `specs.amount.xrp_word` / `xrp_value`.
- `encode_iou`, `decode_iou`: sound and complete against the relation `specs.amount.IsWord`.

Theorems (`proofs/SerLemmas.antt`, `proofs/AmountTheorems.antt`):

| Theorem | Statement |
|---|---|
| `encode_append` | `encode s (xs ++ ys) ≡ encode s xs ++ encode s ys` |
| `signing_skips` | a non-signing field contributes nothing to the signing bytes, wherever it stands |
| `full_keeps` | without the filter every field is written |
| `chain_snoc`, `chain_ascending`, `span_keys_snoc`, `indexed_snoc` | the order and index lemmas behind the two loops |
| `xrp_roundtrip`, `xrp_canonical` | encoder and decoder of XRP words are inverse (zero is always positive) |
| `xrp_word_bounds` | an XRP word has no IOU bit and drops below 2^61 |
| `iou_word_unique`, `iou_word_is_issued` | a canonical IOU value has at most one word, and it has bit 63 |

Not proved or not done in Milestones 1 and 2:

- No theorem says that `scan_object` inverts `serialize_fields`. Scanner and serializer are each proved against
  their own spec; the link between them is tested only.
- The scanner's theorem covers the top level. Inside nested objects and arrays the code enforces order and depth,
  but only safety (`pos < end ≤ len`) is proved there.
- `normalize_iou`'s contract does not state that rounding is to nearest, ties to even; that is tested only.
- Not ported: the SField registry and value validation (so the scanner frames some blobs that the reference
  refuses for content: 426 of the cases below, all `InvalidAmount` or `UnknownFieldId`), the 4096-element array
  limit, the extended `0xFF` VL form, amount add/sub/mul/div, MPT amounts, multi-signing, the typed `STObject`.
- Interface differences from the reference: `CodecError` has no payloads; decoders take `(buf, pos)`;
  `normalize_iou` takes a `u64` mantissa and `i32` exponent (reference: `u128`, `i16`); the serializer checks the
  order instead of sorting.

## Milestone 3: light-client proof verifier (`crates/xrpl-light-core`, `crates/xrpl-shamap`)

**The functional theorems are closed** (2026-12-20). The verifier is proved to accept exactly the Merkle
commitments of the specification, the header check exactly the trusted headers, and SHA-512-Half is proved equal
to FIPS 180-4, with no `axioms`, no `unproved` and no `proved = False`.

Layout: `src/kernel.rs` is plain `no_std` Rust (no allocation, no `unsafe`, no dependency). It is one
`impl KernelSpec for Kernel` of 26 functions, and free functions with the old names that only call them. The same
file is compiled by Rattle, as a module of the `#![total]` crate rooted at `src/lib.rt`, and by rustc through
`rust/lib.rs`. The contracts are the `ensures` clauses of the trait `KernelSpec` in `src/lib.rt`, which the impl
owes: this is the trait-clause pattern of `xrpl-shamap-rattle`, and it is what lets a `.rs` file be proved against
a functional spec. `rust/gen.py` writes `rust/lib.rs` from `src/lib.rt` (the same trait without its clauses), so
both compilers check the one impl against their copy of the trait.

Specifications (`specs/`, 350 lines of AnTT):

- `Sha512.antt`: FIPS 180-4 SHA-512 over lists of bytes. Constants, message schedule, 80 rounds, compression,
  padding, and `sha512_half m`, the first 32 bytes of the digest. It is concrete, not a parameter: no property of
  the hash is assumed.
- `Merkle.antt`: `nibble key depth`; `decode_inner`, what a wire node decodes to (full: 512 bytes, not all zero;
  compressed: 1 to 16 entries `hash || branch`, branches below 16 and strictly ascending, no zero hash);
  `framed n proof` (exactly `n` length-prefixed frames); `linked key depth hash proof` (the first frame is whole,
  the hash isn't zero, the node decodes, and its child in branch `nibble key depth` is the hash);
  `climb n key hash proof`, the hash at the top of `n` nodes; and

  ```
  Included root key prefix leaf proof depth =
    (all_zero root ≡ false) × (1 ≤ length leaf) × (1 ≤ depth) × (depth ≤ 64)
    × (climb depth key (sha512_half (prefix ++ leaf ++ key)) proof ≡ Some root)
  ```
- `Header.antt`: `Decodes bytes header` (each of the 10 fields, by offset) and
  `Trusted bytes hash = (length bytes ≡ 118) × (sha512_half (LWR\0 ++ bytes) ≡ hash)`.

What is proved, about the very text that rustc compiles (rustc's own compilation is not verified):

| Function | Contract |
|---|---|
| `verify_state_proof(root, key, leaf, proof)` | `Ok d → Included root key MLN\0 leaf proof d`, and `Err e → ∀ d. ¬ Included root key MLN\0 leaf proof d`. So it accepts **if and only if** the leaf's hash `sha512_half(MLN\0 ++ leaf ++ key)` climbs through well-formed inner nodes at the nibbles of `key` to exactly `root`, in 1 to 64 steps, and it returns that depth |
| `verify_tx_proof` | the same with `SND\0` |
| `verify_ledger_header(bytes, trusted)` | `Ok h → Trusted bytes trusted × Decodes bytes h`, and `Err e → ¬ Trusted bytes trusted`. So `Ok(h)` if and only if the bytes are 118 and hash to `trusted`, and `h` is what they decode to |
| `sha512_half(prefix, first, second)` | equals `specs.sha.sha512_half (prefix ++ first ++ second)` |
| `sha512_half_plain(data)` | equals `specs.sha.sha512_half data` |
| `select_branch`, `decode_inner`, `count_nodes`, `climb`, `decode_ledger_header` and the other 15 | each equals its part of the spec (`src/lib.rt`) |
| all 26 | total: returns on every input, with no panic, overflow, out-of-bounds index or endless loop |

The three entry points carry these contracts twice: as trait clauses, and on the functions of the same names at the
root of `src/lib.rt`, which a Rattle caller (`cli/`, `checks/`) uses.

Proofs: `proofs/Invariants.antt` (an invariant and a measure for each of the 18 loops), `proofs/Lib.antt` (57 goals
answered by hand; the default tactic proves the rest), and lemmas about the specs alone in `ShaLemmas.antt`,
`Words.antt` and `MerkleLemmas.antt` (102 lemmas; among them `climb_framed`, only a proof of exactly `n` frames
climbs to a hash, and `framed_unique`, a proof is at most one number of frames, which give the "only if" half).

Planted bugs, each alone in `src/kernel.rs`, then `bazel build //xrpl-light-rattle:xrpl_light`. All 26 are
refused (exit 1), and the build passes again once each is reverted:

- the four asked for: wrong nibble (halves of the byte swapped; depth off by one), wrong domain prefix (leaf,
  inner node, state prefix used for transactions, header), root check skipped, depth above 64 accepted
  (`MAX_DEPTH = 65`; `>` for `>=` in `count_nodes`);
- others: branch check skipped or made against the leaf hash; zero running hash accepted; trailing bytes after
  the last node accepted; compressed node with descending or repeated branches; all-zero full node; wire type 3
  decoded as a full node, or with its type byte in the body; frame length read little-endian; leaf hash without
  the key; header hash check skipped; header field at the wrong offset; wrong rotation in the SHA-512 schedule.

For 7 of the 26 the first error is that a hand-written answer names a goal or a fact that the changed code no
longer has, not that a goal was tried and failed. The build refuses those too, but that shows less. So for each
of them the list has a variant that is refused on the theorem itself: one that keeps the code's shape, or, for
`MAX_DEPTH = 65`, the same bug with the answers renamed to the new goal names, where `omega` then reports the
counterexample `count = 65`.

Limits, stated plainly:

- **No cryptographic claim.** The theorem is about SHA-512 as specified. That an accepted proof binds the root
  to one leaf needs collision resistance, which is not stated or proved here.
- The SHA-512 spec was written by hand. Its constants were checked against the cube and square roots of the
  primes, and since the code is proved equal to it, the NIST known answers in `checks/src/tests.rs` and the 529
  differential cases test the spec too. It was not compared with another formal SHA-512.
- **64-bit only.** The crate has `#![targets("x86_64-linux")]`, the only target Rattle has, and every goal is
  proved for a 64-bit `usize`. The file also builds with rustc for wasm32 and armv7, but the proofs say nothing
  about a 32-bit `usize`.
- `sha512_half`'s contract has the premise `4 + length first + length second < 2^64`. Every call in the kernel
  discharges it (a slice is shorter than 2^63 bytes), so the entry points have no such premise.
- `verify_inclusion`'s test `count > MAX_DEPTH` and `climb`'s test `proof_nodes.len() < pos` can never be true
  (the proofs show it). They were left in.
- Which `ProofError` comes back on a refusal is not specified, only that there is one.
- The step from rippled's proof form (a list of wire blobs, root first) to the kernel's is an unverified adapter
  in `cli/src/main.rs`.

Differences from the reference: the kernel takes the leaf payload and the inner nodes (leaf's parent first, each
behind a 2-byte length) instead of rippled's list of wire blobs, and walks from the leaf up; it proves inclusion
only (no exclusion proofs); it takes 118-byte headers only (the reference also takes 150 bytes with the hash
appended); it does not decode the proven leaf; there is no UNL, validation or quorum logic (Phase 2 of
`xrpl-light-rattle/SPEC.md` is not started beyond the header).

## Differential checks

Codec (`results/codec-report.txt`): cases written by `diff-harness/src/bin/codec_cases.rs` from
`crates/xrpl-codec`, answered by the Rattle-built `codec_cli`.

| Group | Cases |
|---|---|
| VL encode / decode | 33,010 / 169,985 |
| Field ID encode / decode, sort key | 65,536 / 181,329 / 344 |
| Object scan, re-serialize, signing bytes (789 blobs from 62 `tools/xrpl-pitwall` fixtures, plus 53,927 mutants) | 56,294 |
| IOU normalize | 200,930 |
| XRP and IOU words | 300,049 |

All answers identical, except by design on the scanner: where the reference refuses for framing the kernel
refuses too (22,649); where it refuses for content the kernel refuses 17,354 and frames 426. One generator fix
on the way: XRP words with the MPT bit are outside `decode_xrp`'s domain and are expected as `ERR AMOUNT`.

Light (`results/light-report.txt`, `results/light-summary.txt`): cases written by `light_cases.rs`; the
reference is `xrpl_crypto::sha512_half`, `xrpl_light_core::decode_header_bytes`, and `xrpl_shamap::SHAMapProof::verify`
driven as `xrpl-light-core`'s private `verify_shamap_path` drives it (copied into the harness).
`LightVerifier::verify_state_proof_bytes` itself could not be called: it needs a quorum-validated ledger.

| Group | Cases | Reference accepts |
|---|---|---|
| SHA-512-Half, every length 0..=520 and up to 100,003 bytes | 529 | all equal |
| Header decode (3,000 random, 10 wrong lengths) | 3,010 | 3,000 |
| Header against a trusted hash | 9,000 | 3,000 |
| Valid proofs (124 fixture state trees with 671 leaves; synthetic state and tx trees of 1 to 5,000 leaves; depth up to 64) | 1,559 | 1,559 |
| The same with inner nodes re-encoded full ↔ compressed | 2,638 | 2,638 |
| Forgeries: root, key, leaf, tree kind, nodes dropped/added/reordered, another key's proof, inner bytes, exclusion proofs | 39,891 | 564 (still-valid re-encodings) |

Accept or refuse, and the depth, are identical on all 56,627 lines for both builds of the kernel. This was run
again on 2026-12-20 against the restructured kernel, with the same result. Refusal reasons
are not compared (the reference has one error type). The step from rippled's proof form to the kernel's is an
unverified adapter in `cli/src/main.rs`, mirrored in `light_cases.rs`.

## Layout

- `MODULE.bazel`, `.bazelrc`, `.bazelversion`: Bazel workspace, Rattle at `../rattle/rattle`.
- `xrpl-codec-rattle/`: `src/*.rt`, `src/tests.rs`, `specs/`, `proofs/`, `cli/` (differential driver).
- `xrpl-light-rattle/`: `src/kernel.rs`, `src/lib.rt`, `specs/`, `proofs/`, `checks/` (tests, a crate of their own
  because a test may panic and the main crate is `#![total]`), `cli/`, `rust/gen.py`, `rust/lib.rs` and `Cargo.toml`
  (rustc build).
- `diff-harness/`: a Cargo workspace of its own with path dependencies on the reference crates; `out/` is ignored.
- `results/`: final build logs and differential reports.
