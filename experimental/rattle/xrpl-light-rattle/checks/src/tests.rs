//! Run-time tests of the kernel. The same file is run by Rattle (`bazel test`) and by `cargo test`.

use xrpl_light::kernel::{
    LedgerHeader, PREFIX_INNER_NODE, PREFIX_LEAF_NODE, PREFIX_TX_NODE, ProofError, decode_ledger_header,
    select_branch, sha512_half, sha512_half_plain, verify_ledger_header, verify_state_proof, verify_tx_proof,
};

fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

// FIPS 180-4 / NIST CAVP vectors for SHA-512, first 32 bytes.
const SHA_EMPTY: [u8; 32] = [
    0xcf, 0x83, 0xe1, 0x35, 0x7e, 0xef, 0xb8, 0xbd, 0xf1, 0x54, 0x28, 0x50, 0xd6, 0x6d, 0x80, 0x07, 0xd6, 0x20, 0xe4,
    0x05, 0x0b, 0x57, 0x15, 0xdc, 0x83, 0xf4, 0xa9, 0x21, 0xd3, 0x6c, 0xe9, 0xce,
];
const SHA_ABC: [u8; 32] = [
    0xdd, 0xaf, 0x35, 0xa1, 0x93, 0x61, 0x7a, 0xba, 0xcc, 0x41, 0x73, 0x49, 0xae, 0x20, 0x41, 0x31, 0x12, 0xe6, 0xfa,
    0x4e, 0x89, 0xa9, 0x7e, 0xa2, 0x0a, 0x9e, 0xee, 0xe6, 0x4b, 0x55, 0xd3, 0x9a,
];
const SHA_TWO_BLOCKS: [u8; 32] = [
    0x8e, 0x95, 0x9b, 0x75, 0xda, 0xe3, 0x13, 0xda, 0x8c, 0xf4, 0xf7, 0x28, 0x14, 0xfc, 0x14, 0x3f, 0x8f, 0x77, 0x79,
    0xc6, 0xeb, 0x9f, 0x7f, 0xa1, 0x72, 0x99, 0xae, 0xad, 0xb6, 0x88, 0x90, 0x18,
];
const SHA_MILLION_A: [u8; 32] = [
    0xe7, 0x18, 0x48, 0x3d, 0x0c, 0xe7, 0x69, 0x64, 0x4e, 0x2e, 0x42, 0xc7, 0xbc, 0x15, 0xb4, 0x63, 0x8e, 0x1f, 0x98,
    0xb1, 0x3b, 0x20, 0x44, 0x28, 0x56, 0x32, 0xa8, 0x03, 0xaf, 0xa9, 0x73, 0xeb,
];

#[test]
fn sha512_known_answers() {
    assert!(same(&sha512_half_plain(&[]), &SHA_EMPTY));
    assert!(same(&sha512_half_plain(b"abc"), &SHA_ABC));
    let long = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
    assert!(same(&sha512_half_plain(long), &SHA_TWO_BLOCKS));
    let mut million = Vec::new();
    let mut i = 0;
    while i < 1_000_000 {
        million.push(b'a');
        i += 1;
    }
    assert!(same(&sha512_half_plain(&million), &SHA_MILLION_A));
}

#[test]
fn sha512_prefix_and_split_agree_with_plain() {
    // prefix || first || second, hashed in three parts, is the hash of the concatenation.
    let mut whole = Vec::new();
    whole.extend_from_slice(&PREFIX_LEAF_NODE);
    let mut first = Vec::new();
    let mut i = 0;
    while i < 300 {
        first.push((i % 251) as u8);
        whole.push((i % 251) as u8);
        i += 1;
    }
    let second = [7u8; 32];
    whole.extend_from_slice(&second);
    assert!(same(&sha512_half(&PREFIX_LEAF_NODE, &first, &second), &sha512_half_plain(&whole)));
}

#[test]
fn branch_selection() {
    let mut key = [0u8; 32];
    key[0] = 0xAB;
    key[31] = 0xCD;
    assert!(select_branch(0, &key) == 0xA);
    assert!(select_branch(1, &key) == 0xB);
    assert!(select_branch(62, &key) == 0xC);
    assert!(select_branch(63, &key) == 0xD);
}

/// Appends a node to `out` behind its 2-byte length.
fn frame(out: &mut Vec<u8>, node: &[u8]) {
    out.push((node.len() / 256) as u8);
    out.push((node.len() % 256) as u8);
    out.extend_from_slice(node);
}

/// A full inner node whose only child is `child`, in `branch`. Returns the wire blob and its hash.
fn full_node(branch: usize, child: &[u8; 32], sibling: Option<(usize, [u8; 32])>) -> (Vec<u8>, [u8; 32]) {
    let mut children = [0u8; 512];
    let mut i = 0;
    while i < 32 {
        children[branch * 32 + i] = child[i];
        i += 1;
    }
    match sibling {
        Some((at, hash)) => {
            let mut j = 0;
            while j < 32 {
                children[at * 32 + j] = hash[j];
                j += 1;
            }
        }
        None => {}
    }
    let hash = sha512_half(&PREFIX_INNER_NODE, &children, &[]);
    let mut wire = Vec::new();
    wire.extend_from_slice(&children);
    wire.push(2);
    (wire, hash)
}

