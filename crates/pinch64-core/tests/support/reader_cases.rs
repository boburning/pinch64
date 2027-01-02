// SPDX-License-Identifier: GPL-3.0-or-later

// Same xorshift sequence as snapshot_bytes, narrowed before indexing so
// 32- and 64-bit hosts try the same cases. Extend the prefix locally with
// PINCH64_READER_CASES=256 and use --nocapture to see the seeds.
pub fn samples() -> impl Iterator<Item = usize> {
    let cases = std::env::var("PINCH64_READER_CASES")
        .map(|n| n.parse::<usize>().expect("reader case count"))
        .unwrap_or(8)
        .max(8);
    let mut seed = 0x1234_5678_9abc_def0_u64;
    (0..cases).map(move |case| {
        eprintln!("reader case {case}, seed {seed:#018x}");
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u32 as usize
    })
}
