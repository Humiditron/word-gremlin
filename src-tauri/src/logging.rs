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

//! Structured logging initialization writing daily rotating logs to `.word-gremlin/logs/`.

use crate::config::resolve_data_dir;
use std::fs;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};

/// Initializes `tracing` with a daily rotating file appender under `.word-gremlin/logs/`
/// and a stderr layer, respecting `RUST_LOG` (defaulting to `word_gremlin=info,warn`).
///
/// Returns the [`WorkerGuard`] that must be kept alive until process exit so buffered
/// log records flush cleanly.
pub(crate) fn init_tracing() -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("word_gremlin=info,warn"));
    let logs_dir = resolve_data_dir().join("logs");

    if fs::create_dir_all(&logs_dir).is_ok() {
        let file_appender = tracing_appender::rolling::daily(&logs_dir, "word-gremlin.log");
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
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

    let stderr_layer = fmt::layer().with_writer(std::io::stderr).with_target(true);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .try_init();
    None
}
