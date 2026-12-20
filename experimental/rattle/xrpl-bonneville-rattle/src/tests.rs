//! Run-time tests (Rust dialect: arithmetic and indices are checked at run time, so no proofs here).
//! CRC-32C vectors are those of RFC 3720 B.4; the rest pin the behaviour that `specs/` describes.

use crate::Frame;
use crate::checkpoint::{apply_checkpoint, recover, replay};
use crate::retention::{is_prunable, is_prunable_all, prune_cutoff};
use crate::wal::{
    crc32c, decode_frame, decode_header, encode_frame, encode_header, get_u32_le, put_u32_le, scan,
};

/// `encode_frame`, for bodies within the limit.
fn framed(body: &[u8]) -> Vec<u8> {
    match encode_frame(body) {
        Some(frame) => frame,
        None => panic!(),
    }
}

/// `get_u32_le`, with its bound checked at run time.
fn word(bytes: &[u8], pos: usize) -> u32 {
    if pos > bytes.len() || bytes.len() - pos < 4 {
        panic!();
    }
    get_u32_le(bytes, pos)
}

/// 0 = Truncated, 1 = Corrupt, 2 + len = Valid(len).
fn code(f: Frame) -> usize {
    match f {
        Frame::Truncated => 0,
        Frame::Corrupt => 1,
        Frame::Valid(len) => 2 + len,
    }
}

fn bytes(n: usize, seed: u8) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    let mut x = seed;
    while i < n {
        out.push(x);
        x = x.wrapping_mul(31).wrapping_add(7);
        i += 1;
    }
    out
}

fn append(out: &mut Vec<u8>, more: &[u8]) {
    let mut i = 0;
    while i < more.len() {
        out.push(more[i]);
        i += 1;
    }
}

fn prefix(all: &[u8], n: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < n {
        out.push(all[i]);
        i += 1;
    }
    out
}

#[test]
fn crc32c_known_vectors() {
    assert!(crc32c(b"") == 0);
    assert!(crc32c(b"123456789") == 0xE3069283);
    let mut zeros: Vec<u8> = Vec::new();
    let mut ones: Vec<u8> = Vec::new();
    let mut up: Vec<u8> = Vec::new();
    let mut i: u8 = 0;
    while i < 32 {
        zeros.push(0);
        ones.push(0xFF);
        up.push(i);
        i += 1;
    }
    assert!(crc32c(&zeros) == 0x8A9136AA);
    assert!(crc32c(&ones) == 0x62A8AB43);
    assert!(crc32c(&up) == 0x46DD794E);
}

#[test]
fn u32_le_round_trip() {
    let mut out: Vec<u8> = Vec::new();
    put_u32_le(&mut out, 0x12345678);
    put_u32_le(&mut out, 0);
    put_u32_le(&mut out, 0xFFFFFFFF);
    assert!(out.len() == 12);
    assert!(out[0] == 0x78 && out[1] == 0x56 && out[2] == 0x34 && out[3] == 0x12);
    assert!(word(&out, 0) == 0x12345678);
    assert!(word(&out, 4) == 0);
    assert!(word(&out, 8) == 0xFFFFFFFF);
}

#[test]
fn header_round_trip_and_rejects() {
    let mut out: Vec<u8> = Vec::new();
    encode_header(&mut out, 122);
    assert!(out.len() == 8);
    assert!(out[0] == b'X' && out[1] == b'F' && out[2] == b'J' && out[3] == b'E');
    assert!(decode_header(&out, 0) == Some(122));
    // Cut short, past the end, or wrong magic.
    assert!(decode_header(&prefix(&out, 7), 0) == None);
    assert!(decode_header(&out, 1) == None);
    assert!(decode_header(&out, 9) == None);
    assert!(decode_header(&out, usize::MAX) == None);
    let mut k = 0;
    while k < 4 {
        let mut bad = prefix(&out, 8);
        bad[k] ^= 0x20;
        assert!(decode_header(&bad, 0) == None);
        k += 1;
    }
}

