# `xrpl-formal` — Formal Verification Suite for Challenger

Dedicated formal verification module for the Challenger XRPL validator node (`xrpl-rs`). It lives in its own standalone crate (excluded from default workspace/release builds so it adds zero overhead to the validator binary) and combines three complementary formal methods:

1. **Kani (`cargo kani` + CBMC)** — bit-precise symbolic proofs directly over Challenger's real Rust MIR (`xrpl-codec`, `xrpl-consensus`, `xrpl-shamap`, `xrpl-tx-engine`).
2. **TLA+ / TLC (`specs/*.tla`)** — exhaustive explicit-state model checking of XRPL BFT consensus safety, `LedgerTrie` preferred-branch convergence, and Negative UNL quorum math.
3. **Miri (`cargo +nightly miri test`)** — Undefined Behavior & memory-aliasing verification across Challenger's `unsafe` secret-key zeroization (`xrpl-crypto`) and executable conformance bridges.

See **[PROOFS.md](PROOFS.md)** for the full table of verified theorems, state-space counts, and harness results.

---

## Layout

```text
crates/xrpl-formal/
├── Cargo.toml                  # Standalone manifest (forces pure-Rust sha2 `force-soft` for Kani/Miri)
├── Makefile                    # One-command targets: make all | test | miri | tla | kani-fast | kani
├── PROOFS.md                   # Machine-checked theorem ledger
├── README.md                   # This file
├── src/
│   ├── lib.rs                  # Module index
│   ├── kani_amount.rs          # [Kani] XRP/IOU arithmetic, canonicalization, 8-byte & 48-byte wire bijections
│   ├── kani_codec.rs           # [Kani] VL framing bijection (0..=918_744), Currency & Issue invariants
│   ├── kani_consensus.rs       # [Kani] 80% BFT quorum intersection, avalanche cutoffs, close-time monotonicity, SeqEnforcer, DisputedTx
│   ├── kani_shamap.rs          # [Kani] SHAMapNodeID 33-byte wire bijection, child depth & prefix containment, proof parser safety
│   ├── kani_fees.rs            # [Kani] FeeSettings reserve monotonicity & LoadFeeTrack scaling bounds
│   ├── kani_keylet.rs          # [Kani] Book quality keylet round-trip, ripple_state & AMM keylet symmetry
│   ├── kani_invariants.rs      # [Kani] Ledger-close invariant checkers (TransactionFeeCheck, XRPNotCreated, AccountRootsNotDeleted)
│   └── conformance.rs          # [Miri + Rust] Zero-UB volatile zeroize check & TLA+ <-> Rust conformance bridges
└── specs/
    ├── XRPLConsensus.tla/.cfg  # [TLA+] XRPL Consensus Agreement, NoHonestEquivocation, AvalancheBounds (4.56M states)
    ├── PreferredBranch.tla/.cfg# [TLA+] LedgerTrie NoSplitQuorum & QuorumImpliesPreferred (24.6K states)
    └── NegativeUNL.tla/.cfg    # [TLA+] Negative UNL DisabledBound & EffectiveQuorumSafety (253 states)
```

---

## Quickstart

### Prerequisites
```bash
# 1. Kani (Rust symbolic model checker)
cargo install --locked kani-verifier && cargo kani setup

# 2. Miri (Rust UB / aliasing verifier)
rustup toolchain install nightly --profile minimal --component miri rust-src

# 3. TLA+ TLC model checker (requires Java 17+)
mkdir -p ~/.local/share/tla
curl -fsSL https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar -o ~/.local/share/tla/tla2tools.jar
```

### Run Verification
```bash
cd crates/xrpl-formal

make test        # Executable Rust conformance tests
make miri        # Miri UB verification (xrpl-crypto zeroize + SHAMap + LedgerTrie + codec)
make tla         # TLC exhaustive model checking on all 3 TLA+ consensus specs
make kani-fast   # 15 verified fast Kani symbolic proofs (~30s total)
make all         # Run test + miri + tla + kani-fast
```

Run a single Kani harness:
```bash
cargo kani --manifest-path Cargo.toml --harness kani_consensus::proof_quorum_80_byzantine_intersection
```

---

## Full-Stack Verification Roadmap

| Priority | Target | Verification Goal | Tool |
|---|---|---|---|
| **Next 1** | `xrpl-light-core` | `LightVerifier` soundness: impossible to accept forged UNL manifest, quorum, header, or SHAMap proof | Kani + Miri |
| **Next 2** | `xrpl-tx-engine` (`tx/amm/`, `view.rs`) | AMM LP rounding monotonicity, constant-product invariant, `PaymentSandbox` deferred-credit & `OwnerCount` rules | Kani + TLA+ |
| **Next 3** | `xrpl-bonneville` | Crash-consistency across `journal.rs` / `checkpoint.rs` / `compact.rs` / `recover.rs` | TLA+ + Miri |
| **Next 4** | `xrpl-validator` / `xrpl-overlay` | Ledger catchup/sync convergence & untrusted P2P frame parser panic-freedom | TLA+ + Kani |
| **Next 5** | `challenger-archive` | `CHALPACK v3` footer/offset bounds & `CHALBLOOM v1` zero-false-negative invariant | Kani |
| **Next 6** | `xrpl-light-relay` | SWR cache freshness (`>= tip_seq - 1`) & bounded memory under WS floods | Kani + TLA+ |
