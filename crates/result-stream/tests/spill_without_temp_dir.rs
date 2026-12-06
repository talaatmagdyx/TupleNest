//! A real spill failure, not an injected one: this test binary points the
//! temp directory at a path that does not exist, so the OS refuses the spill
//! file. Its own binary, because the temp directory is process-wide.

use tuplenest_result_stream::RowStore;

#[test]
fn no_temp_directory_stops_the_store_with_bounded_ram() {
    let missing = std::env::current_dir()
        .unwrap()
        .join("target-no-such-dir/for-spill");
    assert!(!missing.exists());
    // SAFETY: the only test in this binary; nothing else reads the env.
    unsafe {
        std::env::set_var("TMPDIR", &missing);
        std::env::set_var("TMP", &missing);
        std::env::set_var("TEMP", &missing);
    }
    // Incompressible rows, so blocks stay near their raw size.
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut row = || {
        let mut s = String::with_capacity(1_000);
        s.push('[');
        for _ in 0..60 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            s.push_str(&format!("{seed:016x}"));
        }
        s.push(']');
        s
    };
    let ram_limit = 256 * 1024;
    let block = 64 * 1024;
    let mut store = RowStore::new(usize::MAX).with_layout(block, ram_limit);
    for _ in 0..20_000 {
        store.push(&row());
    }
    store.shrink_to_fit();
    assert!(store.spill_failed());
    assert!(!store.spilled());
    assert!(store.truncated());
    assert_eq!(store.total_seen(), 20_000);
    assert!(store.stored() < 20_000);
    // At most the threshold plus the one block the disk refused.
    assert!(
        store.ram_bytes() <= ram_limit + 2 * block,
        "{}",
        store.ram_bytes()
    );
    println!(
        "MEASURE stored={} seen={} ram_bytes={}",
        store.stored(),
        store.total_seen(),
        store.ram_bytes()
    );
}
