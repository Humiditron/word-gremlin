/*
######################################################
||                                                  ||
||  File:       part_file.rs                        ||
||  Abstract:   RAII .part staging cleanup guard.   ||
||  Date:       12/25/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Shared RAII cleanup guard for `.part` staging files during downloads and archive extractions.

use std::fs;
use std::path::PathBuf;

/// RAII cleanup guard that deletes a temporary `.part` staging file if dropped before
/// [`PartFileGuard::defuse`] is called.
#[must_use = "dropping PartFileGuard immediately deletes the staging file"]
pub struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    /// Creates an armed cleanup guard for `path`.
    pub const fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    /// Disarms the guard after the staging file has been atomically promoted to its final path.
    pub const fn defuse(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_deletes_part_file_on_drop_unless_defused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let drop_path = dir.path().join("aborted.part");
        fs::write(&drop_path, b"partial").expect("write aborted part");
        {
            let _guard = PartFileGuard::new(drop_path.clone());
        }
        assert!(!drop_path.exists());

        let keep_path = dir.path().join("committed.part");
        fs::write(&keep_path, b"complete").expect("write committed part");
        {
            let mut guard = PartFileGuard::new(keep_path.clone());
            guard.defuse();
        }
        assert!(keep_path.exists());
    }
}
