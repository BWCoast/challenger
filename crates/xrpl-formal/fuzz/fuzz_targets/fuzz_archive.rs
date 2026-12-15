#![no_main]

use challenger_archive::binary::decode_binary_ledger;
use challenger_archive::pack::{decode_footer, read_ledger_from_pack_with_dict};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = decode_footer(data);
    if data.len() >= 4 {
        let seq = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let _ = read_ledger_from_pack_with_dict(&data[4..], seq, None);
    }
    let _ = decode_binary_ledger(data);
});
