# XLS-Draft: Compact Transaction Metadata, Byte-Bounded `tecOVERSIZE`, and Extended VL Safety Valve

```
Title:           Compact Transaction Metadata & Byte-Bounded Oversize Enforcement
Author:          Luke Judges (@LJ-XRPL)
Status:          Draft
Type:            Standards Track (Consensus Amendment)
Requires:        -
Created:         2026-12-17
```

---

## 1. Abstract

This specification proposes a three-part consensus amendment (`featureCompactMetadata`) that eliminates transaction metadata bloat and permanently prevents metadata serialization cliffs on the XRP Ledger:

1. **Identity-Preserving Delta `FinalFields` + `PreviousObjectHash`**: For `ModifiedNode` entries, emit only **changed fields** plus a small deterministic set of **identity/routing fields** (`kSmdIdentity`) in `FinalFields`, alongside a 32-byte `PreviousObjectHash` (`sfPreviousObjectHash`) committing to the pre-transaction serialized ledger object.
2. **Byte-Bounded `tecOVERSIZE` (`POLICY_CAP < CODEC_CAP`)**: Enforce a deterministic consensus byte cap (`kOversizeMetaDataBytes = 768 KiB`) alongside `kOversizeMetaDataCap = 5,200` entries so no valid transaction can ever exceed the wire serialization ceiling or amplify P2P/archive/Clio bandwidth.
3. **Extended Variable-Length Encoding (`0xFF` + 3 bytes, up to 16 MiB) as a Codec Safety Valve**: Reserve the currently invalid `0xFF` VL prefix for 4-byte length headers (`918,745 ..= 16,777,215` bytes) strictly as a codec safety valve so `CODEC_CAP` (`16 MiB`) sits an order of magnitude above `POLICY_CAP` (`768 KiB`).

---

## 2. Motivation

### 2.1 Metadata Bloat
Under current `rippled` rules (`SField::kSmdChangeNew`), every `ModifiedNode::FinalFields` serializes **every** non-excluded field of the modified `STLedgerEntry`, even when only a single field changed. A routine `Balance`-only update to an `AccountRoot` re-emits unchanged `Domain`, `EmailHash`, `MessageKey`, `NFTokenMinter`, `TransferRate`, and `Flags` on every touch. Across high-frequency accounts, AMMs, and DEX offers, unchanged fields account for ~80–90% of transaction tree storage, P2P `tx_set` gossip, Clio storage, and full-history archive growth.

### 2.2 Inverted Policy-vs-Codec Invariant
Today, the proactive guard `kOversizeMetaDataCap = 5,200` counts **touched ledger entries**, not serialized bytes. At `5,200` entries, an average entry size above ~177 bytes exceeds the 3-byte VL encoding ceiling (`kMaxValueOfLengthFor3ByteHeader = 918,744` bytes).

While `rippled`'s `metaDataTooLarge` check (`ApplyStateTable.cpp` / `Transactor.cpp`) prevents unhandled `std::overflow_error` crashes by resetting to a `tecOVERSIZE` fee claim (or `tefTOO_BIG`), the underlying invariant remains inverted:

- **Current:** `POLICY_CAP` (`5,200 × unbounded entry bytes`) can exceed `CODEC_CAP` (`918,744` bytes).
- **Proposed:** `POLICY_CAP` (`768 KiB`) is strictly less than `CODEC_CAP` (`16 MiB`), enforced deterministically before state commit.

### 2.3 Why Neither Single-Lever Proposal Alone Is Sufficient
- **Raising VL to 16 MiB alone** removes the 918 KB cliff but turns a 10-drop transaction into a potential **16 MB-per-tx state/P2P/Clio amplification vector**.
- **Stripping `FinalFields` to pure diffs alone** shrinks metadata but breaks wallets, explorers, and Clio indexers that read unchanged routing fields (`Account`, `LowLimit`/`HighLimit`, `Owner`, `Sequence`) directly from `ModifiedNode::FinalFields` without performing an extra ledger state lookup.

---

## 3. Specification

All changes below are gated on a single amendment: `featureCompactMetadata`.

### 3.1 `SField` Metadata Inclusion Flag: `kSmdIdentity`

Add a new `Smd` bitmask flag to `SField`:

