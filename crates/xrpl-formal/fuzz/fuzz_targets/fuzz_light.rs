#![no_main]

use libfuzzer_sys::fuzz_target;
use xrpl_light_core::{
    account_keylet_bytes, decode_header_bytes, owner_dir_keylet_bytes, LightVerifier,
    MAINNET_PUBLISHER_KEY,
};

fuzz_target!(|data: &[u8]| {
    let _ = decode_header_bytes(data);

    if let Ok(mut v) = LightVerifier::new(MAINNET_PUBLISHER_KEY) {
        let _ = v.ingest_manifest_bytes(data);
        let _ = v.verify_proposal_bytes_at(data, Some(800_000_000));
        let _ = v.verify_validation_bytes_at(data, 800_000_000);
        let _ = v.verify_ledger_header_bytes(data);
        if let Ok(s) = std::str::from_utf8(data) {
            let _ = v.ingest_unl(s, 800_000_000);
            let _ = account_keylet_bytes(s);
            let _ = owner_dir_keylet_bytes(s, 0);
        }
    }
});
