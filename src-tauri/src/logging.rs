/*
######################################################
||                                                  ||
||  File:     logging.rs                            ||
||  Abstract: Structured tracing & log rotation.    ||
||  Date:     12/11/2026                            ||
||  Author:   Humiditron and Gemini                 ||
||                                                  ||
######################################################
*/

//! Structured logging initialization writing size-capped (`5 MiB`) rotating logs to `.word-gremlin/logs/`.

use crate::config::resolve_data_dir;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// Maximum size in bytes (`5 MiB`) before rotating `word-gremlin.log` to `word-gremlin.log.1`.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

struct SizeCappedLogWriter {
    path: PathBuf,
    backup_path: PathBuf,
    max_bytes: u64,
    written_bytes: u64,
    file: File,
}

impl SizeCappedLogWriter {
    fn open(path: PathBuf, max_bytes: u64) -> io::Result<Self> {
        let written_bytes = fs::metadata(&path).map_or(0, |m| m.len());
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let backup_path = PathBuf::from(format!("{}.1", path.display()));
        Ok(Self {
            path,
            backup_path,
            max_bytes: max_bytes.max(1024),
            written_bytes,
            file,
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        let _ = self.file.flush();
        if self.backup_path.exists() {
            let _ = fs::remove_file(&self.backup_path);
        }
        if self.path.exists() {
            fs::rename(&self.path, &self.backup_path)?;
        }
        self.file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.written_bytes = 0;
        Ok(())
    }
}

impl Write for SizeCappedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written_bytes.saturating_add(buf.len() as u64) > self.max_bytes
            && self.written_bytes > 0
        {
            self.rotate()?;
        }
        let n = self.file.write(buf)?;
        self.written_bytes = self.written_bytes.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Removes any legacy unbounded daily `word-gremlin.log.YYYY-MM-DD` files beyond the 2 most recent.
fn prune_legacy_daily_logs(logs_dir: &Path) {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    let mut dated: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("word-gremlin.log.") && n != "word-gremlin.log.1")
        })
        .collect();
    dated.sort();
    while dated.len() > 2 {
        if let Some(oldest) = dated.first() {
            let _ = fs::remove_file(oldest);
        }
        dated.remove(0);
    }
}

/// Initializes `tracing` with a size-capped (`5 MiB`) rotating file appender under `.word-gremlin/logs/`
/// and a stderr layer, respecting `RUST_LOG` (defaulting to `word_gremlin=info,warn`).
///
/// Returns the [`WorkerGuard`] that must be kept alive until process exit so buffered
/// log records flush cleanly.
pub fn init_tracing() -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("word_gremlin=info,warn"));
    let logs_dir = resolve_data_dir().join("logs");

    if fs::create_dir_all(&logs_dir).is_ok() {
        prune_legacy_daily_logs(&logs_dir);
        if let Ok(writer) =
            SizeCappedLogWriter::open(logs_dir.join("word-gremlin.log"), MAX_LOG_BYTES)
        {
            let (non_blocking, guard) = tracing_appender::non_blocking(writer);
            let file_layer = fmt::layer()
                .with_writer(non_blocking)
                .with_ansi(false)
                .with_target(true);
            let stderr_layer = fmt::layer().with_writer(std::io::stderr).with_target(true);

            if tracing_subscriber::registry()
                .with(filter)
                .with(file_layer)
                .with(stderr_layer)
                .try_init()
                .is_ok()
            {
                return Some(guard);
            }
            return None;
        }
    }

    let stderr_layer = fmt::layer().with_writer(std::io::stderr).with_target(true);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .try_init();
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_capped_log_writer_rotates_at_limit() {
        let dir = std::env::temp_dir().join(format!("wg_log_cap_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let log_path = dir.join("word-gremlin.log");

        let mut writer = SizeCappedLogWriter::open(log_path.clone(), 1024).expect("open");
        let chunk = vec![b'a'; 600];
        writer.write_all(&chunk).expect("write 1");
        writer.write_all(&chunk).expect("write 2 triggers rotation");
        writer.flush().expect("flush");

        assert!(log_path.is_file());
        assert!(dir.join("word-gremlin.log.1").is_file());
        assert_eq!(fs::metadata(&log_path).expect("meta").len(), 600);
        assert_eq!(
            fs::metadata(dir.join("word-gremlin.log.1"))
                .expect("backup meta")
                .len(),
            600
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
