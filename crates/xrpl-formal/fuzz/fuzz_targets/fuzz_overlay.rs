#![no_main]

use libfuzzer_sys::fuzz_target;
use xrpl_overlay::framing::try_decode_header;

fuzz_target!(|data: &[u8]| {
    // Untrusted P2P frame header parser
    let _ = try_decode_header(data);
});
