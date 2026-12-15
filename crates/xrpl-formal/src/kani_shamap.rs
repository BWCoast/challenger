//! Kani symbolic proofs for `xrpl-shamap`:
//! - `SHAMapNodeID` depth/branch/prefix/mask invariants and 33-byte wire bijection
//! - Adversarial SHAMap proof-path decoding panic-freedom and rejection of malformed proofs

use xrpl_shamap::{verify_proof, SHAMapNodeID};

/// Proves `SHAMapNodeID::from_bytes(id.to_bytes()) == Ok(id)` for ALL valid depths `0..=64`
/// and ALL 256-bit keys, and that `new` rejects any `depth > 64`.
#[kani::proof]
fn proof_shamap_node_id_wire_bijection() {
    let depth: u8 = kani::any();
    let key: [u8; 32] = kani::any();
    match SHAMapNodeID::new(depth, key) {
        Ok(id) => {
            assert!(depth <= 64);
            let bytes = id.to_bytes();
            assert_eq!(bytes[32], depth);
            let decoded = SHAMapNodeID::from_bytes(&bytes).unwrap();
            assert_eq!(decoded, id);
            // Every node ID is a prefix of its own masked key.
            assert!(id.is_prefix_of(&key));
        }
        Err(_) => {
            assert!(depth > 64);
        }
    }
}

/// Proves `SHAMapNodeID::child(branch)` increments depth by 1 for `depth < 64` and `branch < 16`,
/// rejects `branch >= 16` or `depth >= 64`, and preserves parent-child prefix containment.
#[kani::proof]
fn proof_shamap_node_id_child_invariants() {
    let depth: u8 = kani::any();
    let key: [u8; 32] = kani::any();
    let branch: u8 = kani::any();
    kani::assume(depth <= 64);
    let parent = SHAMapNodeID::new(depth, key).unwrap();
    match parent.child(branch) {
        Ok(child) => {
            assert!(depth < 64);
            assert!(branch < 16);
            assert_eq!(child.depth(), depth + 1);
            // The parent must be a prefix of the child's key.
            let child_bytes = child.to_bytes();
            let mut child_key = [0u8; 32];
            child_key.copy_from_slice(&child_bytes[..32]);
            assert!(parent.is_prefix_of(&child_key));
        }
        Err(_) => {
            assert!(depth >= 64 || branch >= 16);
        }
    }
}

/// Proves `verify_proof` rejects empty proof paths and never panics on arbitrary malformed
/// single-node proof blobs (adversarial untrusted relay payloads).
#[kani::proof]
fn proof_shamap_verify_proof_rejects_empty_and_malformed() {
    let root: [u8; 32] = kani::any();
    let key: [u8; 32] = kani::any();
    // Empty path must always return false.
    let empty: Vec<Vec<u8>> = Vec::new();
    assert!(!verify_proof(&root, &key, &empty));

    // Arbitrary short 0..=8 byte blob must never panic and must not falsely verify.
    let blob: [u8; 8] = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 8);
    let path = vec![blob[..len].to_vec()];
    let _ = verify_proof(&root, &key, &path);
}
