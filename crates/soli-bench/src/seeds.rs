/*
######################################################
||                                                  ||
||  File:       seeds.rs                            ||
||  Abstract:   Fixed deterministic deal presets.   ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Fixed deterministic `SplitMix64` deal seed presets for repeatable Soli-Bench runs.
//!
//! Using fixed seed arrays ensures every model plays the exact same card shuffles
//! without requiring an offline solver or external dataset files.

/// Fast 5-deal smoke preset for quick interactive checks.
pub const SMOKE_5_SEEDS: [u64; 5] = [
    0x5011_0001,
    0x5011_0002,
    0x5011_0003,
    0x5011_0004,
    0x5011_0005,
];

/// Standard 20-deal benchmark preset for model-to-model comparison.
pub const BENCH_20_SEEDS: [u64; 20] = [
    0x5011_0001,
    0x5011_0002,
    0x5011_0003,
    0x5011_0004,
    0x5011_0005,
    0x5011_0006,
    0x5011_0007,
    0x5011_0008,
    0x5011_0009,
    0x5011_000A,
    0x5011_000B,
    0x5011_000C,
    0x5011_000D,
    0x5011_000E,
    0x5011_000F,
    0x5011_0010,
    0x5011_0011,
    0x5011_0012,
    0x5011_0013,
    0x5011_0014,
];

/// Named seed preset selectable from the Soli-Bench launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedPreset {
    /// Single user-specified seed for live inspection.
    Single(u64),
    /// Five fixed deals for rapid smoke tests.
    Smoke5,
    /// Twenty fixed deals for comparative benchmarking.
    Bench20,
}

impl SeedPreset {
    /// Resolves this preset into its ordered list of deterministic deal seeds.
    #[must_use]
    pub fn seeds(self) -> Vec<u64> {
        match self {
            Self::Single(seed) => vec![seed],
            Self::Smoke5 => SMOKE_5_SEEDS.to_vec(),
            Self::Bench20 => BENCH_20_SEEDS.to_vec(),
        }
    }
}
