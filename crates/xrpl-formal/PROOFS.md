# Challenger Formal Verification Proof Ledger (`xrpl-formal`)

Machine-checked formal verification, property-based testing, and ASan fuzzing suite for the Challenger XRPL validator node (`xrpl-rs`), organized into breakout modules with zero impact on normal workspace/release builds (`crates/xrpl-formal` is excluded from default workspace members).

## Toolchains
- **Kani Rust Verifier 0.68.0** + **CBMC 6.11.0** (symbolic bounded model checking directly on Rust MIR)
- **TLA+ / TLC** (`tla2tools.jar`, explicit-state model checking of distributed consensus, fork safety, crash recovery, and state-machine invariants)
- **Miri 0.1.0** (`cargo +nightly miri`, Undefined Behavior & memory-aliasing verification)
- **Proptest 1.12** (randomized property-based testing for stateful `xrpl-tx-engine` invariants and `xrpl-bonneville` crash/compaction/recovery)
- **libFuzzer + ASan** (`cargo +nightly fuzz`, coverage-guided fuzzing across 7 untrusted-input targets)

---

## 1. TLA+ Distributed Consensus & Subsystem Models (`specs/`)

Run with `make tla`:

| Spec | States Explored | Distinct States | Verified Safety Invariants | Status |
|---|---|---|---|---|
| `specs/XRPLConsensus.tla` | 4,559,952 | 665,664 | `TypeOK`, `Agreement` (no conflicting honest validations), `NoHonestEquivocation` (`SeqEnforcer`), `AvalancheBounds` | **PROVEN** (0 errors) |
| `specs/PreferredBranch.tla` | 24,577 | 4,096 | `TypeOK`, `NoSplitQuorum` (conflicting forks cannot both reach 80%), `QuorumImpliesPreferred` | **PROVEN** (0 errors) |
| `specs/NegativeUNL.tla` | 253 | 93 | `TypeOK`, `DisabledBound` (`|Disabled| <= (N-1)/4`), `EffectiveQuorumSafety` (`2*Q_eff > N + |Byzantine|`) | **PROVEN** (0 errors) |
| `specs/BonnevilleCrash.tla` | 53 | 28 | `TypeOK`, crash/checkpoint/journal recovery preserves committed ledger prefix & state root consistency | **PROVEN** (0 errors) |
| `specs/LedgerSync.tla` | 82 | 40 | `TypeOK`, ledger catchup/sync convergence and validated-prefix monotonicity | **PROVEN** (0 errors) |
| `specs/PaymentSandbox.tla` | 18 | 18 | `TypeOK`, deferred-credit isolation and atomic rollback/apply semantics | **PROVEN** (0 errors) |
| `specs/TicketPool.tla` | 1,177 | 343 | `TypeOK`, non-double-spend and monotonic ticket allocation/consumption invariants | **PROVEN** (0 errors) |
| `specs/OnlineDelete.tla` | 3,378 | 688 | `TypeOK`, `OnlineDeleteNeverPrunesTip`, `OnlineDeleteNeverPrunesPinnedSnapshot`, `RetentionWindowPreserved` | **PROVEN** (0 errors) |

---

## 2. Kani Symbolic Proofs on Live Rust Crates (`src/kani_*.rs`)

