/*
######################################################
||                                                  ||
||  File:       logging.rs                          ||
||  Abstract:   Structured tracing & log rotation.  ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Structured logging initialization writing size-capped (`5 MiB`) rotating logs to `.word-gremlin/logs/`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

use crate::config::resolve_data_dir;

/// Maximum size in bytes (`5 MiB`) before rotating `word-gremlin.log` to `word-gremlin.log.1`.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

struct SizeCappedLogWriter {
    path: PathBuf,
    backup_path: PathBuf,
    max_bytes: u64,
    written_bytes: u64,
    file: Option<File>,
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
            file: Some(file),
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut open_file) = self.file.take() {
            let _ = open_file.flush();
            // Explicitly drop the handle before `fs::rename` so Windows does not fail with
            // ERROR_SHARING_VIOLATION on an open handle (WG-PAT-029).
            drop(open_file);
        }
        if self.backup_path.exists() {
            let _ = fs::remove_file(&self.backup_path);
        }
        if self.path.exists() {
            fs::rename(&self.path, &self.backup_path)?;
        }
        self.file = Some(
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?,
        );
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
        let file = if let Some(f) = self.file.as_mut() {
            f
        } else {
            let reopened = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?;
            self.file.insert(reopened)
        };
        let n = file.write(buf)?;
        self.written_bytes = self.written_bytes.saturating_add(n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()
        } else {
            Ok(())
        }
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

/// Reads at most the trailing `max_bytes` of `path` and returns up to the last `max_lines` lines.
///
/// Prevents unbounded full-file RAM reads on append-only logs (`WG-PAT-016`).
///
/// # Errors
///
/// Returns an `io::Error` if opening, seeking, or reading `path` fails.
pub fn read_tail_lines(path: &Path, max_lines: usize, max_bytes: u64) -> io::Result<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};

    if max_lines == 0 || max_bytes == 0 {
        return Ok(Vec::new());
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut buf = Vec::new();
    file.take(max_bytes).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    let keep_from = lines.len().saturating_sub(max_lines);
    Ok(lines[keep_from..]
        .iter()
        .map(|s| (*s).to_string())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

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

    #[test]
    fn size_capped_log_writer_handles_repeated_rotations_without_sharing_violation() {
        let dir =
            std::env::temp_dir().join(format!("wg_log_multi_rot_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let log_path = dir.join("word-gremlin.log");
        let backup_path = dir.join("word-gremlin.log.1");

        let mut writer = SizeCappedLogWriter::open(log_path.clone(), 1024).expect("open");
        writer.write_all(&vec![b'a'; 600]).expect("write 1");
        writer
            .write_all(&vec![b'b'; 600])
            .expect("write 2 rotates a -> .1");
        writer
            .write_all(&vec![b'c'; 600])
            .expect("write 3 rotates b -> .1 (overwriting previous .1)");
        writer.flush().expect("flush");
        drop(writer);

        assert_eq!(fs::read(&log_path).expect("read active"), vec![b'c'; 600]);
        assert_eq!(
            fs::read(&backup_path).expect("read backup"),
            vec![b'b'; 600]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_tail_lines_caps_bytes_and_drops_partial_leading_line() {
        let dir = std::env::temp_dir().join(format!("wg_log_tail_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let log_path = dir.join("tail.log");

        let mut body = String::new();
        for i in 1..=20 {
            let _ = writeln!(body, "line-{i:02}");
        }
        fs::write(&log_path, &body).expect("write log");

        assert_eq!(
            read_tail_lines(&log_path, 0, 1024).expect("zero lines"),
            Vec::<String>::new()
        );
        assert_eq!(
            read_tail_lines(&log_path, 5, 0).expect("zero bytes"),
            Vec::<String>::new()
        );

        // 30 bytes covers ~3.75 lines; the partial first line must be dropped.
        let tail = read_tail_lines(&log_path, 5, 30).expect("capped tail");
        assert_eq!(tail, vec!["line-18", "line-19", "line-20"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
