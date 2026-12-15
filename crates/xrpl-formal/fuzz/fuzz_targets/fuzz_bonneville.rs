#![no_main]

use libfuzzer_sys::fuzz_target;
use std::fs;
use xrpl_bonneville::{FlatState, FlatStateConfig, HashIndexMode, SyncMode};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() || data.len() > 64 * 1024 {
        return;
    }
    let dir = std::env::temp_dir().join(format!("fuzz-bonneville-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }

    // Split input across journal.log, checkpoint.bin, and objects-000001.log
    let n = data.len();
    let a = n / 3;
    let b = (2 * n) / 3;
    let _ = fs::write(dir.join("journal.log"), &data[..a]);
    let _ = fs::write(dir.join("checkpoint.bin"), &data[a..b]);
    let _ = fs::write(dir.join("objects-000001.log"), &data[b..]);

    let mut cfg = FlatStateConfig::new(&dir);
    cfg.sync = SyncMode::Never;
    cfg.hash_index = HashIndexMode::Recent;
    cfg.record_cache_capacity = 64;
    cfg.retention = 4;

    if let Ok(store) = FlatState::open(cfg) {
        let _ = store.root_hash();
        let _ = store.latest_seq();
        let _ = store.verify_all();
    }
    let _ = fs::remove_dir_all(&dir);
});