#[test]
fn frame_layout() {
    let frame = framed(b"abc");
    assert!(frame.len() == 15);
    assert!(frame[0] == 0x58 && frame[1] == 0x46 && frame[2] == 0x4A && frame[3] == 0x45);
    assert!(word(&frame, 4) == 3);
    assert!(frame[8] == b'a' && frame[9] == b'b' && frame[10] == b'c');
    assert!(word(&frame, 11) == crc32c(b"abc"));
    let empty = framed(b"");
    assert!(empty.len() == 12);
    assert!(code(decode_frame(&empty, 0)) == 2);
}

#[test]
fn frame_round_trip_every_small_length() {
    let mut n = 0;
    while n < 200 {
        let body = bytes(n, n as u8);
        let frame = framed(&body);
        assert!(frame.len() == n + 12);
        assert!(code(decode_frame(&frame, 0)) == 2 + n);
        let mut i = 0;
        while i < n {
            assert!(frame[8 + i] == body[i]);
            i += 1;
        }
        n += 1;
    }
}

#[test]
fn every_crash_truncation_is_truncated() {
    let body = bytes(122, 9);
    let frame = framed(&body);
    let mut n = 0;
    while n < frame.len() {
        assert!(code(decode_frame(&prefix(&frame, n), 0)) == 0);
        n += 1;
    }
    assert!(code(decode_frame(&frame, 0)) == 2 + 122);
}

#[test]
fn offsets_past_the_end_are_truncated() {
    let frame = framed(b"xyz");
    assert!(code(decode_frame(&frame, frame.len())) == 0);
    assert!(code(decode_frame(&frame, frame.len() + 1)) == 0);
    assert!(code(decode_frame(&frame, usize::MAX)) == 0);
    assert!(code(decode_frame(b"", 0)) == 0);
}

#[test]
fn every_single_bit_flip_is_rejected() {
    let body = bytes(40, 3);
    let frame = framed(&body);
    let mut i = 0;
    while i < frame.len() {
        let mut bit = 0;
        while bit < 8 {
            let mut bad = prefix(&frame, frame.len());
            bad[i] ^= 1 << bit;
            let got = code(decode_frame(&bad, 0));
            assert!(got == 0 || got == 1);
            bit += 1;
        }
        i += 1;
    }
}

#[test]
fn oversized_length_is_corrupt_not_truncated() {
    let mut bad: Vec<u8> = Vec::new();
    encode_header(&mut bad, 0x80000001);
    put_u32_le(&mut bad, 0);
    assert!(code(decode_frame(&bad, 0)) == 1);
    // Exactly the limit is a plausible length, so a short file is a torn tail.
    let mut torn: Vec<u8> = Vec::new();
    encode_header(&mut torn, 0x80000000);
    put_u32_le(&mut torn, 0);
    assert!(code(decode_frame(&torn, 0)) == 0);
}

#[test]
fn scan_stops_at_torn_or_corrupt_tail() {
    let a = framed(&bytes(122, 1));
    let b = framed(&bytes(0, 2));
    let c = framed(&bytes(77, 3));
    let mut log: Vec<u8> = Vec::new();
    assert!(scan(&log) == (0, 0));
    append(&mut log, &a);
    append(&mut log, &b);
    append(&mut log, &c);
    let whole = a.len() + b.len() + c.len();
    assert!(scan(&log) == (3, whole));
    assert!(code(decode_frame(&log, a.len())) == 2);
    assert!(code(decode_frame(&log, a.len() + b.len())) == 2 + 77);
    // Torn tail: each strict prefix of the last frame leaves two frames.
    let mut cut = a.len() + b.len();
    while cut < whole {
        assert!(scan(&prefix(&log, cut)) == (2, a.len() + b.len()));
        cut += 1;
    }
    // A corrupt middle frame hides everything after it.
    let mut bad = prefix(&log, whole);
    bad[a.len() + 8] ^= 1;
    assert!(scan(&bad) == (1, a.len()));
    // Garbage after the last frame is ignored.
    append(&mut log, b"XFJ");
    assert!(scan(&log) == (3, whole));
}

