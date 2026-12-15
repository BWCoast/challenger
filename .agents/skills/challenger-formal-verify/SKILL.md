---
name: challenger-formal-verify
description: >-
  Direct and execute formal verification across the Challenger XRPL validator node
  (xrpl-rs) and trading stack (challenger-grpc) using Kani symbolic proofs,
  TLA+/TLC model checking, and Miri UB verification in crates/xrpl-formal/.
  Use whenever adding, auditing, or modifying safety-critical code in xrpl-consensus,
  xrpl-codec, xrpl-shamap, xrpl-tx-engine, xrpl-light-core, xrpl-bonneville,
  xrpl-light-relay, challenger-archive, or challenger-mm.
---

# Challenger Formal Verification Runbook

This skill directs how formal verification is structured, executed, and maintained across Challenger (`xrpl-rs` and `challenger-grpc`).

## Module & Toolchain Architecture

All formal proofs for `xrpl-rs` live in **`crates/xrpl-formal/`** (excluded from default workspace members in root `Cargo.toml` so normal validator builds and Docker images incur zero overhead):

- **Kani (`cargo kani` + CBMC):** Symbolic proofs on real Rust MIR in `crates/xrpl-formal/src/kani_*.rs`.
- **TLA+ / TLC (`~/.local/share/tla/tla2tools.jar`):** Exhaustive explicit-state model checking in `crates/xrpl-formal/specs/*.tla` + `.cfg`.
- **Miri (`cargo +nightly miri test`):** Undefined Behavior & aliasing checks in `crates/xrpl-formal/src/conformance.rs`.
- **Proof Ledger:** Every machine-checked theorem MUST be recorded in `crates/xrpl-formal/PROOFS.md` with its exact command and verified result (never claim a proof is verified without running it!).

## Critical Rules for This Codebase

1. **Always keep `sha2 = { version = "0.10", features = ["force-soft"] }` in `crates/xrpl-formal/Cargo.toml`.**
   - `xrpl-crypto` enables `sha2/asm` (`sha2-asm` C FFI) for production speed. Both Miri and Kani choke on C assembly FFI; Cargo feature unification with `force-soft` in `xrpl-formal` switches SHA-256/SHA-512 to pure Rust automatically without touching production crates.
2. **Avoid unbounded symbolic modulo/division or large loops in Kani harnesses.**
   - Constrain symbolic parameters to valid protocol domains (e.g., `resolutions = [10, 20, 30, 60, 120]`, `n in 1..=256`, `f <= n && 5 * f < n`) so CBMC proves each harness in seconds without arithmetic overflow inside `kani::assume`.
3. **Never touch `crates/xrpl-formal` in normal validator Docker builds.**
   - Keep `"crates/xrpl-formal"` in `exclude` in `/home/luke/xrpl-rs/Cargo.toml`.
4. **Use `-deadlock` with TLC for single-round or bounded-epoch specs.**
   - Terminating protocol specs (like single-round consensus) legitimately reach terminal states; verify safety invariants (`Agreement`, `NoSplitQuorum`, `EffectiveQuorumSafety`) with `make tla`.

## Verifier Selection Matrix (Full Stack)

| Subsystem / Crate | What to Formally Verify | Primary Tool | Breakout Target File |
|---|---|---|---|
| `xrpl-codec` | XRP/IOU bounds (`K_MP_TOKEN`, `K_MAX_NATIVE_N`), canonicalization, VL framing, wire bijections, panic-free decode | **Kani** | `src/kani_amount.rs`, `src/kani_codec.rs` |
| `xrpl-consensus` | 80% BFT quorum intersection, avalanche cutoffs, close-time monotonicity, `SeqEnforcer`, `DisputedTx` | **Kani + TLA+** | `src/kani_consensus.rs`, `specs/XRPLConsensus.tla`, `specs/PreferredBranch.tla`, `specs/NegativeUNL.tla` |
| `xrpl-shamap` | `SHAMapNodeID` 33-byte bijection, child prefix containment, proof verification soundness & malformed-blob safety | **Kani + Miri** | `src/kani_shamap.rs`, `src/conformance.rs` |
| `xrpl-tx-engine` | `FeeSettings`, `LoadFeeTrack`, keylet symmetry (`ripple_state`, `amm`), ledger-close invariants (`XRPNotCreated`, `TransactionFeeCheck`, `AccountRootsNotDeleted`), AMM LP rounding, `PaymentSandbox` deferred credits | **Kani + TLA+** | `src/kani_fees.rs`, `src/kani_keylet.rs`, `src/kani_invariants.rs` |
| `xrpl-light-core` | `LightVerifier` soundness (forged UNL/quorum/header/SHAMap proof rejection) | **Kani + Miri** | `src/kani_light.rs` (planned) |
| `xrpl-bonneville` | Crash-consistency across `journal.rs` / `checkpoint.rs` / `compact.rs` / `recover.rs` | **TLA+ + Miri** | `specs/BonnevilleCrash.tla` (planned) |
| `xrpl-validator` / `xrpl-overlay` | Ledger catchup/sync convergence; untrusted P2P frame parser panic-freedom | **TLA+ + Kani** | `specs/LedgerSync.tla` (planned) |
| `challenger-archive` | `CHALPACK v3` footer/offset bounds; `CHALBLOOM v1` zero-false-negative invariant | **Kani** | `src/kani_archive.rs` (planned) |
| `xrpl-crypto` | `unsafe { write_volatile }` secret-key zeroization; constant-time ops; ElGamal/PQ parser bounds | **Miri + Kani** | `src/conformance.rs` (pair with `zeroize-audit` & `constant-time-analysis` skills) |
| `challenger-grpc` (`mm.rs`) | `sign_tx_in_process` hard tx-type/fee/ticket caps; `TicketSequence` non-double-spend; `HlHedger` `max_pos_usd` | **Kani** | dedicated harnesses in `challenger-grpc` |

## Standard Verification Workflow

1. **Select the right tool** using the matrix above (pair with `tlaplus-from-source` for new TLA+ specs, `spec-to-code-compliance` for checking Rust against specs, and `rust-review` / `zeroize-audit` for security audits).
2. **Add breakout proofs** in `crates/xrpl-formal/src/kani_<module>.rs` or `crates/xrpl-formal/specs/<Spec>.tla`.
3. **Run the verifiers:**
   ```bash
   cd /home/luke/xrpl-rs/crates/xrpl-formal
   make test        # Rust conformance tests
   make miri        # Miri UB checks
   make tla         # TLC exhaustive model checking
   make kani-fast   # Verified fast Kani symbolic proofs
   ```
4. **Triage any failure honestly:**
   - If Kani/TLC finds a real counterexample, inspect whether it is a **genuine code bug**, a **protocol edge case** (like `K_MP_TOKEN` vs `K_MAX_NATIVE_N` or `eff_close_time(0) == 0`), or an **under-constrained harness assumption**.
5. **Update `crates/xrpl-formal/PROOFS.md`** with exact verified harness names, state counts, and results.
