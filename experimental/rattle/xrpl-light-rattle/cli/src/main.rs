//! Differential-test driver for `xrpl_light` (Rust dialect; it only parses lines and prints).
//!
//! Each input line is `OP ARG..`, and each gets one output line. The Rust harness in
//! `experimental/rattle/diff-harness` writes the same lines from `crates/xrpl-shamap`,
//! `crates/xrpl-light-core` and `crates/xrpl-crypto`.
//!
//!   D data                       SHA-512-Half of data
//!   H header                     decode a ledger header
//!   V header trusted             decode a header and check it against a trusted hash
//!   P kind root key node..       inclusion proof in rippled's form: nodes from the leaf to the
//!                                root, each a wire blob; kind is S (state) or T (transaction)
//!
//! `P` is where the reference's proof form is turned into the kernel's: the leaf blob
//! `data || key || type` is split, its key and type compared with those asked for, and the inner
//! nodes are put behind 2-byte lengths. That adapter is this file's, and is not verified.

use std::io::{Read, Write};

use xrpl_light::kernel::{LedgerHeader, ProofError, sha512_half_plain};
use xrpl_light::{verify_ledger_header, verify_state_proof, verify_tx_proof};

fn class(e: ProofError) -> &'static [u8] {
    match e {
        ProofError::ZeroRoot => b"ZEROROOT",
        ProofError::EmptyLeaf => b"EMPTYLEAF",
        ProofError::NoInnerNodes => b"NOINNER",
        ProofError::TooDeep => b"DEEP",
        ProofError::MalformedFraming => b"FRAMING",
        ProofError::MalformedInner => b"INNER",
        ProofError::BranchMismatch => b"BRANCH",
        ProofError::RootMismatch => b"ROOT",
        ProofError::BadHeaderLength => b"LEN",
        ProofError::HeaderHashMismatch => b"HASH",
    }
}

fn push_all(out: &mut Vec<u8>, text: &[u8]) {
    out.extend_from_slice(text);
}

fn push_dec(out: &mut Vec<u8>, mut n: u64) {
    let mut digits = [0u8; 20];
    let mut count = 0;
    loop {
        digits[count] = b'0' + (n % 10) as u8;
        count += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    while count > 0 {
        count -= 1;
        out.push(digits[count]);
    }
}

fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    let table = b"0123456789ABCDEF";
    let mut i = 0;
    while i < bytes.len() {
        out.push(table[(bytes[i] >> 4) as usize]);
        out.push(table[(bytes[i] & 15) as usize]);
        i += 1;
    }
    if bytes.len() == 0 {
        out.push(b'-');
    }
}

fn push_err(out: &mut Vec<u8>, e: ProofError) {
    push_all(out, b"ERR ");
    push_all(out, class(e));
}

fn nibble(c: u8) -> u8 {
    if c >= b'0' && c <= b'9' {
        c - b'0'
    } else if c >= b'A' && c <= b'F' {
        c - b'A' + 10
    } else if c >= b'a' && c <= b'f' {
        c - b'a' + 10
    } else {
        0
    }
}

/// `-` stands for the empty string.
fn parse_hex(text: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut i = 0;
    while i + 1 < text.len() {
        bytes.push(nibble(text[i]) * 16 + nibble(text[i + 1]));
        i += 2;
    }
    bytes
}

/// The first 32 bytes of `bytes`, zero-filled.
fn hash_of(bytes: &[u8]) -> [u8; 32] {
    let mut hash = [0u8; 32];
    let mut i = 0;
    while i < 32 && i < bytes.len() {
        hash[i] = bytes[i];
        i += 1;
    }
    hash
}

/// The `index`th space-separated word of `line`, or an empty slice.
fn word(line: &[u8], index: usize) -> &[u8] {
    let mut start = 0;
    let mut seen = 0;
    let mut i = 0;
    while i <= line.len() {
        if i == line.len() || line[i] == b' ' {
            if seen == index {
                return &line[start..i];
            }
            seen += 1;
            start = i + 1;
        }
        i += 1;
    }
    &line[0..0]
}

fn words(line: &[u8]) -> usize {
    let mut count = 1;
    let mut i = 0;
    while i < line.len() {
        if line[i] == b' ' {
            count += 1;
        }
        i += 1;
    }
    count
}