#[test]
fn prune_cutoff_saturates_and_is_monotonic() {
    assert!(prune_cutoff(0, 0) == 0);
    assert!(prune_cutoff(100, 256) == 0);
    assert!(prune_cutoff(256, 256) == 0);
    assert!(prune_cutoff(257, 256) == 1);
    assert!(prune_cutoff(4_294_967_295, 0) == 4_294_967_295);
    assert!(prune_cutoff(4_294_967_295, 4_294_967_295) == 0);
    let mut v = 0;
    while v < 600 {
        assert!(prune_cutoff(v, 256) <= prune_cutoff(v + 1, 256));
        assert!(prune_cutoff(v, 256) <= v);
        v += 1;
    }
}

#[test]
fn window_and_pin_are_never_prunable() {
    let mut v = 0;
    while v < 40 {
        let mut r = 0;
        while r < 12 {
            let mut s = 0;
            while s < 45 {
                let mut p = 0;
                while p < 45 {
                    let got = is_prunable(s, v, r, p);
                    let want = s + r < v && s != p;
                    assert!(got == want);
                    if s >= prune_cutoff(v, r) || s == p || s == v {
                        assert!(!got);
                    }
                    p += 9;
                }
                s += 1;
            }
            r += 1;
        }
        v += 1;
    }
}

#[test]
fn many_pins() {
    let pins: [u32; 3] = [0, 7, 3];
    assert!(is_prunable_all(5, 100, 10, &pins));
    assert!(!is_prunable_all(7, 100, 10, &pins));
    assert!(!is_prunable_all(3, 100, 10, &pins));
    assert!(!is_prunable_all(0, 100, 10, &pins));
    assert!(is_prunable_all(89, 100, 10, &pins));
    assert!(!is_prunable_all(90, 100, 10, &pins));
    assert!(!is_prunable_all(100, 100, 10, &pins));
    let none: [u32; 0] = [];
    assert!(is_prunable_all(0, 100, 10, &none));
    assert!(!is_prunable_all(5, 10, 10, &none));
}

#[test]
fn apply_checkpoint_is_max() {
    assert!(apply_checkpoint(0, 0) == 0);
    assert!(apply_checkpoint(5, 9) == 9);
    assert!(apply_checkpoint(9, 5) == 9);
    assert!(apply_checkpoint(apply_checkpoint(5, 9), 9) == 9);
    assert!(apply_checkpoint(4_294_967_295, 1) == 4_294_967_295);
}

#[test]
fn replay_chains_skips_and_stops() {
    let journal: [(u32, u32); 5] = [(1, 2), (2, 3), (3, 4), (4, 6), (6, 7)];
    assert!(replay(1, &journal) == 7);
    // A checkpoint in the middle: the covered entries are skipped.
    assert!(replay(3, &journal) == 7);
    assert!(replay(7, &journal) == 7);
    assert!(replay(9, &journal) == 9);
    // 5 is not a link of this chain: the first entry above it is a gap.
    assert!(replay(5, &journal) == 5);
    assert!(replay(0, &journal) == 0);
    let gap: [(u32, u32); 4] = [(1, 2), (2, 3), (4, 5), (3, 4)];
    assert!(replay(1, &gap) == 3);
    let none: [(u32, u32); 0] = [];
    assert!(replay(42, &none) == 42);
}

#[test]
fn replay_is_idempotent_and_resumable() {
    let journal: [(u32, u32); 7] = [(1, 2), (2, 3), (9, 1), (3, 4), (4, 6), (5, 9), (6, 7)];
    let mut d = 0;
    while d < 12 {
        let once = replay(d, &journal);
        assert!(once >= d);
        assert!(replay(once, &journal) == once);
        let mut cut = 0;
        while cut <= 7 {
            let partial = replay(d, &journal[..cut]);
            assert!(partial >= d);
            assert!(replay(partial, &journal) == once);
            cut += 1;
        }
        let mut c = 0;
        while c < 12 {
            let r = recover(d, c, &journal);
            assert!(r >= d && r >= c);
            assert!(recover(r, c, &journal) == r);
            c += 1;
        }
        d += 1;
    }
}