Run with `make kani-fast` (26/26 verified, 0 failures):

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
| `src/kani_dispute.rs` | `proof_disputed_tx_vote_tally_no_double_count` | `DisputedTx` vote tallying never double-counts peers, preserves totals on flips, and cleanly decrements on `un_vote` | **VERIFIED** |
| `src/kani_dispute.rs` | `proof_disputed_tx_unanimous_never_flips` | Unanimous `DisputedTx` votes (`our_vote && nays == 0` or `!our_vote && yays == 0`) never flip or advance avalanche state | **VERIFIED** |
| `src/kani_dispute.rs` | `proof_disputed_tx_avalanche_flip_requires_threshold` | Proposing `DisputedTx::update_vote` flips iff `weight > required_pct` and `avalanche_state` never regresses | **VERIFIED** |
| `src/kani_shamap.rs` | `proof_shamap_node_id_wire_bijection` | `SHAMapNodeID::from_bytes(id.to_bytes()) == Ok(id)` for all `depth <= 64`, rejects `depth > 64` | **VERIFIED** |
| `src/kani_shamap.rs` | `proof_shamap_node_id_child_invariants` | `child(b)` increments depth by 1 for `depth < 64, b < 16` and preserves parent prefix | **VERIFIED** |
| `src/kani_keylet.rs` | `proof_book_quality_keylet_roundtrip` | `Keylet::get_quality(Keylet::quality(base, rate)) == rate` and preserves top 24 base bytes | **VERIFIED** |
| `src/kani_fees.rs` | `proof_load_fee_track_bounds_and_progress` | `LoadFeeTrack` clamps local/remote/cluster fees in `[LFT_NORMAL_FEE, LFT_FEE_MAX]` with strict progress | **VERIFIED** |
| `src/kani_light.rs` | `proof_light_decode_header_rejects_truncated_no_panic` | `xrpl_light_core::decode_header_bytes` rejects truncated/corrupt headers without panicking | **VERIFIED** |
| `src/kani_light.rs` | `proof_light_quorum_80_threshold_bft_safety` | `LightVerifier` 80% quorum `(n*4).div_ceil(5)` satisfies `2*q > n + f` for all `n in 1..=512`, `5*f < n`, and fail-closed `n == 0 => q == 0` | **VERIFIED** |
| `src/kani_light.rs` | `proof_light_is_unl_expired_monotonic` | `LightVerifier::is_unl_expired` is fail-closed on revocation / `now == 0` and monotonic in `now` | **VERIFIED** |
| `src/kani_light.rs` | `proof_light_format_xrp_drops_no_panic_all_i64` | `xrpl_light_core::format_xrp_drops` never panics or overflows across all `i64` (`i64::MIN..=i64::MAX`) | **VERIFIED** |
| `src/kani_overlay.rs` | `proof_overlay_try_decode_header_arbitrary_no_panic` | `xrpl_overlay::framing::try_decode_header` never panics on arbitrary untrusted P2P frame bytes | **VERIFIED** |
| `src/kani_archive.rs` | `proof_archive_decode_footer_arbitrary_no_panic` | `challenger_archive::pack::decode_footer` never panics on arbitrary bytes | **VERIFIED** |
| `src/kani_archive.rs` | `proof_archive_read_ledger_corrupt_slot_no_panic` | `read_ledger_from_pack_with_dict` never panics or OOB-indexes on corrupt slot offsets/lengths | **VERIFIED** |
| `src/kani_archive.rs` | `proof_archive_bloom_index_in_bounds` | `CHALBLOOM` bit/byte indexing stays strictly within allocated filter bounds | **VERIFIED** |

---

## 3. Miri UB & Conformance Verification (`src/conformance.rs`)

Run with `make miri` and `make test` (6/6 passed under Miri):

| Test | What It Verifies | Status |
|---|---|---|
| `miri_secret_key_zeroize_no_ub` | `xrpl-crypto` Secp256k1 & Ed25519 `unsafe { write_volatile }` secret-key zeroization has 0 UB | **PASSED (Miri)** |
| `conformance_ledger_trie_preferred_branch` | Live `xrpl-consensus::LedgerTrie` fork tie-breaking & convergence matches `PreferredBranch.tla` | **PASSED (Miri)** |
| `conformance_quorum_intersection_all_unl_sizes` | BFT quorum intersection across UNL sizes `5..=50` | **PASSED (Miri)** |
| `conformance_seq_enforcer_restart_safety` | `SeqEnforcer` restart watermark prevents double-signing | **PASSED (Miri)** |
| `conformance_shamap_proof_soundness` | SHAMap inclusion/non-inclusion proof verification & tampered-root rejection | **PASSED (Miri)** |
| `miri_codec_and_fee_track_safety` | Codec VL/XRP edge values & `LoadFeeTrack` scaling under Miri | **PASSED (Miri)** |

---

## 4. Property-Based Testing (`src/proptests.rs`)

Run with `make test` (14/14 proptest suites + 10 `xrpl-validator` invariant tests passed):

