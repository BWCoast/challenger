#![no_main]

use libfuzzer_sys::fuzz_target;
use xrpl_codec::{
    amount_from_json, amount_to_json, deserialize, serialize, stobject_from_json, stobject_to_json,
};

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(data) {
        if let Ok(amt) = amount_from_json(&val) {
            let _ = amount_to_json(&amt);
        }
        if let Ok(obj) = stobject_from_json(&val) {
            if let Ok(raw) = serialize(&obj) {
                if let Ok(obj2) = deserialize(&raw) {
                    let _ = stobject_to_json(&obj2);
                }
            }
        }
    }
});
