# Challenger Formal Verification Proof Ledger (`xrpl-formal`)

Machine-checked formal verification suite for the Challenger XRPL validator node (`xrpl-rs`), organized into breakout proof modules with zero impact on normal workspace/release builds (`crates/xrpl-formal` is excluded from default workspace members).

## Toolchains
- **Kani Rust Verifier 0.68.0** + **CBMC 6.11.0** (symbolic bounded model checking directly on Rust MIR)
- **TLA+ / TLC** (`tla2tools.jar`, explicit-state model checking of distributed consensus & fork safety)
- **Miri 0.1.0** (`cargo +nightly miri`, Undefined Behavior & memory-aliasing verification)

---

## 1. TLA+ Distributed Consensus & Quorum Models (`specs/`)

Run with `make tla`:

| Spec | States Explored | Distinct States | Verified Safety Invariants | Status |
|---|---|---|---|---|
| `specs/XRPLConsensus.tla` | 4,559,952 | 665,664 | `TypeOK`, `Agreement` (no conflicting honest validations), `NoHonestEquivocation` (`SeqEnforcer`), `AvalancheBounds` | **PROVEN** (0 errors) |
| `specs/PreferredBranch.tla` | 24,577 | 4,096 | `TypeOK`, `NoSplitQuorum` (conflicting forks cannot both reach 80%), `QuorumImpliesPreferred` | **PROVEN** (0 errors) |
| `specs/NegativeUNL.tla` | 253 | 93 | `TypeOK`, `DisabledBound` (`|Disabled| <= (N-1)/4`), `EffectiveQuorumSafety` (`2*Q_eff > N + |Byzantine|`) | **PROVEN** (0 errors) |

---

## 2. Kani Symbolic Proofs on Live Rust Crates (`src/kani_*.rs`)

Run with `make kani-fast` (or `cargo kani --harness <name>`):

| Module | Harness | Property Formally Proven (All Symbolic Inputs) | Status |
|---|---|---|---|
| `src/kani_amount.rs` | `proof_xrp_amount_bounds` | `STAmount::xrp(drops)` accepts iff `drops < K_MP_TOKEN` (61-bit wire bound), never panics | **VERIFIED** |
| `src/kani_amount.rs` | `proof_xrp_wire_roundtrip` | `decode(encode(amt)) == Ok(amt)` (8-byte wire bijection for all `0..=K_MAX_NATIVE_N`) | **VERIFIED** |
| `src/kani_amount.rs` | `proof_xrp_decode_arbitrary_bytes_no_panic` | `STAmount::decode` never panics on any 8-byte XRP-tagged input & bounds `< K_MP_TOKEN` | **VERIFIED** |
| `src/kani_codec.rs` | `proof_vl_length_bijection` | `decode_vl_len(encode_vl_len(n)) == Ok(n)` for all `n <= 918_744` | **VERIFIED** |
| `src/kani_codec.rs` | `proof_vl_length_rejects_oversized` | `encode_vl_len` rejects all `n > 918_744` without panicking | **VERIFIED** |
| `src/kani_codec.rs` | `proof_vl_decode_arbitrary_no_panic` | `decode_vl_len` never panics on any `0..=3` byte slice & bounds `<= 918_744` | **VERIFIED** |
| `src/kani_consensus.rs` | `proof_quorum_80_byzantine_intersection` | `participants_needed(n, 80)` satisfies `1 <= q <= n` and `2*q > n + f` for all `n in 1..=256`, `5*f < n` | **VERIFIED** |
| `src/kani_consensus.rs` | `proof_avalanche_threshold_monotonic` | `Init -> Mid -> Late -> Stuck` thresholds are monotonically non-decreasing; `Stuck` is absorbing | **VERIFIED** |
| `src/kani_consensus.rs` | `proof_eff_close_time_strictly_monotonic` | `eff_close_time` preserves `0` sentinel and strictly satisfies `eff > parent_close_time` for all `close_time > 0` | **VERIFIED** |
| `src/kani_consensus.rs` | `proof_time_resolution_stays_in_bounds` | `get_next_ledger_time_resolution` always remains in `[10, 120]` | **VERIFIED** |
| `src/kani_consensus.rs` | `proof_seq_enforcer_no_equivocation` | `SeqEnforcer` rejects every `seq <= largest` within expiry window and advances strictly | **VERIFIED** |
| `src/kani_shamap.rs` | `proof_shamap_node_id_wire_bijection` | `SHAMapNodeID::from_bytes(id.to_bytes()) == Ok(id)` for all `depth <= 64`, rejects `depth > 64` | **VERIFIED** |
| `src/kani_shamap.rs` | `proof_shamap_node_id_child_invariants` | `child(b)` increments depth by 1 for `depth < 64, b < 16` and preserves parent prefix | **VERIFIED** |
| `src/kani_keylet.rs` | `proof_book_quality_keylet_roundtrip` | `Keylet::get_quality(Keylet::quality(base, rate)) == rate` and preserves top 24 base bytes | **VERIFIED** |
| `src/kani_fees.rs` | `proof_load_fee_track_bounds_and_progress` | `LoadFeeTrack` clamps local/remote/cluster fees in `[LFT_NORMAL_FEE, LFT_FEE_MAX]` with strict progress | **VERIFIED** |

Additional extended harnesses (`kani_amount::proof_canonicalize_iou_postcondition`, `kani_invariants::*`, `kani_keylet::proof_ripple_state_keylet_symmetry`, etc.) are included in the breakout modules for deeper/longer solver runs.

---

## 3. Miri UB & Conformance Verification (`src/conformance.rs`)

Run with `make miri` and `make test`:

| Test | What It Verifies | Status |
|---|---|---|
| `miri_secret_key_zeroize_no_ub` | `xrpl-crypto` Secp256k1 & Ed25519 `unsafe { write_volatile }` secret-key zeroization has 0 UB | **PASSED (Miri)** |
| `conformance_ledger_trie_preferred_branch` | Live `xrpl-consensus::LedgerTrie` fork tie-breaking & convergence matches `PreferredBranch.tla` | **PASSED (Miri)** |
| `conformance_quorum_intersection_all_unl_sizes` | BFT quorum intersection across UNL sizes `5..=50` | **PASSED (Miri)** |
| `conformance_seq_enforcer_restart_safety` | `SeqEnforcer` restart watermark prevents double-signing | **PASSED (Miri)** |
| `conformance_shamap_proof_soundness` | SHAMap inclusion/non-inclusion proof verification & tampered-root rejection | **PASSED (Miri)** |
| `miri_codec_and_fee_track_safety` | Codec VL/XRP edge values & `LoadFeeTrack` scaling under Miri | **PASSED (Miri)** |
