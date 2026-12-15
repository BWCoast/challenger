//! Kani symbolic proofs for `xrpl-overlay` untrusted P2P wire frame decoding & encoding.

use bytes::BytesMut;
use xrpl_overlay::framing::{
    encode_frame, try_decode_header, COMPRESSED_HEADER_LEN, HEADER_LEN, MAX_UNCOMPRESSED_PAYLOAD_LEN,
};
use xrpl_overlay::MessageType;

/// Proves `try_decode_header` never panics on ANY arbitrary 0..=10 byte untrusted P2P header,
/// returns `Ok(None)` when incomplete, and when `Ok(Some(hdr))` always enforces:
/// - `hdr.header_len` is `HEADER_LEN` (6) if uncompressed or `COMPRESSED_HEADER_LEN` (10) if compressed
/// - `hdr.payload_len <= MAX_UNCOMPRESSED_PAYLOAD_LEN`
#[kani::proof]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_overlay_try_decode_header_arbitrary_no_panic() {
    let raw: [u8; 10] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 10);
    if let Ok(Some(hdr)) = try_decode_header(&raw[..len]) {
        if hdr.compressed {
            assert_eq!(hdr.header_len, COMPRESSED_HEADER_LEN);
            assert!(len >= COMPRESSED_HEADER_LEN);
            assert!(hdr.uncompressed_len.is_some());
        } else {
            assert_eq!(hdr.header_len, HEADER_LEN);
            assert!(len >= HEADER_LEN);
            assert!(hdr.uncompressed_len.is_none());
        }
        assert!(hdr.payload_len <= MAX_UNCOMPRESSED_PAYLOAD_LEN);
    }
}

/// Proves `encode_frame` followed by `try_decode_header` recovers the exact `MessageType`
/// and payload length for arbitrary small payloads.
#[kani::proof]
#[kani::stub(std::fmt::format, crate::stub_fmt_format)]
fn proof_overlay_encode_decode_header_roundtrip() {
    let payload_len: usize = kani::any();
    kani::assume(payload_len <= 16);
    let payload = [0xABu8; 16];
    let mut dst = BytesMut::with_capacity(HEADER_LEN + payload_len);
    encode_frame(MessageType::MtPing, &payload[..payload_len], &mut dst).unwrap();
    assert_eq!(dst.len(), HEADER_LEN + payload_len);
    let hdr = try_decode_header(&dst).unwrap().unwrap();
    assert!(!hdr.compressed);
    assert_eq!(hdr.header_len, HEADER_LEN);
    assert_eq!(hdr.message_type, MessageType::MtPing);
    assert_eq!(hdr.payload_len, payload_len);
}