/// The same node in compressed wire form (one entry).
fn compressed_node(branch: usize, child: &[u8; 32]) -> Vec<u8> {
    let mut wire = Vec::new();
    wire.extend_from_slice(child);
    wire.push(branch as u8);
    wire.push(3);
    wire
}

struct Sample {
    root: [u8; 32],
    key: [u8; 32],
    leaf: Vec<u8>,
    nodes: Vec<u8>,
}

/// A leaf three inner nodes below the root. `compress` puts the lowest node in compressed form.
fn sample(prefix: &[u8; 4], compress: bool) -> Sample {
    let mut key = [0u8; 32];
    key[0] = 0x3C;
    key[1] = 0x90;
    let mut leaf = Vec::new();
    leaf.extend_from_slice(b"an account root, or a transaction with its metadata");
    let leaf_hash = sha512_half(prefix, &leaf, &key);
    // depth 2 (nibble 9), depth 1 (nibble C), depth 0 (nibble 3)
    let (low_wire, low_hash) = full_node(9, &leaf_hash, None);
    let (mid_wire, mid_hash) = full_node(0xC, &low_hash, Some((1, [0x11; 32])));
    let (top_wire, root) = full_node(3, &mid_hash, Some((0xF, [0x22; 32])));
    let mut nodes = Vec::new();
    if compress {
        frame(&mut nodes, &compressed_node(9, &leaf_hash));
    } else {
        frame(&mut nodes, &low_wire);
    }
    frame(&mut nodes, &mid_wire);
    frame(&mut nodes, &top_wire);
    Sample { root, key, leaf, nodes }
}

#[test]
fn state_proof_accepts_full_and_compressed() {
    let s = sample(&PREFIX_LEAF_NODE, false);
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &s.nodes) == Ok(3));
    let c = sample(&PREFIX_LEAF_NODE, true);
    assert!(same(&c.root, &s.root));
    assert!(verify_state_proof(&c.root, &c.key, &c.leaf, &c.nodes) == Ok(3));
}

#[test]
fn tx_proof_accepts_and_trees_are_domain_separated() {
    let s = sample(&PREFIX_TX_NODE, true);
    assert!(verify_tx_proof(&s.root, &s.key, &s.leaf, &s.nodes) == Ok(3));
    // A transaction proof is not a state proof, and the other way round.
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &s.nodes) == Err(ProofError::BranchMismatch));
    let t = sample(&PREFIX_LEAF_NODE, true);
    assert!(verify_tx_proof(&t.root, &t.key, &t.leaf, &t.nodes) == Err(ProofError::BranchMismatch));
}

#[test]
fn proof_refusals() {
    let s = sample(&PREFIX_LEAF_NODE, false);
    assert!(verify_state_proof(&[0u8; 32], &s.key, &s.leaf, &s.nodes) == Err(ProofError::ZeroRoot));
    assert!(verify_state_proof(&s.root, &s.key, &[], &s.nodes) == Err(ProofError::EmptyLeaf));
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &[]) == Err(ProofError::NoInnerNodes));

    let mut root = s.root;
    root[5] ^= 1;
    assert!(verify_state_proof(&root, &s.key, &s.leaf, &s.nodes) == Err(ProofError::RootMismatch));

    let mut leaf = s.leaf.clone();
    leaf[0] ^= 1;
    assert!(verify_state_proof(&s.root, &s.key, &leaf, &s.nodes) == Err(ProofError::BranchMismatch));

    // Another key: the leaf hash changes, and so may the branch.
    let mut key = s.key;
    key[1] = 0xA0;
    assert!(verify_state_proof(&s.root, &key, &s.leaf, &s.nodes) == Err(ProofError::BranchMismatch));
    let mut far = s.key;
    far[31] ^= 1;
    assert!(verify_state_proof(&s.root, &far, &s.leaf, &s.nodes) == Err(ProofError::BranchMismatch));

    // One byte short, one byte long, and every single-byte change of the proof.
    let n = s.nodes.len();
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &s.nodes[..n - 1]) == Err(ProofError::MalformedFraming));
    let mut long = s.nodes.clone();
    long.push(0);
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &long) == Err(ProofError::MalformedFraming));
    let mut i = 0;
    while i < n {
        let mut bad = s.nodes.clone();
        bad[i] ^= 0x40;
        assert!(matches!(verify_state_proof(&s.root, &s.key, &s.leaf, &bad), Err(_)));
        i += 1;
    }

    // Dropping the lowest node leaves a sound chain for another leaf, not for this one.
    let low = 2 + 513;
    assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &s.nodes[low..]) == Err(ProofError::BranchMismatch));
}

