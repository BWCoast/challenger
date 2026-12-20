//! Differential test: the verified kernel (`xrpl-base58-rattle`, the rustc build of the files that
//! Rattle proves) against `crates/xrpl-crypto/src/base58.rs` and, for raw bytes, the `bs58` crate.
//!
//! `xrpl-crypto` works on tokens (a version byte, a payload, a double-SHA-256 checksum), and the
//! kernel on the raw bytes, so this harness adds and checks the checksum itself. Every random
//! choice comes from a fixed-seed generator: a run is reproducible.

use sha2::{Digest, Sha256};
use xrpl_base58_rattle::base58::Base58;
use xrpl_base58_rattle::Base58Spec;
use xrpl_crypto::{decode_base58_token, encode_base58_token, TokenType};

const TYPES: [TokenType; 6] = [
    TokenType::AccountId,
    TokenType::NodePublic,
    TokenType::NodePrivate,
    TokenType::FamilySeed,
    TokenType::AccountSecret,
    TokenType::AccountPublic,
];

const ALPHABET: &[u8; 58] = b"rpshnaf39wBUDNEGHJKLM4PQRST7VWXYZ2bcdeCg65jkm8oFqi1tuvAxyz";

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Random bytes, often with a run of leading zeros and sometimes all ones.
    fn bytes(&mut self, out: &mut [u8]) {
        for b in out.iter_mut() {
            *b = self.next() as u8;
        }
        match self.below(8) {
            0 | 1 | 2 => {
                let zeros = self.below(out.len() + 1);
                out[..zeros].fill(0);
            }
            3 => out.fill(0xFF),
            _ => {}
        }
    }
}

fn checksum(data: &[u8]) -> [u8; 4] {
    let twice = Sha256::digest(Sha256::digest(data));
    [twice[0], twice[1], twice[2], twice[3]]
}

/// Version byte, payload and checksum: the bytes that `encode_base58_token` encodes.
fn raw_token<const N: usize>(version: u8, payload: &[u8]) -> [u8; N] {
    assert_eq!(payload.len() + 5, N);
    let mut raw = [0u8; N];
    raw[0] = version;
    raw[1..N - 4].copy_from_slice(payload);
    let sum = checksum(&raw[..N - 4]);
    raw[N - 4..].copy_from_slice(&sum);
    raw
}

fn kernel_encode<const N: usize>(raw: &[u8; N]) -> Vec<u8> {
    match N {
        25 => {
            let mut out = [0u8; 35];
            let n = Base58::encode_address(raw.as_slice().try_into().unwrap(), &mut out);
            out[..n].to_vec()
        }
        23 => {
            let mut out = [0u8; 32];
            let n = Base58::encode_seed(raw.as_slice().try_into().unwrap(), &mut out);
            out[..n].to_vec()
        }
        _ => unreachable!(),
    }
}

fn kernel_decode<const N: usize>(text: &[u8]) -> Option<[u8; N]> {
    match N {
        25 => Base58::decode_address(text).map(|b| b.as_slice().try_into().unwrap()),
        23 => Base58::decode_seed(text).map(|b| b.as_slice().try_into().unwrap()),
        _ => unreachable!(),
    }
}

/// What `bs58` makes of a text, if it is exactly `N` bytes.
fn bs58_decode<const N: usize>(text: &[u8]) -> Option<[u8; N]> {
    let bytes = bs58::decode(text).with_alphabet(bs58::Alphabet::RIPPLE).into_vec().ok()?;
    bytes.as_slice().try_into().ok()
}

/// A text near `text`: a changed, added or dropped character, or something unrelated.
fn mutate(rng: &mut Rng, text: &[u8]) -> Vec<u8> {
    let mut out = text.to_vec();
    let any = |rng: &mut Rng| -> u8 {
        if rng.below(6) == 0 { rng.next() as u8 } else { ALPHABET[rng.below(58)] }
    };
    for _ in 0..1 + rng.below(3) {
        match rng.below(6) {
            0 | 1 if !out.is_empty() => {
                let at = rng.below(out.len());
                out[at] = any(rng);
            }
            2 => {
                let at = rng.below(out.len() + 1);
                out.insert(at, any(rng));
            }
            3 if !out.is_empty() => {
                let at = rng.below(out.len());
                out.remove(at);
            }
            4 => out.insert(0, b'r'),
            _ => {
                let len = rng.below(41);
                out = (0..len).map(|_| any(rng)).collect();
            }
        }
    }
    out
}

#[derive(Default)]
struct Counts {
    tokens: u64,
    raw: u64,
    texts: u64,
    texts_accepted: u64,
    token_texts_accepted: u64,
}

