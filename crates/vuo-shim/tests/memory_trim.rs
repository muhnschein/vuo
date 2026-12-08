//! `memory::release_free_memory` hands a freed peak back to the OS.
//!
//! Own test binary, one test: resident size is per PROCESS. Beside other tests
//! in same process, their allocations land between two readings and move the
//! number this measures.
//!
//! glibc only (call is glibc's).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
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

    let baseline = resident_bytes();

    let mut blocks: Vec<Vec<u8>> = (0..BLOCKS).map(|_| vec![1u8; BLOCK]).collect();
    let peak = resident_bytes();
    assert!(
        peak > baseline + (BLOCK * BLOCKS / 2) as u64,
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
        returned > (BLOCK * BLOCKS / 2) as u64,
        "freeing left {freed} bytes resident and the trim returned only {returned} of them"
    );
}
