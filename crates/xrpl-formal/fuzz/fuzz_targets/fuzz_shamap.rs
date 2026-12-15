#![no_main]

use libfuzzer_sys::fuzz_target;
use xrpl_shamap::{DecodedNode, SHAMapNodeID};

fuzz_target!(|data: &[u8]| {
    let _ = SHAMapNodeID::from_bytes(data);
    let _ = DecodedNode::from_wire_bytes(data);
});
