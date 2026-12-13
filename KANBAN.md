# `xrpl-rs` Disk-Backed Swarm Kanban Board

> **Anti-Compaction Architecture**: This file and `specs/*.md` are the authoritative state for the `xrpl-rs` rewrite (Option A: Consensus + Ledger-Sync Validator First, expanding to core transaction execution). Every subagent worker reads its assigned spec in `specs/`, implements its crate, passes `cargo test`, and updates its card status here.

## Columns

### Backlog

> Cards CARD-15 to CARD-22 come from an external review of `0f2b235` (2026-12-01). Builds and tests ran in an isolated container (`--network none`, no host mounts, no keys) on Rust 1.95, plus a host run on 1.94. Nothing in these cards was run against a public network. Challenger is still not ready for a public network.

- [x] **CARD-15** ([#1](https://github.com/LJ-XRPL/challenger/issues/1)): `xrpl-validator` — clean checkout does not compile: `src/dashboard.rs` embeds `../assets/hero.jpg` and `../assets/icon-192.png`, and `crates/xrpl-validator/assets/` is not committed
  - Resolution: committed `crates/xrpl-validator/assets/{hero.jpg,icon-192.png}` in `4431093`.
- [x] **CARD-16** ([#2](https://github.com/LJ-XRPL/challenger/issues/2)): workspace — undeclared minimum toolchain
  - Resolution: replaced `AtomicUsize::try_update` with a `compare_exchange_weak` loop in `crates/xrpl-light-relay/src/main.rs` (lowering MSRV to 1.89), added `rust-version = "1.89"` to `[workspace.package]` in `Cargo.toml`, and added `rust-toolchain.toml`.
- [ ] **CARD-17** ([#3](https://github.com/LJ-XRPL/challenger/issues/3)): workspace — the quality gate in `CONTRIBUTING.md` fails at HEAD
  - Progress: formatted workspace (`cargo fmt --all`) and verified `cargo clippy --workspace --all-targets -- -D warnings` passes with 0 warnings; `.github/workflows/ci.yml` and `.github/workflows/pitwall-corpus.yml` are ready to add once pushed with `workflow` scope.
- [x] **CARD-18** ([#4](https://github.com/LJ-XRPL/challenger/issues/4)): `e2e` — live end-to-end suite harness drift
  - Resolution: updated `e2e/harness/cluster.py` default `node_db_type = "bonneville"` and `[peer_tls] plain`, and accepted both `meta` and `metaData` in `e2e/tests/test_tier4_scenarios.py`.
- [x] **CARD-19** ([#5](https://github.com/LJ-XRPL/challenger/issues/5)): `deploy` — repo `Dockerfile` cannot build and defaults to joining a public network
  - Resolution: updated `Dockerfile` to `rust:1.89-bookworm`, removed `.dockerignore`d `COPY bench ./bench`, and changed `Dockerfile` + `docker-compose.yml` defaults to `--standalone` with loopback-only ports (`127.0.0.1`).
- [x] **CARD-20** ([#6](https://github.com/LJ-XRPL/challenger/issues/6)): docs — Mainnet parity claim is not reproducible from the repository
  - Resolution: updated `README.md` and `docs/STATUS.md` to report the exact offline-reproducible corpus (62 committed golden fixtures, 10 Mainnet) and mark live multi-ledger runs as unreproduced until packaged.
- [x] **CARD-21** ([#6](https://github.com/LJ-XRPL/challenger/issues/6)): docs — `README.md` contradicts `SECURITY.md` and `docs/STATUS.md` on Mainnet
  - Resolution: aligned `README.md` status banner and summary to `docs/STATUS.md` (single source of truth) and `SECURITY.md`.
- [x] **CARD-22**: docs — stale names and counts after binary rename and nodestore change
  - Resolution: updated `README.md`, `CONTRIBUTING.md`, `docs/STATUS.md`, and `SECURITY.md` to `challenger`, 14 workspace crates (+ 3 excluded), and 78 transaction types.
- [ ] **CARD-23**: docs — no guide for joining Challenger Alphanet, and `SECURITY.md` and `docs/OPERATING.md` contradict the public beta
  - Evidence (`ffdba01`):
    - Nothing in `docs/` explains how to join Alphanet. `vl.alphanet.lukejudges.com` is plain JSON, not a signed validator list, so `[validator_list_sites]` cannot use it.
    - `SECURITY.md` paragraph 1 describes live Mainnet and Alphanet operation; paragraph 2 says "Do not point it at a public network. Local tests and local clusters … are the only verification."
    - `docs/OPERATING.md` says the binary "does not ship a WebSocket server" (`rpc.rs` serves `/` and `/ws`), that the store is a "NuDB-style `FileNodeStore`" (it is Bonneville), and that `Cargo.toml` "does not pin `rust-version`" (it is `1.89`).
  - Done in this PR:
    - new `docs/ALPHANET.md`: observer config, bootstrap, how to check the node is following, and how to measure (and not to measure) arrival times. Tested with two observers (Google Cloud `us-east4`, `asia-southeast1`) on 2026-12-13: `server_state: full`, 5 peers, 0 hash mismatches over 116 ledgers, `pubkey_validator: none`.
    - `SECURITY.md` paragraph 2 reworded: keeps the no-funds and no-Mainnet-keys rules, allows non-validating nodes on public networks.
    - The three false `OPERATING.md` intro lines corrected, and a link from the README's Alphanet section.
  - Still open:
    - `OPERATING.md` still describes the old layout further down (the `FileNodeStore` dashboard row at the NodeStore table, the `xrpl-validator` binary name in examples, the "local only" framing in the title paragraph).
    - Publishing a signed validator list for Alphanet would let observers use `[validator_list_sites]` instead of a hand-copied `[validators]` block.
- [ ] **CARD-24** ([#12](https://github.com/LJ-XRPL/challenger/issues/12)): `xrpl-light-relay` / Mesh — newest-first `account_tx` returns an empty first page with a marker
  - Evidence: `xrpl-pitwall parity --target wss://mesh.lukejudges.com/ --ref wss://s2.ripple.com/` (built at `ffdba01`) on 2026-12-13 gives 21 PASS / 1 WARN / 2 FAIL, from Google Cloud `us-east4` and `asia-southeast1`:
    - FAIL `account_tx_tip_20` and `account_tx_sentinels`, 12 of 12 repeats plus one more from a third network.
    - Request `{"command":"account_tx","account":"rGRUZfeqTrwizmiT4fZdVYgEWdoac2WBQ","limit":20}` gets back `status: success`, `stitched_lakehouse: true`, `transactions: []`, and a `marker`. `s2.ripple.com` returns 20 transactions. The `-1`/`-1` sentinel form gives 0 against 5.
    - The ranged, `forward: true`, `api_version: 2`, binary and historical-page variants all pass.
    - The WARN (`account_info_amm`) is `s2.ripple.com` returning `internal`, not the mesh.
  - Impact: a client that reads only the first page (xrpl.js `client.request` does not auto-page) shows no history for an active account. The rpc.lukejudges.com page reports 23/24.
  - rippled (`src/xrpld/rpc/handlers/account/AccountTx.cpp`, `develop`): `forward` defaults to `false` (newest first). With no range, the range is the full validated span. `-1` means no bound.
  - Verify: rerun the two filters, `xrpl-pitwall parity … --filter account_tx_tip` and `--filter account_tx_sentinels`, and expect PASS.
- [ ] **CARD-25**: `xrpl-light-client` — the `fee` RPC makes up `open_ledger_fee` and `median_fee` (always `ceil(base_fee × 1.2)`) instead of reporting the network's values
  - Evidence (`ffdba01`, `crates/xrpl-light-client/src/wallet_ws.rs`, `handle_fee_value`):
    - Code: `let open_fee = ((base_fee * 12) + 9) / 10).max(10)` is written to both `drops.open_ledger_fee` and `drops.median_fee`, while `levels.open_ledger_level` and `median_level` are hard-coded to `"256"`.
    - This is the `fee` path for local RPC, wallet WS and `--join-mesh` relays (`mesh_relay.rs` → `dispatch_wallet_command`).
  - Observed 2026-12-13, base fee 10:
    - `challenger-light --join-mesh` relays (São Paulo, Johannesburg): `open_ledger_fee "12"`, `median_fee "12"`, levels 256.
    - `s2.ripple.com` and `xrplcluster.com`: `open_ledger_fee "10"`, `median_fee "5000"`, `median_level "128000"`.
    - So the reply contradicts itself: a 1.2× fee next to a 1.0× level.
  - rippled (`src/xrpld/app/misc/detail/TxQ.cpp`, `TxQ::doRPC`, `develop`): `open_ledger_fee = toDrops(openLedgerFeeLevel, effectiveBaseFee)` and `median_fee = toDrops(medFeeLevel, baseFee)`, so drops and levels always agree.
  - Impact:
    - Wallets using a light relay for fee estimation overpay 20% (12 instead of 10).
    - `median_fee` understates the real median 400× (12 vs 5000).
    - A registry truth challenge comparing fees can reject the relay; on 2026-12-13 the mesh registry returned `relay failed RPC truth challenge (invalid_base_fee)` until its own check was relaxed.
  - Fix: report what can be verified (`base_fee` and `minimum_fee` from `FeeSettings`). Then either:
    - (a) take `open_ledger_fee`, `median_fee` and `levels` from a peer's `fee` reply, labelled unverified in `challenger_proof`; or
    - (b) report `open_ledger_fee = base_fee` with `open_ledger_level "256"` and `median_fee` with `median_level`, consistently, and drop the 1.2× markup.
  - Verify: compare `fee` from a `--join-mesh` relay with `s2.ripple.com` at the same ledger. `base_fee`, `minimum_fee` and `open_ledger_fee` should match, and each `*_fee` should equal `toDrops(*_level, base_fee)`.

### Ready

### In Progress

### Verify

### Done
- [x] **CARD-01**: Workspace Scaffolding, Kanban Board & Crate Specifications (`the repository root`)
- [x] **CARD-02**: `xrpl-crypto` — SHA-512Half, HashPrefix, AccountID (RIPEMD160(SHA256)), Base58Check (`rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz`), Ed25519 & secp256k1 signing/verification, NodePublic/NodePrivate (`specs/01-crypto.md`)
- [x] **CARD-03**: `xrpl-codec` — Canonical XRPL Binary Codec: Type/Field header encoding, `UInt8/16/32/64/128/160/256`, `STAmount` (XRP drops & IOU exponent/mantissa canonical math), `Blob`, `AccountID`, `STObject`, `STArray`, signing-hash (`STX`/`TXN`/`VAL`/`PRP`) serialization (`specs/02-codec.md`)
- [x] **CARD-04**: `xrpl-shamap` — 16-way SHAMap Radix/Merkle Tree (`SHAMapInnerNode` `MIN\0` + `INR\0` v2 16-branch bitmask, `SHAMapLeafNode` for `AccountState` `MLN\0`, `TransactionNoMeta` `TXN\0`, `TransactionWithMeta` `SND\0`), canonical root hash computation (`LWR\0` ledger header hash), CoW snapshots, delta/diff, inclusion/exclusion proofs & partial sync (`specs/03-shamap.md`)
- [x] **CARD-05**: `xrpl-nodestore` — Content-addressable 256-bit key-value NodeObject store (`NodeObjectType`: `hotLEDGER`, `hotACCOUNT_NODE`, `hotTRANSACTION_NODE`, `hotTRANSACTION`), 9-byte NuDB/RocksDB prefix format, in-memory + disk-backed WAL/blob store, ledger header + state tree persistence (`specs/04-nodestore.md`)
- [x] **CARD-06**: `xrpl-overlay` — XRPL P2P Overlay & Wire Protocol: 6-byte big-endian header (4-byte payload size + 2-byte `MessageType`), HTTP Upgrade handshake (`Upgrade: XRPL/2.2`, `Public-Key`, `Session-Signature`), and wire messages (`mtHELLO`, `mtPING`, `mtSTATUS_CHANGE`, `mtPROPOSE_LEDGER`, `mtVALIDATION`, `mtTRANSACTION`, `mtGET_LEDGER`, `mtLEDGER_DATA`) + peer manager (`specs/05-overlay.md`)
- [x] **CARD-07**: `xrpl-consensus` — RCPA (Ripple Consensus Protocol Algorithm) State Machine: `Open` → `Establish` → `Processing` → `Accepted`, avalanche thresholds (`50% -> 65% -> 75% -> 80%`), UNL quorum calculation (`>= 80%`), disputed transaction voting, close-time rounding, and canonical `STValidation` signing (`specs/06-consensus.md`)
- [x] **CARD-08**: `xrpl-tx-engine` — Deterministic Ledger State View & Core Transactors: `LedgerHeader`, Keylet derivation (`account`, `line`, `offer`, `directory`, `escrow`, `paychan`, `check`, `amendments`, `fees`), `TER` result codes, invariant checker (XRP not created, account roots match), and core transactors (`Payment` XRP+IOU, `AccountSet`, `TrustSet`, `OfferCreate`, `OfferCancel`, `EscrowCreate/Finish/Cancel`, `TicketCreate`, `SetRegularKey`, `SignerListSet`) (`specs/07-tx-engine.md`)
- [x] **CARD-09**: Full Historical Amendment Matrix Parity (`96` mainnet amendments in `fixtures/mainnet-features.txt`) — `xrpl-tx-engine` 96/96 matrix + `AmendmentTable` wired to `[amendments]`/`[veto_amendments]`, Genesis `Keylet::amendments()`, `AmendmentSet` voting (`do_validation`/`do_voting` on flag ledgers), and `feature` JSON-RPC (`specs/08-validator.md`)
- [x] **CARD-10**: `xrpl-validator` — Validator Client Binary & Multi-Node Consensus Harness: Combines `xrpl-overlay`, `xrpl-consensus`, `xrpl-shamap`, `xrpl-nodestore`, and `xrpl-tx-engine` into a live validator node (`xrpl-validator`), CLI + config loader (`xrpld.cfg` compatible), JSON-RPC status server (`server_info`, `ledger`, `account_info`, `consensus_info`, `submit`, `feature`), `SyncEngine` catchup & `WrongLedger` recovery, persistent `NodeStore` recovery, and multi-validator integration tests proving chain progression and bit-exact ledger hash consensus (`specs/08-validator.md`)
- [x] **CARD-11**: Specialized transactors (`xrpl-codec` + `xrpl-tx-engine`) — Checks (3), Payment Channels (3), `DepositPreauth`, `AccountDelete`, NFToken (6), `Clawback`, AMM (7), DID (2), PriceOracle (2), MPTokensV1 (4), Credentials / PermissionedDomains / `DelegateSet` (6), `Batch` (`BCH\0` signing, 4 modes), and pseudo-transactions (`SetFee`, `UNLModify`, flag-ledger `update_negative_unl`), with their keylets, ledger entries and invariants
- [x] **CARD-12**: TLS 1.3 peer transport (`xrpl-overlay` + `xrpl-validator`) — ephemeral self-signed certificate, `plain` / `tls` / `auto` transport modes, session cookie bound into the `Upgrade: XRPL/2.2` `Session-Signature`, `--peer-tls` / `[peer_tls]` configuration, multi-validator TLS consensus tests
- [x] **CARD-13**: One-command setup and telemetry dashboard (`xrpl-validator` + `scripts/`) — `GET /` and `GET /dashboard`, `GET /api/telemetry`, `GET /metrics` (Prometheus), `xrpl-validator init`, `scripts/one-click-validator.sh` and `scripts/start-validator.sh` (`specs/09-dashboard-setup.md`)
- [x] **CARD-14**: Whole-project integration — flag-ledger Negative UNL update and `SetFee` fee sync wired into `LedgerManager::close_ledger_with_outcome`, specialized transactors exercised through validator RPC `submit` + consensus, test fixtures vendored into `fixtures/`, portable paths, MIT licence, documentation (`README.md`, `docs/`, per-crate READMEs)
