# Kick-Off Prompt for Personal Claude Code (`fable[1m]`)

Copy and paste this into your personal Claude Code (`fable[1m]`) session (with `~/.claude/skills/rattle` and `~/.claude/skills/antt` loaded):

---

```text
Read the `rattle` and `antt` skills first, then read:
- experimental/rattle/README.md
- experimental/rattle/xrpl-codec-rattle/SPEC.md
- experimental/rattle/xrpl-light-rattle/SPEC.md

We are building two experimental, formally verified Rattle crates under `experimental/rattle/` (completely isolated from the main Cargo workspace, strictly experimental):

1. `experimental/rattle/xrpl-codec-rattle/`:
   - Start with Phase 1: `vl` (matching `crates/xrpl-codec/src/vl.rs`) and `field_id` (matching `crates/xrpl-codec/src/field.rs`).
   - Write `#[total]` Rattle implementations with AnTT `requires`/`ensures` contracts proving:
     (a) zero panics / zero out-of-bounds reads on arbitrary `&[u8]` input,
     (b) `decode_vl(encode_vl(n)) == Ok(n)` round-trip bijectivity and canonical minimal encoding,
     (c) `decode_field_id(encode_field_id(t, f)) == Ok((t, f))` round-trip bijectivity and strict `(type_code, field_code)` sort order.
   - Verify with `bazel test` / `rattle`, then add a differential CLI harness comparing byte-for-byte against `crates/xrpl-codec` on `tools/xrpl-pitwall` golden fixtures.
   - Once Phase 1 proofs are green, proceed to `STObject` canonical serialization and Phase 2 (`IOUAmount` normalization & arithmetic matching `crates/xrpl-codec/src/amount.rs`).

2. `experimental/rattle/xrpl-light-rattle/`:
   - Implement a `#[total]`, zero-allocation SHAMap Merkle proof verifier (`verify_state_proof` and `verify_tx_proof`, matching `crates/xrpl-light-core/src/lib.rs`) with AnTT proofs of memory safety, depth/nibble soundness, and exact Merkle commitment to `root`.
   - Then add `verify_ledger_header` (118-byte `LWR\0` header hash) and deduplicated UNL 80% quorum threshold tally.
   - Verify with `bazel test` / `rattle` and differentially test against real mainnet proofs from `xrpl-light-core`.

Work incrementally: get `vl` compiling and fully proved in AnTT first before expanding to `field_id`, `ser`, `amount`, and `xrpl-light-rattle`.
```
