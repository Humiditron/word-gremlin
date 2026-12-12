/*
######################################################
||                                                  ||
||  File:       build_lexicon_fst.rs                ||
||  Abstract:   Compile lexicon.fst from dict.db.   ||
||  Date:       12/12/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Offline CLI binary that compiles `.word-gremlin/lexicon.fst` from SQLite `lexicon`.

use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::process;

use fst::MapBuilder;
use rusqlite::{Connection, OpenFlags};

fn parse_args() -> Result<(PathBuf, PathBuf), String> {
    let mut db_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing path argument after --db".to_string())?;
                db_path = Some(PathBuf::from(val));
            }
            "--out" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing path argument after --out".to_string())?;
                out_path = Some(PathBuf::from(val));
            }
            "--help" | "-h" => {
                return Err(
                    "Usage: build_lexicon_fst --db <dict.db> --out <lexicon.fst>".to_string(),
                );
            }
            other => {
                return Err(format!("Unknown argument: {other}"));
            }
        }
    }

    let db = db_path.unwrap_or_else(|| PathBuf::from(".word-gremlin/dict.db"));
    let out = out_path.unwrap_or_else(|| PathBuf::from(".word-gremlin/lexicon.fst"));
    Ok((db, out))
}

fn pack_lexicon_meta(weight: u32, pos_mask: u16, flags: u16) -> u64 {
    (u64::from(weight) << 32) | (u64::from(pos_mask) << 16) | u64::from(flags)
}

fn build_fst(db_path: &PathBuf, out_path: &PathBuf) -> Result<usize, String> {
    if !db_path.is_file() {
        return Err(format!(
            "Dictionary database not found: {}",
            db_path.display()
        ));
    }

    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("Failed to open {}: {e}", db_path.display()))?;

    let mut stmt = conn
        .prepare("SELECT word, weight, pos_mask, flags FROM lexicon ORDER BY word ASC")
        .map_err(|e| format!("Failed to prepare lexicon query: {e}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| format!("Failed to query lexicon table: {e}"))?;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create output directory {}: {e}",
                    parent.display()
                )
            })?;
        }
    }

    let tmp_path = out_path.with_extension("fst.part");
    let file = File::create(&tmp_path)
        .map_err(|e| format!("Failed to create {}: {e}", tmp_path.display()))?;
    let writer = BufWriter::with_capacity(256 * 1024, file);
    let mut builder =
        MapBuilder::new(writer).map_err(|e| format!("Failed to initialize FST builder: {e}"))?;

    let mut count = 0usize;
    let mut last_word = String::new();
    while let Some(row) = rows
        .next()
        .map_err(|e| format!("SQLite row iteration error: {e}"))?
    {
        let word: String = row.get(0).map_err(|e| format!("Column word error: {e}"))?;
        let weight_raw: i64 = row
            .get(1)
            .map_err(|e| format!("Column weight error: {e}"))?;
        let pos_raw: i64 = row
            .get(2)
            .map_err(|e| format!("Column pos_mask error: {e}"))?;
        let flags_raw: i64 = row.get(3).map_err(|e| format!("Column flags error: {e}"))?;

        if word.is_empty() || word <= last_word {
            continue;
        }
        let weight = u32::try_from(weight_raw.clamp(0, i64::from(u32::MAX))).unwrap_or(1);
        let pos_mask = u16::try_from(pos_raw.clamp(0, i64::from(u16::MAX))).unwrap_or(0);
        let flags = u16::try_from(flags_raw.clamp(0, i64::from(u16::MAX))).unwrap_or(0);

        builder
            .insert(word.as_bytes(), pack_lexicon_meta(weight, pos_mask, flags))
            .map_err(|e| format!("FST insert error on '{word}': {e}"))?;
        last_word = word;
        count += 1;
    }

    let mut writer = builder
        .into_inner()
        .map_err(|e| format!("Failed to finalize FST map: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("Failed to flush FST writer: {e}"))?;
    drop(writer);

    fs::rename(&tmp_path, out_path).map_err(|e| {
        format!(
            "Failed to move {} to {}: {e}",
            tmp_path.display(),
            out_path.display()
        )
    })?;

    Ok(count)
}

fn main() {
    let (db_path, out_path) = match parse_args() {
        Ok(paths) => paths,
        Err(msg) => {
            eprintln!("{msg}");
            process::exit(1);
        }
    };

    match build_fst(&db_path, &out_path) {
        Ok(count) => {
            let bytes = fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
            let mb = bytes as f64 / (1024.0 * 1024.0);
            println!(
                "Compiled {} ({count} keys, {mb:.2} MB) from {}",
                out_path.display(),
                db_path.display()
            );
        }
        Err(err) => {
            eprintln!("ERROR: {err}");
            process::exit(1);
        }
    }
}
