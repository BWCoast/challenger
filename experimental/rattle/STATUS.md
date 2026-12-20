# Rattle + AnTT experiment: status

Experimental, research-only. Nothing here is in the Cargo workspace or wired into Challenger; nothing was
committed or pushed. This file covers `xrpl-codec-rattle/`, `xrpl-light-rattle/` and `diff-harness/` (the
sibling `xrpl-consensus-rattle/`, `xrpl-shamap-rattle/`, `xrpl-txengine-rattle/` come from other runs and have
their own status files).

Last verified 2026-12-19 in the `rattle-dev` container on the Mac Pro (`/work/experimental`, Rattle checkout
`3237c1496`, Bazel 9.3.1); `cargo` parts on Linux build host with rustc 1.100.0. Log: `results/bazel-final.log`.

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
| Planted bugs, light | 15 one-line bugs | 9 safety/termination bugs refused by the proof build; the 6 functional ones pass the proofs and fail the tests (see Milestone 3) |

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

Layout: `src/kernel.rs` is plain `no_std` Rust (no allocation, no `unsafe`, no dependency) holding SHA-512-Half,
`verify_inclusion`, `verify_state_proof`, `verify_tx_proof`, `decode_ledger_header` and `verify_ledger_header`.
The same file is compiled by Rattle, as a module of the `#![total]` crate rooted at `src/lib.rt`, and by rustc
through `rust/lib.rs` and `Cargo.toml`. `src/lib.rt` holds the contract-bearing wrappers; `proofs/Invariants.antt`
holds an invariant and a measure for each of the kernel's 18 loops.

What is proved:

- **Totality of the whole kernel.** Every function in `kernel.rs`, SHA-512 included, returns on every input
  with no panic, no overflow, no out-of-bounds index and no endless loop. This is a proof about the very text
  that rustc compiles (rustc's own compilation is not verified).
- `verify_state_proof`, `verify_tx_proof` (wrappers): `Ok d → 1 ≤ d ≤ 64`, the leaf is not empty, and
  `36 * d ≤ length proof_nodes`.
- `verify_ledger_header` (wrapper): `Ok h → length bytes ≡ 118`.

What is **not** proved, and why. A `.rs` file cannot carry contracts, and a caller sees a `.rs` function only
through its type. So the wrappers can promise only what they re-check themselves, and the theorem that matters
(an accepted proof means the leaf is committed under the root, given collision resistance; an accepted header
hashes to the trusted hash) is **open**. So is SHA-512's agreement with FIPS 180-4. Closing them needs either
the walk and the hash in `.rt` with a functional spec (giving up the single dual-compiled file) or contract
support for `.rs`. Until then functional correctness rests on the tests and the differential run. The planted-bug
run shows the boundary: removing the root comparison, skipping the branch check, swapping key nibbles, a wrong
round constant, the wrong leaf prefix and allowing a zero-hash entry all pass the proof build, and all fail the
tests.

Differences from the reference: the kernel takes the leaf payload and the inner nodes (leaf's parent first, each
behind a 2-byte length) instead of rippled's list of wire blobs, and walks from the leaf up; it proves inclusion
only (no exclusion proofs); it takes 118-byte headers only (the reference also takes 150 bytes with the hash
appended); it does not decode the proven leaf; there is no UNL, validation or quorum logic.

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

Accept or refuse, and the depth, are identical on all 56,627 lines for both builds of the kernel. Refusal reasons
are not compared (the reference has one error type). The step from rippled's proof form to the kernel's is an
unverified adapter in `cli/src/main.rs`, mirrored in `light_cases.rs`.

## Layout

- `MODULE.bazel`, `.bazelrc`, `.bazelversion`: Bazel workspace, Rattle at `../rattle/rattle`.
- `xrpl-codec-rattle/`: `src/*.rt`, `src/tests.rs`, `specs/`, `proofs/`, `cli/` (differential driver).
- `xrpl-light-rattle/`: `src/kernel.rs`, `src/lib.rt`, `proofs/`, `checks/` (tests, a crate of their own because a
  test may panic and the main crate is `#![total]`), `cli/`, `rust/lib.rs` and `Cargo.toml` (rustc build).
- `diff-harness/`: a Cargo workspace of its own with path dependencies on the reference crates; `out/` is ignored.
- `results/`: final build log and differential reports.
