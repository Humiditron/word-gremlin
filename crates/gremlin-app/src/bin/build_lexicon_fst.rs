/*
######################################################
||                                                  ||
||  File:       build_lexicon_fst.rs                ||
||  Abstract:   Compile lexicon & phonetic FSTs.    ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Offline CLI binary that compiles `.word-gremlin/lexicon.fst` and sibling
//! `.word-gremlin/phonetic.fst` from SQLite `lexicon`.

use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process;

use fst::MapBuilder;
use rusqlite::{Connection, OpenFlags};

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "build_lexicon_fst only uses double_metaphone from the shared phonetic module"
    )
)]
#[path = "../phonetic.rs"]
mod phonetic;

const FLAG_OBSOLETE_ARCHAIC: u16 = 1;
const FLAG_KNOWN_MISSPELLING: u16 = 8;

struct CliArgs {
    db_path: PathBuf,
    out_path: PathBuf,
    phonetic_out_path: PathBuf,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut db_path: Option<PathBuf> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut phonetic_out_path: Option<PathBuf> = None;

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
            "--phonetic-out" => {
                let val = args
                    .next()
                    .ok_or_else(|| "Missing path argument after --phonetic-out".to_string())?;
                phonetic_out_path = Some(PathBuf::from(val));
            }
            "--help" | "-h" => {
                return Err(
                    "Usage: build_lexicon_fst --db <dict.db> --out <lexicon.fst> [--phonetic-out <phonetic.fst>]"
                        .to_string(),
                );
            }
            other => {
                return Err(format!("Unknown argument: {other}"));
            }
        }
    }

    let db = db_path.unwrap_or_else(|| PathBuf::from("assets/dict.db"));
    let out = out_path.unwrap_or_else(|| PathBuf::from("assets/lexicon.fst"));
    let phonetic_out = phonetic_out_path.unwrap_or_else(|| out.with_file_name("phonetic.fst"));
    Ok(CliArgs {
        db_path: db,
        out_path: out,
        phonetic_out_path: phonetic_out,
    })
}

const fn pack_lexicon_meta(weight: u32, pos_mask: u16, flags: u16) -> u64 {
    ((weight as u64) << 32) | ((pos_mask as u64) << 16) | (flags as u64)
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Failed to create output directory {}: {e}",
                parent.display()
            )
        })?;
    }
    Ok(())
}

fn write_fst_entries(out_path: &Path, entries: &[(String, u64)]) -> Result<usize, String> {
    ensure_parent_dir(out_path)?;
    let tmp_path = out_path.with_extension("fst.part");
    let file = File::create(&tmp_path)
        .map_err(|e| format!("Failed to create {}: {e}", tmp_path.display()))?;
    let writer = BufWriter::with_capacity(256 * 1024, file);
    let mut builder =
        MapBuilder::new(writer).map_err(|e| format!("Failed to initialize FST builder: {e}"))?;

    let mut count = 0usize;
    let mut last_key: Option<&str> = None;
    for (key, packed) in entries {
        if key.is_empty() || last_key.is_some_and(|prev| key.as_str() <= prev) {
            continue;
        }
        builder
            .insert(key.as_bytes(), *packed)
            .map_err(|e| format!("FST insert error on '{key}': {e}"))?;
        last_key = Some(key.as_str());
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

const MAX_PHONETIC_BUCKET_SIZE: usize = 64;

fn build_fsts(args: &CliArgs) -> Result<(usize, usize), String> {
    if !args.db_path.is_file() {
        return Err(format!(
            "Dictionary database not found: {}",
            args.db_path.display()
        ));
    }

    let conn = Connection::open_with_flags(&args.db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("Failed to open {}: {e}", args.db_path.display()))?;

    let mut stmt = conn
        .prepare("SELECT word, weight, pos_mask, flags FROM lexicon ORDER BY word ASC")
        .map_err(|e| format!("Failed to prepare lexicon query: {e}"))?;
    let mut rows = stmt
        .query([])
        .map_err(|e| format!("Failed to query lexicon table: {e}"))?;

    let mut lexicon_entries: Vec<(String, u64)> = Vec::new();
    let mut phonetic_buckets: std::collections::HashMap<String, Vec<(String, u32, u64)>> =
        std::collections::HashMap::new();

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

        if word.is_empty() {
            continue;
        }
        let weight = u32::try_from(weight_raw.clamp(0, i64::from(u32::MAX))).unwrap_or(1);
        let pos_mask = u16::try_from(pos_raw.clamp(0, i64::from(u16::MAX))).unwrap_or(0);
        let flags = u16::try_from(flags_raw.clamp(0, i64::from(u16::MAX))).unwrap_or(0);
        let packed = pack_lexicon_meta(weight, pos_mask, flags);

        let indexable_phonetic = (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) == 0
            && weight > 1
            && !word.contains(' ')
            && !word.contains('\0');
        if indexable_phonetic {
            let (primary, alt) = phonetic::double_metaphone(&word);
            if !primary.is_empty() {
                phonetic_buckets.entry(primary.clone()).or_default().push((
                    word.clone(),
                    weight,
                    packed,
                ));
            }
            if !alt.is_empty() && alt != primary {
                phonetic_buckets
                    .entry(alt)
                    .or_default()
                    .push((word.clone(), weight, packed));
            }
        }
        lexicon_entries.push((word, packed));
    }

    let mut phonetic_entries: Vec<(String, u64)> = Vec::new();
    for (phon_key, mut bucket) in phonetic_buckets {
        bucket.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        bucket.truncate(MAX_PHONETIC_BUCKET_SIZE);
        for (word, _weight, packed) in bucket {
            phonetic_entries.push((format!("{phon_key}\0{word}"), packed));
        }
    }

    lexicon_entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    phonetic_entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let lex_count = write_fst_entries(&args.out_path, &lexicon_entries)?;
    let phon_count = write_fst_entries(&args.phonetic_out_path, &phonetic_entries)?;
    Ok((lex_count, phon_count))
}

fn main() {
    let args = match parse_args() {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("{msg}");
            process::exit(1);
        }
    };

    match build_fsts(&args) {
        Ok((lex_count, phon_count)) => {
            let lex_mb =
                fs::metadata(&args.out_path).map_or(0, |m| m.len()) as f64 / (1024.0 * 1024.0);
            let phon_mb = fs::metadata(&args.phonetic_out_path).map_or(0, |m| m.len()) as f64
                / (1024.0 * 1024.0);
            println!(
                "Compiled {} ({lex_count} keys, {lex_mb:.2} MB) and {} ({phon_count} keys, {phon_mb:.2} MB) from {}",
                args.out_path.display(),
                args.phonetic_out_path.display(),
                args.db_path.display()
            );
        }
        Err(err) => {
            eprintln!("ERROR: {err}");
            process::exit(1);
        }
    }
}