| Property | Cases | What It Verifies | Status |
|---|---|---|---|
| `prop_xrp_not_created_exact_conservation` | 256 | `XRPNotCreated` accepts multi-account mutations iff exact drop conservation holds | **PASSED** |
| `prop_transaction_fee_check_bounds` | 256 | `TransactionFeeCheck` accepts iff `paid_fee <= tx_fee && paid_fee < K_MAX_NATIVE_N` | **PASSED** |
| `prop_account_roots_not_deleted_enforced` | 256 | `AccountRootsNotDeleted` rejects deleting `AccountRoot` on non-`AccountDelete` txs | **PASSED** |
| `prop_ripple_state_keylet_symmetry` | 256 | `Keylet::ripple_state(a, b, c) == Keylet::ripple_state(b, a, c)` across random accounts & currencies | **PASSED** |
| `prop_amm_keylet_symmetry` | 256 | `Keylet::amm(a, b) == Keylet::amm(b, a)` across random XRP/IOU issue pairs | **PASSED** |
| `prop_iou_amount_wire_roundtrip` | 256 | Valid IOU `STAmount` values round-trip cleanly through canonical 48-byte wire encoding | **PASSED** |
| `prop_bonneville_matches_reference_across_reopens_and_compaction` | 32 × ≤20 ops | Randomized `FlatState` ledger commits, checkpoints, compactions, and crash-reopens match an in-memory `BTreeMap` model and pass `verify_all()` | **PASSED** |
| `prop_live_payment_xrp_conservation_and_atomic_rollback` | 256 (stress: 1,000) | Live `xrpl-tx-engine` XRP `Payment`: exact drop conservation on `tesSUCCESS`, bounded fee on `tec*`, zero state diff on `tef*`/`tem*`/`ter*` | **PASSED** |
| `prop_live_ticket_create_and_owner_count_invariant` | 256 (stress: 1,000) | Live `TicketCreate`: exact XRP conservation, `OwnerCount`/`TicketCount` accounting, and atomic rollback on failure | **PASSED** |
| `prop_live_offer_create_and_cancel_invariants` | 256 (stress: 1,000) | Live `OfferCreate` + `OfferCancel`: exact XRP conservation, `OwnerCount` restoration, and zero leaked offer/directory SLEs | **PASSED** |
| `prop_ledger_trie_preferred_branch_maximality_and_tiebreak` | 256 | Live `xrpl_consensus::LedgerTrie` fork trees: `get_preferred` matches uncompressed reference walk with deterministic hash tie-breaking | **PASSED** |
| `prop_disputed_tx_randomized_votes_match_reference_map` | 256 | Live `xrpl_consensus::DisputedTx`: `yays()`/`nays()` match reference `BTreeMap` across 80-op sequences and `avalanche_state` never regresses | **PASSED** |
| `prop_light_verifier_never_reaches_quorum_below_threshold` | 256 | Live signed-UNL `LightVerifier` (Ed25519+Secp256k1): `< quorum_required()` distinct sigs (plus replays) never reach quorum; rogue/tampered sigs rejected | **PASSED** |
| `prop_light_verifier_rejects_expired_unl_and_bad_headers` | 256 | Live `LightVerifier` rejects expired/not-yet-effective UNLs and truncated/tampered 150-byte ledger headers | **PASSED** |
| `xrpl-validator::tx_queue::tests` (5 tests) | — | Fee-level/escalation monotonicity & overflow freedom (`u64::MAX`/`u128::MAX`), queue capacity/eviction order, duplicate hash & TTL | **PASSED** |
| `xrpl-validator::validator_list::tests` (5 tests) | — | Manifest sequence monotonicity, permanent `u32::MAX` revocation, fail-closed wrong-publisher/expired/rollback UNL checks | **PASSED** |

---

## 5. ASan `cargo-fuzz` Targets (`fuzz/fuzz_targets/`)

Run with `cargo +nightly fuzz run <target>` (11.1M+ total runs across 7 targets, 0 crashes):

| Target | Surface Fuzzed | Verified Runs | Crashes |
|---|---|---|---|
| `fuzz_codec` | `xrpl-codec` `deserialize`/`serialize`, `decode_vl_len`, `STAmount::decode`, header decode | — (part of 9.58M baseline) | **0** |
| `fuzz_overlay` | `xrpl-overlay::framing::try_decode_header` untrusted P2P frame headers | — (part of 9.58M baseline) | **0** |
| `fuzz_shamap` | `SHAMapNodeID::from_bytes`, `DecodedNode::from_wire_bytes` | — (part of 9.58M baseline) | **0** |
| `fuzz_archive` | `CHALPACK` footer/slot reads and `decode_binary_ledger` | — (part of 9.58M baseline) | **0** |
| `fuzz_light` | `LightVerifier` UNL JSON, manifests, proposals, validations, ledger headers, keylets | 222,242 (13.9k exec/s) | **0** |
| `fuzz_rpc` | Arbitrary JSON -> `amount_from_json` / `stobject_from_json` -> binary round-trip -> JSON | 1,295,439 (81.0k exec/s) | **0** |
| `fuzz_bonneville` | Corrupt `journal.log` / `checkpoint.bin` / `objects-000001.log` recovery via `FlatState::open` + `verify_all` | 8,741 (546 exec/s) | **0** |