| Flag | Value | Meaning |
|---|---|---|
| `kSmdNever` | `0x00` | Never include in metadata |
| `kSmdChangeOrig` | `0x01` | Include in `PreviousFields` when modified or deleted |
| `kSmdChangeNew` | `0x02` | Include in `ModifiedNode::FinalFields` (legacy full-object mode) |
| `kSmdDeleteFinal` | `0x04` | Include in `DeletedNode::FinalFields` |
| `kSmdCreate` | `0x08` | Include in `CreatedNode::NewFields` when non-default |
| `kSmdAlways` | `0x10` | Always include |
| **`kSmdIdentity`** | **`0x20`** | **Always include in compact `ModifiedNode::FinalFields` even when unchanged** |

#### Deterministic `kSmdIdentity` Field Set
The minimal routing/identity fields tagged with `kSmdIdentity` are:

- `sfAccount` (`AccountRoot`, `Offer`, `Escrow`, `PayChannel`, `Check`, `Ticket`, `DepositPreauth`, `DID`, `Credential`, `Delegate`, `Vault`, `MPToken`)
- `sfOwner` (`DirectoryNode`, `NFTokenOffer`, `SignerList`, `PermissionedDomain`, `Bridge`, `Oracle`)
- `sfLowLimit`, `sfHighLimit` (`RippleState` — identifies both counterparties and currency)
- `sfAsset`, `sfAsset2` (`AMM`, `Vault`)
- `sfTakerPays`, `sfTakerGets` *(currency/issuer identity when unchanged on partial-flag or owner-node updates; omitted if unchanged and non-Offer)*
- `sfSequence` (`AccountRoot`, `Offer`, `Ticket`)
- `sfRootIndex` (`DirectoryNode`, already `kSmdAlways`)
- `sfMPTokenIssuanceID`, `sfNFTokenID`, `sfVaultID`, `sfLoanID`, `sfLoanBrokerID` (object-specific primary identifiers)

All other fields (e.g., `sfDomain`, `sfEmailHash`, `sfMessageKey`, `sfNFTokenMinter`, `sfURI`, `sfData`, `sfSignerEntries`, `sfNFTokens`, `sfFlags`, `sfOwnerCount`, `sfTransferRate`, `sfTickSize`) are **omitted from `ModifiedNode::FinalFields` unless their value actually changed** in the transaction.

### 3.2 `sfPreviousObjectHash` on `ModifiedNode`

Introduce a new `Hash256` `SField`:

- **Field name:** `PreviousObjectHash` (`sfPreviousObjectHash`)
- **Type:** `STI_HASH256` (`5`)
- **Inclusion:** Emitted on every `ModifiedNode` when `featureCompactMetadata` is active.
- **Value:** `SHA-512Half("MLN\0" || pre_tx_serialized_sle_bytes || ledger_index)` — i.e., the exact SHAMap leaf hash of the ledger entry immediately prior to the transaction (matching the parent state tree leaf when touched once, or the intermediate state hash when modified multiple times within a single ledger).

#### Exact `ModifiedNode` Construction Rules (when `featureCompactMetadata` is active)
For each modified ledger entry (`orig` → `cur`):
1. `PreviousFields`: unchanged from legacy rules — contains every field with `kSmdChangeOrig` whose value differs between `orig` and `cur` (or was removed in `cur`).
2. `FinalFields`: contains every field in `cur` where:
   - the field's value differs from `orig` (or was newly added in `cur`) and `kSmdChangeNew` is set, **OR**
   - `kSmdIdentity` or `kSmdAlways` is set on the field.
3. `PreviousObjectHash`: set to the 32-byte SHAMap leaf hash of `orig`.
4. `CreatedNode::NewFields` and `DeletedNode::FinalFields`: **unchanged** (full object still emitted on creation and deletion, preserving full history reconstruction without prior-state lookups for created/deleted objects).

### 3.3 Byte-Bounded `tecOVERSIZE` Enforcement

Define a consensus protocol constant in `Protocol.h`:

```cpp
constexpr std::size_t kOversizeMetaDataBytes = 768 * 1024; // 786,432 bytes
```

When `featureCompactMetadata` is active:
1. During `ApplyStateTable::apply` (on closed ledgers and dry-run), after serializing `sMeta`:
   - If `sMeta->getDataLength() > kOversizeMetaDataBytes`, set `outcome.metaDataTooLarge = true` and return without mutating the target view.
2. In `Transactor::operator()`:
   - On `outcome.metaDataTooLarge`, execute the existing `resetToFeeClaim(tecOVERSIZE, fee)` path (preserving `tecOVERSIZE` fee claim semantics and `tefTOO_BIG` fallback if even the fee-claim metadata exceeds the cap).
3. `kOversizeMetaDataCap = 5,200` remains enforced as an early O(1) entry-count pre-check before metadata serialization.