fn push_header(out: &mut Vec<u8>, h: &LedgerHeader) {
    push_all(out, b"OK ");
    push_dec(out, h.ledger_seq as u64);
    out.push(b' ');
    push_dec(out, h.drops);
    out.push(b' ');
    push_hex(out, &h.parent_hash);
    out.push(b' ');
    push_hex(out, &h.tx_hash);
    out.push(b' ');
    push_hex(out, &h.account_hash);
    out.push(b' ');
    push_dec(out, h.parent_close_time as u64);
    out.push(b' ');
    push_dec(out, h.close_time as u64);
    out.push(b' ');
    push_dec(out, h.close_time_resolution as u64);
    out.push(b' ');
    push_dec(out, h.close_flags as u64);
    out.push(b' ');
    push_hex(out, &h.hash);
}

fn proof(line: &[u8], out: &mut Vec<u8>) {
    let state = word(line, 1).len() == 1 && word(line, 1)[0] == b'S';
    let root_bytes = parse_hex(word(line, 2));
    let key_bytes = parse_hex(word(line, 3));
    if root_bytes.len() != 32 || key_bytes.len() != 32 {
        push_all(out, b"ERR ARGS");
        return;
    }
    let root = hash_of(&root_bytes);
    let key = hash_of(&key_bytes);
    let count = words(line);
    if count < 5 {
        push_all(out, b"ERR NOLEAF");
        return;
    }
    // The leaf: data || key || type.
    let leaf_blob = parse_hex(word(line, 4));
    if leaf_blob.len() < 33 {
        push_all(out, b"ERR LEAFBLOB");
        return;
    }
    let data_len = leaf_blob.len() - 33;
    let wanted_type: u8 = if state { 1 } else { 4 };
    if leaf_blob[leaf_blob.len() - 1] != wanted_type {
        push_all(out, b"ERR LEAFTYPE");
        return;
    }
    let mut i = 0;
    while i < 32 {
        if leaf_blob[data_len + i] != key[i] {
            push_all(out, b"ERR LEAFKEY");
            return;
        }
        i += 1;
    }
    // The inner nodes, each behind its length.
    let mut nodes = Vec::new();
    let mut index = 5;
    while index < count {
        let node = parse_hex(word(line, index));
        if node.len() > 65535 {
            push_all(out, b"ERR NODELEN");
            return;
        }
        nodes.push((node.len() / 256) as u8);
        nodes.push((node.len() % 256) as u8);
        nodes.extend_from_slice(&node);
        index += 1;
    }
    let leaf = &leaf_blob[..data_len];
    let result = if state {
        verify_state_proof(&root, &key, leaf, &nodes)
    } else {
        verify_tx_proof(&root, &key, leaf, &nodes)
    };
    match result {
        Ok(depth) => {
            push_all(out, b"OK ");
            push_dec(out, depth as u64);
        }
        Err(e) => push_err(out, e),
    }
}

fn answer(line: &[u8], out: &mut Vec<u8>) {
    let op = word(line, 0);
    if op.len() != 1 {
        push_all(out, b"ERR OP");
    } else if op[0] == b'D' {
        let data = parse_hex(word(line, 1));
        push_hex(out, &sha512_half_plain(&data));
    } else if op[0] == b'H' {
        let bytes = parse_hex(word(line, 1));
        // Any hash but the right one refuses with HASH, so decode by asking twice.
        match xrpl_light::kernel::decode_ledger_header(&bytes) {
            Ok(h) => match verify_ledger_header(&bytes, &h.hash) {
                Ok(checked) => push_header(out, &checked),
                Err(e) => push_err(out, e),
            },
            Err(e) => push_err(out, e),
        }
    } else if op[0] == b'V' {
        let bytes = parse_hex(word(line, 1));
        let trusted = hash_of(&parse_hex(word(line, 2)));
        match verify_ledger_header(&bytes, &trusted) {
            Ok(_) => push_all(out, b"OK"),
            Err(e) => push_err(out, e),
        }
    } else if op[0] == b'P' {
        proof(line, out);
    } else {
        push_all(out, b"ERR OP");
    }
    out.push(b'\n');
}

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'\n' {
            if i > start {
                answer(&input[start..i], &mut out);
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < input.len() {
        answer(&input[start..], &mut out);
    }
    std::io::stdout().write_all(&out).unwrap();
}