/// Tokens of `N` raw bytes: the kernel and `xrpl-crypto` agree in both directions.
fn tokens<const N: usize>(rng: &mut Rng, rounds: u64, counts: &mut Counts) {
    let mut payload = vec![0u8; N - 5];
    for _ in 0..rounds {
        let kind = TYPES[rng.below(TYPES.len())];
        rng.bytes(&mut payload);
        let raw: [u8; N] = raw_token(kind.as_u8(), &payload);
        let reference = encode_base58_token(kind, &payload).expect("reference encodes");
        let ours = kernel_encode(&raw);
        assert_eq!(ours, reference.as_bytes(), "encode differs for {raw:02x?}");
        assert_eq!(kernel_decode::<N>(reference.as_bytes()), Some(raw), "kernel rejects {reference}");
        let back = decode_base58_token(std::str::from_utf8(&ours).unwrap(), kind).expect("reference decodes");
        assert_eq!(back, payload, "reference decodes {reference} differently");
        counts.tokens += 1;
    }
}

/// Raw bytes with no checksum: the kernel and `bs58` agree in both directions.
fn raw<const N: usize>(rng: &mut Rng, rounds: u64, counts: &mut Counts) {
    let mut bytes = [0u8; N];
    for _ in 0..rounds {
        rng.bytes(&mut bytes);
        let reference = bs58::encode(bytes).with_alphabet(bs58::Alphabet::RIPPLE).into_string();
        let ours = kernel_encode(&bytes);
        assert_eq!(ours, reference.as_bytes(), "encode differs for {bytes:02x?}");
        assert_eq!(kernel_decode::<N>(&ours), Some(bytes));
        counts.raw += 1;
    }
}

/// Texts that are mostly not valid: the kernel accepts exactly what the others accept.
fn texts<const N: usize>(rng: &mut Rng, rounds: u64, counts: &mut Counts) {
    let mut payload = vec![0u8; N - 5];
    for _ in 0..rounds {
        let kind = TYPES[rng.below(TYPES.len())];
        rng.bytes(&mut payload);
        let good = encode_base58_token(kind, &payload).expect("reference encodes");
        let text = mutate(rng, good.as_bytes());
        let ours = kernel_decode::<N>(&text);
        // Against `bs58`: the same bytes, or both refuse.
        assert_eq!(ours, bs58_decode::<N>(&text), "decode differs for {:?}", String::from_utf8_lossy(&text));
        // What the kernel accepts, it encodes back to the same text.
        if let Some(bytes) = ours {
            assert_eq!(kernel_encode(&bytes), text);
            counts.texts_accepted += 1;
        }
        // Against `xrpl-crypto`, which also wants a checksum and the token's version byte.
        if let Ok(utf8) = std::str::from_utf8(&text) {
            for kind in TYPES {
                let reference = decode_base58_token(utf8, kind);
                let expected = ours.filter(|raw| {
                    raw[0] == kind.as_u8() && checksum(&raw[..N - 4]) == raw[N - 4..]
                });
                match (&reference, expected) {
                    (Ok(payload), Some(raw)) => {
                        assert_eq!(payload.as_slice(), &raw[1..N - 4]);
                        counts.token_texts_accepted += 1;
                    }
                    // The reference takes tokens of any length; only `N` bytes are the kernel's.
                    (Ok(payload), None) => assert_ne!(payload.len() + 5, N, "kernel rejects {utf8}"),
                    (Err(_), Some(raw)) => panic!("reference rejects {utf8}, kernel gives {raw:02x?}"),
                    (Err(_), None) => {}
                }
            }
        }
        counts.texts += 1;
    }
}

fn main() {
    let rounds: u64 = std::env::args().nth(1).map_or(200_000, |arg| arg.parse().expect("a number of rounds"));
    let mut rng = Rng(0x5852_504C_4235_3800);
    let mut counts = Counts::default();
    tokens::<25>(&mut rng, rounds, &mut counts);
    tokens::<23>(&mut rng, rounds, &mut counts);
    raw::<25>(&mut rng, rounds, &mut counts);
    raw::<23>(&mut rng, rounds, &mut counts);
    texts::<25>(&mut rng, rounds, &mut counts);
    texts::<23>(&mut rng, rounds, &mut counts);
    println!(
        "ok: {} tokens against xrpl-crypto, {} raw byte strings against bs58, {} mutated texts against both \
         ({} accepted as raw bytes, {} as tokens)",
        counts.tokens, counts.raw, counts.texts, counts.texts_accepted, counts.token_texts_accepted
    );
}
