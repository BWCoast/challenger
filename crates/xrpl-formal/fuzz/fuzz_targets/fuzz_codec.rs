#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // 1. Binary codec deserialization + re-serialization (untrusted tx/SLE blobs)
    if let Ok(obj) = xrpl_codec::deserialize(data) {
        let _ = xrpl_codec::serialize(&obj);
    }
    // 2. Variable-length prefix decoder
    let mut vl = data;
    let _ = xrpl_codec::decode_vl_len(&mut vl);
    // 3. STAmount wire decoder
    let mut amt = data;
    let _ = xrpl_codec::STAmount::decode(&mut amt);
    // 4. Light-client header decoder
    let _ = xrpl_light_core::decode_header_bytes(data);
});