### 3.4 Extended Variable-Length Encoding (`0xFF` Safety Valve)

Extend `Serializer::encodeLengthLength` / `addVL` / `SerialIter::getVL` when `featureCompactMetadata` is active:

| Prefix Byte `b0` | Length Range | Header Size | Formula |
|---|---|---|---|
| `0x00 ..= 0xC0` | `0 ..= 192` | 1 byte | `b0` |
| `0xC1 ..= 0xF0` | `193 ..= 12,480` | 2 bytes | `193 + ((b0 - 193) << 8) + b1` |
| `0xF1 ..= 0xFE` | `12,481 ..= 918,744` | 3 bytes | `12481 + ((b0 - 241) << 16) + (b1 << 8) + b2` |
| **`0xFF`** *(new)* | **`918,745 ..= 16,777,215`** | **4 bytes** | **`(b1 << 16) | (b2 << 8) | b3`** *(strictly `>= 918,745`)* |

**Canonical encoding rule (consensus-critical):**
- Decoders **MUST** reject non-canonical `0xFF` headers where `(b1 << 16) | (b2 << 8) | b3 <= 918_744`.
- Encoders **MUST** use the shortest valid header (1, 2, 3, or 4 bytes).
- Because `kOversizeMetaDataBytes` (`786,432`) `< 918,744`, normal transaction metadata will not emit `0xFF` headers, while the codec guarantees `CODEC_CAP` (`16,777,215` bytes) strictly dominates `POLICY_CAP` (`786,432` bytes) for all future protocol objects.

---

## 4. Ecosystem & Client Compatibility

### 4.1 Wallets, Explorers & Clio
- **Zero breakage for common queries:** Because `kSmdIdentity` preserves `Account`, `LowLimit`, `HighLimit`, `Owner`, `Sequence`, and primary object IDs in `ModifiedNode::FinalFields`, balance changes, trustline deltas, DEX fill parsers, and account-history indexers continue working without additional RPC round-trips.
- **Opt-in full-object expansion:** Clio and RPC servers (`tx`, `account_tx`, `ledger`) can optionally reconstruct full legacy `FinalFields` on read by merging `FinalFields` over the prior ledger's object (verified against `PreviousObjectHash`), providing a smooth migration path.

### 4.2 Light Clients & State-Proof Verification
- Light clients (e.g., `xrpl-light-client` / Challenger) that need the full pre- or post-transaction object can fetch the prior leaf via a standard SHAMap inclusion proof against the parent ledger's `account_hash`, verify `leaf_hash == PreviousObjectHash`, and apply `FinalFields` deterministically.

---

## 5. Security Considerations

1. **Elimination of Metadata DoS & Amplification:** Bounding metadata to `768 KiB` before state commit guarantees bounded memory, bounded P2P `tx_set` gossip size, and bounded archive/Clio growth per transaction.
2. **Canonical VL Decoding:** Enforcing `len >= 918_745` on `0xFF` headers preserves a bijection between byte representations and lengths (zero malleability in transaction/metadata hashes).
3. **Formal Verification:**
   - Codec round-trip & injectivity (`decode_vl_len(encode_vl_len(n)) == Ok(n)` and non-canonical `0xFF` rejection) are directly provable via Kani bounded model checking (`xrpl-formal`).
   - Transaction atomicity on `tecOVERSIZE` / `tefTOO_BIG` ensures no partial state writes ever leak into `OpenView`.

---

## 6. Reference Implementation Notes

- **`rippled`:**
  - `include/xrpl/protocol/Protocol.h` (`kOversizeMetaDataBytes`)
  - `include/xrpl/protocol/SField.h` & `sfields.macro` (`kSmdIdentity`, `sfPreviousObjectHash`)
  - `src/libxrpl/protocol/Serializer.cpp` (`0xFF` 4-byte VL branch)
  - `src/libxrpl/ledger/ApplyStateTable.cpp` (compact `ModifiedNode` builder + `kOversizeMetaDataBytes` check)
- **Challenger (`xrpl-rs`):**
  - `crates/xrpl-codec/src/vl.rs` (`0xFF` branch + Kani proofs)
  - `crates/xrpl-tx-engine/src/metadata.rs` (`smd::IDENTITY`, `sf::PREVIOUS_OBJECT_HASH`, compact `FinalFields` loop)
  - `crates/xrpl-tx-engine/src/transactor.rs` (`kOversizeMetaDataBytes` check feeding the existing `tecOVERSIZE` / `tefTOO_BIG` reset path)
