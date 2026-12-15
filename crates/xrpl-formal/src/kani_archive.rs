//! Kani symbolic proofs for `challenger-archive` (`CHALPACK` footer/slot bounds & `CHALBLOOM` safety).

use challenger_archive::binary::decode_binary_ledger;
use challenger_archive::blooms::{BLOOM_BYTES, BLOOM_MASK};
use challenger_archive::pack::{decode_footer, read_ledger_from_pack_with_dict};

/// Proves `decode_footer` never panics or overflows on ANY arbitrary 0..=32 byte buffer
/// (including adversarial `CHALPACK` magic + `u32::MAX` slot count).
#[kani::proof]
#[kani::unwind(9)]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_archive_decode_footer_arbitrary_no_panic() {
    let mut raw: [u8; 32] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 32);
    // Also exercise the magic-matching branch symbolically
    let force_magic: bool = kani::any();
    if force_magic && len >= 20 {
        let start = len - 20;
        raw[start..start + 8].copy_from_slice(b"CHALPACK");
    }
    if let Ok(footer) = decode_footer(&raw[..len]) {
        assert_eq!(footer.slots.len(), footer.count as usize);
        assert!(len >= 20 + (footer.count as usize) * 12);
    }
}

/// Proves `read_ledger_from_pack_with_dict` never panics or integer-overflows on ANY
/// adversarial 32-byte `CHALPACK` (v3, 1 slot) with arbitrary `base_seq`, `offset`, `len`, and `seq`.
/// Using `version = 3` (`PACK_VERSION_ZSTD_DICT`) with `dict = None` exercises 100% of footer decode,
/// `seq - base_seq`, `offset + len`, and slice bounds checks without invoking C FFI `zstd`.
#[kani::proof]
#[kani::unwind(9)]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_archive_read_ledger_corrupt_slot_no_panic() {
    let mut raw = [0u8; 32]; // 12-byte DirSlot + 20-byte trailer
    let offset: u64 = kani::any();
    let slot_len: u32 = kani::any();
    let base_seq: u32 = kani::any();
    let seq: u32 = kani::any();

    raw[0..8].copy_from_slice(&offset.to_le_bytes());
    raw[8..12].copy_from_slice(&slot_len.to_le_bytes());
    raw[12..20].copy_from_slice(b"CHALPACK");
    raw[20..24].copy_from_slice(&3u32.to_le_bytes()); // PACK_VERSION_ZSTD_DICT
    raw[24..28].copy_from_slice(&base_seq.to_le_bytes());
    raw[28..32].copy_from_slice(&1u32.to_le_bytes()); // count = 1

    // Must return Ok(None) or Err(...) cleanly — NEVER panic on overflow or OOB slice!
    let _ = read_ledger_from_pack_with_dict(&raw, seq, None);
}

/// Proves `decode_binary_ledger` never panics, overflows, or attempts an unbounded allocation
/// on ANY arbitrary 0..=24 byte buffer (including crafted `tx_count = u32::MAX`, `RESEXHAUST-002`).
#[kani::proof]
#[kani::unwind(6)]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_archive_decode_binary_ledger_no_panic_no_oom() {
    let raw: [u8; 24] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 24);
    if let Ok(bl) = decode_binary_ledger(&raw[..len]) {
        assert!(bl.txs.len() <= len / 8);
    }
}

/// Proves `BLOOM_MASK` guarantees any masked 32-bit hash maps strictly inside `0..BLOOM_BYTES` bytes.
#[kani::proof]
fn proof_archive_bloom_index_in_bounds() {
    let w: u32 = kani::any();
    let h = w & BLOOM_MASK;
    let byte_idx = (h >> 3) as usize;
    let bit_idx = h & 7;
    assert!(byte_idx < BLOOM_BYTES);
    assert!(bit_idx < 8);
}
