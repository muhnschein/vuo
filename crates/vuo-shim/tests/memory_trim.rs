#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]
#![cfg(target_env = "gnu")]

use vuo_shim::memory::release_free_memory;

fn resident_bytes() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("procfs");
    let pages: u64 = statm
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .expect("statm's resident field");
    pages * 4096
}

#[test]
fn a_freed_peak_is_returned_to_the_operating_system() {
    const BLOCK: usize = 16 * 1024;
    const BLOCKS: usize = 4096;
    const HALF_THE_BLOCKS: u64 = 16 * 1024 * 2048;

    let baseline = resident_bytes();

    let mut blocks: Vec<Vec<u8>> = (0..BLOCKS).map(|_| vec![1u8; BLOCK]).collect();
    let peak = resident_bytes();
    assert!(
        peak > baseline + HALF_THE_BLOCKS,
        "the fixture did not actually become resident: {baseline} -> {peak}"
    );

    let pin = blocks.pop();
    blocks.clear();
    blocks.shrink_to_fit();

    let freed = resident_bytes();
    release_free_memory();
    let trimmed = resident_bytes();
    drop(pin);

    let returned = freed.saturating_sub(trimmed);
    assert!(
        returned > HALF_THE_BLOCKS,
        "freeing left {freed} bytes resident and the trim returned only {returned} of them"
    );
}
