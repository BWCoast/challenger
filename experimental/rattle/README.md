# Experimental Rattle Verification Track (`xrpl-rs`)

> [!WARNING]
> **Experimental / research-only.** [Rattle](https://github.com/anthropics/rattle) is an unaudited research preview and is **not** intended for production deployment. Everything under `experimental/rattle/` is isolated from the main Cargo workspace and used strictly for formal proof experiments, differential testing against Rust `xrpl-rs`, and performance benchmarking.

## Targets

1. **[`xrpl-codec-rattle/`](xrpl-codec-rattle/SPEC.md)** — Verified XRPL binary codec kernel:
   - Phase 1: Variable-length prefix (`vl`), `FieldId` header encoding/decoding, canonical `STObject` wire parser/serializer & signing-bytes ordering (`crates/xrpl-codec/src/{vl,field,ser,sign}.rs`).
   - Phase 2: `XRPAmount` & `IOUAmount` normalization and exact decimal arithmetic (`crates/xrpl-codec/src/amount.rs`).
2. **[`xrpl-light-rattle/`](xrpl-light-rattle/SPEC.md)** — Verified `xrpl-light` Merkle proof & ledger-header verifier:
   - Phase 1: SHAMap inner/leaf SHA-512-Half Merkle proof verification (`verify_state_proof_bytes`, `verify_tx_proof_bytes` in `crates/xrpl-light-core/src/lib.rs`).
   - Phase 2: Ledger header hash & UNL 80% quorum threshold tally (`verify_ledger_header_bytes`).

## Host Requirements & Mac Pro Note

Rattle's verified backend **only targets x86-64 Linux with AVX2** (and `./bootstrap.sh` needs **32 GiB RAM** and ~4–6 hours on 12 cores):

- **Intel Mac Pro (x86-64 + AVX2)**: Run inside an x86-64 Linux VM (UTM / OrbStack / Lima / Docker Desktop) with ≥32 GiB RAM allocated.
- **Apple Silicon Mac Pro (M2 Ultra / ARM64)**: Rosetta 2 does not expose AVX2, so Rattle cannot compile/execute natively on ARM64. Edit & drive `fable[1m]` from your Mac Pro, and run `rattle` / `bazel` builds over SSH on an x86-64 Linux box (e.g. a temporary Hetzner `cx52`/`ccx33` with 32 GB RAM).

## Quick Start with Personal Claude Code (`fable[1m]`)

1. The `rattle` and `antt` agent skills are installed in `~/.claude/skills/{rattle,antt}` (from `$HOME/rattle/skills/`).
2. Bootstrap the Rattle compiler once on an x86-64 Linux host with 32 GiB RAM:
   ```sh
   cd "$HOME/rattle/antt" && rustup target add x86_64-unknown-linux-musl
   cd "$HOME/rattle/rattle" && ./bootstrap.sh
   ```
3. Launch personal Claude Code (`fable[1m]`) and feed it [`FABLE_PROMPT.md`](FABLE_PROMPT.md).