#[test]
fn malformed_inner_nodes() {
    let s = sample(&PREFIX_LEAF_NODE, true);
    let leaf_hash = sha512_half(&PREFIX_LEAF_NODE, &s.leaf, &s.key);
    let rest = &s.nodes[2 + 34..];

    // A compressed node with a branch of 16, with descending branches, and with a zero hash.
    let mut cases: Vec<Vec<u8>> = Vec::new();
    let mut high = Vec::new();
    high.extend_from_slice(&leaf_hash);
    high.push(16);
    high.push(3);
    cases.push(high);
    let mut descending = Vec::new();
    descending.extend_from_slice(&leaf_hash);
    descending.push(9);
    descending.extend_from_slice(&[0x55; 32]);
    descending.push(9);
    descending.push(3);
    cases.push(descending);
    let mut zero = Vec::new();
    zero.extend_from_slice(&[0u8; 32]);
    zero.push(2);
    zero.extend_from_slice(&leaf_hash);
    zero.push(9);
    zero.push(3);
    cases.push(zero);
    // No entry at all, a leaf type, and an all-zero full node.
    cases.push(vec![3]);
    let mut leaf_type = Vec::new();
    leaf_type.extend_from_slice(&leaf_hash);
    leaf_type.push(9);
    leaf_type.push(1);
    cases.push(leaf_type);
    let mut empty_full = vec![0u8; 512];
    empty_full.push(2);
    cases.push(empty_full);
    cases.push(Vec::new());

    let mut i = 0;
    while i < cases.len() {
        let mut nodes = Vec::new();
        frame(&mut nodes, &cases[i]);
        nodes.extend_from_slice(rest);
        assert!(verify_state_proof(&s.root, &s.key, &s.leaf, &nodes) == Err(ProofError::MalformedInner));
        i += 1;
    }
}

#[test]
fn depth_limit() {
    // 64 nodes is the deepest proof there is; 65 is refused before any hashing.
    let mut key = [0u8; 32];
    let mut k = 0;
    while k < 32 {
        key[k] = (k as u8).wrapping_mul(37).wrapping_add(11);
        k += 1;
    }
    let leaf = [9u8; 40];
    let mut running = sha512_half(&PREFIX_LEAF_NODE, &leaf, &key);
    let mut nodes = Vec::new();
    let mut depth = 64;
    while depth > 0 {
        depth -= 1;
        let (wire, hash) = full_node(select_branch(depth, &key), &running, None);
        frame(&mut nodes, &wire);
        running = hash;
    }
    assert!(verify_state_proof(&running, &key, &leaf, &nodes) == Ok(64));

    let (wire, hash) = full_node(0, &running, None);
    frame(&mut nodes, &wire);
    assert!(verify_state_proof(&hash, &key, &leaf, &nodes) == Err(ProofError::TooDeep));
}

fn sample_header() -> [u8; 118] {
    let mut bytes = [0u8; 118];
    let mut i = 0;
    while i < 118 {
        bytes[i] = (i as u8).wrapping_mul(3).wrapping_add(1);
        i += 1;
    }
    bytes
}

#[test]
fn ledger_header_fields_and_hash() {
    let bytes = sample_header();
    let header: LedgerHeader = match decode_ledger_header(&bytes) {
        Ok(h) => h,
        Err(_) => panic!(),
    };
    assert!(header.ledger_seq == 0x0104070A);
    assert!(header.drops == 0x0D101316_191C1F22);
    assert!(same(&header.parent_hash, &bytes[12..44]));
    assert!(same(&header.tx_hash, &bytes[44..76]));
    assert!(same(&header.account_hash, &bytes[76..108]));
    assert!(header.parent_close_time == u32::from_be_bytes([bytes[108], bytes[109], bytes[110], bytes[111]]));
    assert!(header.close_time == u32::from_be_bytes([bytes[112], bytes[113], bytes[114], bytes[115]]));
    assert!(header.close_time_resolution == bytes[116]);
    assert!(header.close_flags == bytes[117]);

    let mut whole = Vec::new();
    whole.extend_from_slice(b"LWR\0");
    whole.extend_from_slice(&bytes);
    assert!(same(&header.hash, &sha512_half_plain(&whole)));

    assert!(verify_ledger_header(&bytes, &header.hash) == Ok(header));
    let mut other = header.hash;
    other[31] ^= 0x80;
    assert!(verify_ledger_header(&bytes, &other) == Err(ProofError::HeaderHashMismatch));
    assert!(verify_ledger_header(&bytes[..117], &header.hash) == Err(ProofError::BadHeaderLength));
    let mut long = Vec::new();
    long.extend_from_slice(&bytes);
    long.push(0);
    assert!(verify_ledger_header(&long, &header.hash) == Err(ProofError::BadHeaderLength));
}

#[test]
fn header_roots_feed_the_proofs() {
    // A header whose account_hash is the root of the sample tree: the whole light-client chain.
    let s = sample(&PREFIX_LEAF_NODE, true);
    let mut bytes = sample_header();
    let mut i = 0;
    while i < 32 {
        bytes[76 + i] = s.root[i];
        i += 1;
    }
    let trusted = sha512_half(&[0x4C, 0x57, 0x52, 0x00], &bytes, &[]);
    match verify_ledger_header(&bytes, &trusted) {
        Ok(header) => assert!(verify_state_proof(&header.account_hash, &s.key, &s.leaf, &s.nodes) == Ok(3)),
        Err(_) => panic!(),
    }
}
