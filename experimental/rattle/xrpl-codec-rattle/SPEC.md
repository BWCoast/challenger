# `xrpl-codec-rattle` — Formal Specification & Proof Plan

Reference Rust implementation: `crates/xrpl-codec/src/` (`vl.rs`, `field.rs`, `ser.rs`, `sign.rs`, `amount.rs`).
Differential test oracle: `tools/xrpl-pitwall/` golden mainnet fixtures + Rust `xrpl-codec` round-trip tests.

## Phase 1: Core Binary Wire Primitives (`vl`, `field_id`, `STObject` scanner)

### 1. Variable-Length Prefix (`vl`)
Matches `crates/xrpl-codec/src/vl.rs`:
- **Encoding bands**:
  - `len <= 192` → 1 byte `[len]`
  - `193 <= len <= 12_480` → 2 bytes `[193 + (n >> 8), n & 0xff]` where `n = len - 193`
  - `12_481 <= len <= 918_744` → 3 bytes `[241 + (n >> 16), (n >> 8) & 0xff, n & 0xff]` where `n = len - 12_481`
  - `len > 918_744` → `Err(LengthOverflow)`
- **AnTT Proof Obligations**:
  1. **Total & Panic-Free**: `#[total]` on all `decode_vl(buf: &[u8], pos: usize)` — never panics or reads out-of-bounds for any input slice/offset.
  2. **Round-Trip Bijectivity**: For all `len <= 918_744`, `decode_vl(encode_vl(len)) == Ok((len, encoded_len))`.
  3. **Canonicality (No Malleability)**: For all valid byte slices `b`, if `decode_vl(b) == Ok((len, n))`, then `encode_vl(len) == b[..n]`.

### 2. Field ID Header (`field_id`)
Matches `crates/xrpl-codec/src/field.rs`:
- Encodes `(type_code: u16, field_code: u16)` into 1, 2, or 3 bytes per XRPL binary serialization rules (`< 16` packed into high/low nibble, `>= 16` in trailing byte(s)).
- **AnTT Proof Obligations**:
  1. **Zero-UB / Panic-Free** decoder on arbitrary byte streams.
  2. **Round-Trip Bijectivity** for all valid `(type_code, field_code)` pairs (`1..=255`).
  3. **Canonical Sort Key Order**: `field_sort_key(a) < field_sort_key(b)` iff `(a.type_code, a.field_code) < (b.type_code, b.field_code)`.

### 3. Canonical `STObject` Wire Serializer & Signing-Bytes Filter
Matches `crates/xrpl-codec/src/ser.rs` and `crates/xrpl-codec/src/sign.rs`:
- **AnTT Proof Obligations**:
  1. **Strict Monotonicity**: Every emitted `STObject` has strictly ascending `(type_code, field_code)` field headers (no duplicate or out-of-order fields).
  2. **Signing-Bytes Determinism**: Non-signing fields (`TxnSignature`, `Signers`) are excluded from single-signing bytes; `0x53545800` (`STX\0`) prefix is prepended identically to `xrpl-codec`.
  3. **Bounds-Check-Free Fast Path**: Prove slice accesses safe in AnTT so Rattle's verified O3 backend eliminates redundant bounds checks.

## Phase 2: `XRPAmount` & `IOUAmount` Arithmetic (`amount.rs`)

Matches `crates/xrpl-codec/src/amount.rs`:
- **Representation**:
  - XRP: 64-bit wire encoding (`bit 63 = 0`, `bit 62 = positive`, drops `<= 10^17`).
  - IOU: 64-bit wire encoding (`bit 63 = 1`, `bit 62 = positive`, `bits 61..54 = exponent + 97`, `bits 53..0 = mantissa`) + 160-bit currency + 160-bit issuer.
- **AnTT Proof Obligations**:
  1. **Normalization Invariant**: Every non-zero `IOUAmount` maintains `10^15 <= mantissa <= 10^16 - 1` and `-96 <= exponent <= 80` (zero is canonicalized to `0x8000_0000_0000_0000`).
  2. **Overflow-Free Arithmetic**: `normalize`, `add`, `sub`, `mul`, `div` never overflow intermediate `u128` values and match XRPL's exact rounding/underflow-to-zero semantics.
  3. **Wire Round-Trip**: `decode_amount(encode_amount(a)) == Ok(a)` for all valid `XRPAmount` and normalized `IOUAmount`.

## Verification Harness
- Differential CLI / FFI runner comparing `xrpl-codec-rattle` output byte-for-byte against Rust `xrpl-codec` across all 62 `tools/xrpl-pitwall` golden fixtures and a 100k mainnet tx corpus, plus throughput benchmark (`ns/tx`).
