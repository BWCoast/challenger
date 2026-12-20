# `xrpl-light-rattle` — Formal Specification & Proof Plan

Reference Rust implementation: `crates/xrpl-light-core/src/lib.rs` (`verify_state_proof_bytes`, `verify_tx_proof_bytes`, `verify_ledger_header_bytes`).
Goal: End-to-end machine-code-verified XRPL light-client proof verifier (down to x86-64 Linux bytes via Rattle's verified backend).

## Phase 1: SHAMap Merkle Proof Verifier (`verify_state_proof`, `verify_tx_proof`)

### Domain & Cryptographic Primitives
- **Hash function**: `SHA512Half(data) = SHA512(data)[0..32]` (implemented in Rattle with proven bounds/memory safety and verified against NIST SHA-512 test vectors).
- **XRPL SHAMap Domain Prefixes (4 bytes)**:
  - `HASH_PREFIX_INNER_NODE = 0x4D494E00` (`MIN\0`) — 16 × 32-byte child hashes (512 bytes)
  - `HASH_PREFIX_LEAF_NODE  = 0x4D4C4E00` (`MLN\0`) — account-state leaf: `payload || key(32B)`
  - `HASH_PREFIX_TX_NODE    = 0x534E4400` (`SND\0`) — tx-with-meta leaf: `vl(tx) || vl(meta) || tx_hash(32B)`
- **Path traversal**:
  - 256-bit key = 64 nibbles (4 bits each, depth `0..64`), selecting branch `0..16` at each inner node.

### AnTT Proof Obligations
1. **Total & Panic-Free on Untrusted Proof Bytes**:
   - `#[total]` verifier accepts arbitrary untrusted `(root: [u8; 32], key: [u8; 32], leaf_bytes: &[u8], proof_nodes: &[u8])` and never panics, overflows, or reads out-of-bounds.
2. **Depth & Branch Soundness**:
   - Rejects proofs with depth `> 64`, malformed inner nodes (not 512 bytes / invalid sparse mask), or mismatched branch nibble at depth `d` (`branch(key, d)` must index the exact 32-byte child slot holding the running hash).
3. **Merkle Commitment Theorem**:
   - `verify_state_proof(root, key, leaf, proof) == Ok(())` **if and only if** the leaf hash `SHA512Half(MLN\0 || leaf || key)` chains through valid inner nodes at the exact nibbles of `key` up to `root`.
   - Same theorem for `verify_tx_proof` with `SND\0`.
4. **Zero-Allocation / Fast-Path Safety**:
   - Fixed-size stack buffers (no heap allocation in the inner loop) with bounds checks proved away in AnTT.

## Phase 2: Ledger Header & UNL Quorum Threshold Verifier

Matches `verify_ledger_header_bytes` in `crates/xrpl-light-core/src/lib.rs`:
- **Ledger Header Hash**: `SHA512Half(0x4C575200 ("LWR\0") || seq(4) || coins(8) || parent_hash(32) || tx_hash(32) || account_hash(32) || parent_close_time(4) || close_time(4) || close_time_resolution(1) || close_flags(1))` (118-byte fixed header).
- **UNL Quorum Tally**:
  - Given `unl_size` (e.g. 35), `quorum` (`>= ceil(0.8 * unl_size)`), and deduplicated verified validator indices, prove that `accept_quorum` returns `true` **iff** at least `quorum` distinct UNL validators signed the exact same `(ledger_seq, ledger_hash)` (no double-counting a single validator key!).

## Verification Harness
- Differential test against `crates/xrpl-light-core` using real mainnet state proofs, tx proofs, and ledger headers captured from `xrpl-light-relay` / `tools/xrpl-pitwall`.

## Status (2026-12-20)

Phase 1 and the header half of Phase 2 are proved, with no `axioms`, `unproved` or `proved = False`: see
Milestone 3 of `../STATUS.md` for the exact statements and their limits. The specifications are in `specs/`
(`Sha512.antt`, `Merkle.antt`, `Header.antt`) and the contracts in `src/lib.rt`. The verifier returns `Ok(depth)`
rather than `Ok(())`. The UNL quorum tally is not started.
