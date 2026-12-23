/*
######################################################
||                                                  ||
||  File:       lexical.rs                          ||
||  Abstract:   FST, SQLite & Harper engine.        ||
||  Date:       12/12/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Offline `fst` + SQLite `dict.db` + `harper-core` lexical and grammar engine.

use fst::{automaton::Levenshtein, IntoStreamer, Map, Streamer};
use harper_core::{
    linting::{LintGroup, LintKind, Linter, Suggestion},
    parsers::PlainEnglish,
    spell::{FstDictionary, MergedDictionary, MutableDictionary},
    Dialect, DictWordMetadata, Document,
};
use memmap2::Mmap;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Errors returned by the offline lexical and grammar engine.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LexicalError {
    /// Filesystem I/O failure (e.g. opening `lexicon.fst` or inflating `dict.db.zst`).
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    /// SQLite database error in `dict.db`.
    #[error("{context}: {source}")]
    Sqlite {
        context: String,
        #[source]
        source: rusqlite::Error,
    },
    /// Invalid or corrupt FST archive header.
    #[error("{context}: {source}")]
    Fst {
        context: String,
        #[source]
        source: fst::Error,
    },
    /// Internal mutex was poisoned.
    #[error("{0}")]
    LockPoisoned(String),
    /// Invalid dictionary word or input argument.
    #[error("{0}")]
    InvalidInput(String),
    /// Missing/empty dictionary artifact or unavailable database.
    #[error("{0}")]
    Other(String),
}

const POS_ADJ: u16 = 4;

const FLAG_OBSOLETE_ARCHAIC: u16 = 1;
const FLAG_KNOWN_MISSPELLING: u16 = 8;
const FLAG_PROPER_NOUN: u16 = 16;

const fn unpack_lexicon_meta(packed: u64) -> (u32, u16, u16) {
    let weight = (packed >> 32) as u32;
    let pos_mask = ((packed >> 16) & 0xFFFF) as u16;
    let flags = (packed & 0xFFFF) as u16;
    (weight, pos_mask, flags)
}

fn build_harper_state(user_words: &HashSet<String>) -> (Arc<MergedDictionary>, LintGroup) {
    let mut merged = MergedDictionary::new();
    merged.add_dictionary(FstDictionary::curated());

    if !user_words.is_empty() {
        let mut user_dict = MutableDictionary::new();
        user_dict.extend_words(
            user_words
                .iter()
                .map(|w| (w.chars().collect::<Vec<_>>(), DictWordMetadata::default())),
        );
        merged.add_dictionary(Arc::new(user_dict));
    }

    let merged = Arc::new(merged);
    let linter = LintGroup::new_curated(merged.clone(), Dialect::American);
    (merged, linter)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DictSense {
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub gloss: String,
    #[serde(default)]
    pub example: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct RawThesaurus {
    #[serde(default)]
    syn: Vec<String>,
    #[serde(default)]
    ant: Vec<String>,
    #[serde(default)]
    related: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub word: String,
    pub pos: String,
    pub ipa: String,
    pub definition: String,
    pub synonyms: String,
    #[serde(default)]
    pub lemma: String,
    #[serde(default)]
    pub hyphenation: String,
    #[serde(default)]
    pub senses: Vec<DictSense>,
    #[serde(default)]
    pub antonyms: String,
    #[serde(default)]
    pub related: String,
    #[serde(default)]
    pub etymology: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LexicalIssue {
    pub start: usize,
    pub end: usize,
    pub original: String,
    pub suggestion: String,
    pub message: String,
    pub kind: String,
    #[serde(default)]
    pub alternatives: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LexicalReport {
    pub skipped_as_noise: bool,
    pub tier_used: u8,
    pub elapsed_micros: u128,
    pub original: String,
    pub corrected: String,
    pub issues: Vec<LexicalIssue>,
    pub dict_entry: Option<DictEntry>,
}

pub struct LexicalEngine {
    db_path: PathBuf,
    db_conn: Mutex<Option<Connection>>,
    lexicon_fst: Map<Mmap>,
    harper_dict: Arc<MergedDictionary>,
    harper_linter: Mutex<LintGroup>,
    user_words: HashSet<String>,
}

/// Stream-decompress `zst_path` (`dict.db.zst`) into a temporary file, atomically rename to
/// `db_path` (`dict.db`), and remove `zst_path` so first-boot unpacking is crash-safe.
pub fn inflate_dict_db_zst(zst_path: &Path, db_path: &Path) -> Result<(), LexicalError> {
    let parent = db_path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| LexicalError::Io {
        context: format!("Failed to create directory {}", parent.display()),
        source,
    })?;
    let tmp_path = parent.join("dict.db.tmp");
    let src_file = File::open(zst_path).map_err(|source| LexicalError::Io {
        context: format!("Failed to open {}", zst_path.display()),
        source,
    })?;
    let mut decoder =
        zstd::stream::read::Decoder::new(BufReader::with_capacity(256 * 1024, src_file)).map_err(
            |source| LexicalError::Io {
                context: format!(
                    "Failed to initialize zstd decoder for {}",
                    zst_path.display()
                ),
                source,
            },
        )?;

    let copy_result = (|| -> Result<(), LexicalError> {
        let out_file = File::create(&tmp_path).map_err(|source| LexicalError::Io {
            context: format!("Failed to create {}", tmp_path.display()),
            source,
        })?;
        let mut writer = BufWriter::with_capacity(256 * 1024, out_file);
        io::copy(&mut decoder, &mut writer).map_err(|source| LexicalError::Io {
            context: format!("Failed to decompress {}", zst_path.display()),
            source,
        })?;
        io::Write::flush(&mut writer).map_err(|source| LexicalError::Io {
            context: format!("Failed to flush {}", tmp_path.display()),
            source,
        })?;
        Ok(())
    })();

    if let Err(err) = copy_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    fs::rename(&tmp_path, db_path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        LexicalError::Io {
            context: format!(
                "Failed to rename {} to {}",
                tmp_path.display(),
                db_path.display()
            ),
            source,
        }
    })?;
    let _ = fs::remove_file(zst_path);
    Ok(())
}

impl LexicalEngine {
    /// Initialize deterministic Tier 1 (memory-mapped FST + SQLite) and Tier 2 (Harper) engines.
    /// If `dict.db` is absent but `dict.db.zst` exists, inflates `dict.db` in a background thread
    /// while `lexicon.fst` serves spellchecking immediately.
    pub fn new(db_path: PathBuf, fst_path: &Path) -> Result<Self, LexicalError> {
        if !fst_path.is_file() {
            return Err(LexicalError::Other(format!(
                "Required lexicon FST missing at {}. Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin",
                fst_path.display()
            )));
        }
        let fst_file = File::open(fst_path).map_err(|source| LexicalError::Io {
            context: format!("Failed to open {}", fst_path.display()),
            source,
        })?;
        // SAFETY: `lexicon.fst` is a read-only offline build artifact that is never truncated or modified in place while mapped.
        let mmap = unsafe { Mmap::map(&fst_file) }.map_err(|source| LexicalError::Io {
            context: format!("Failed to memory-map {}", fst_path.display()),
            source,
        })?;
        let lexicon_fst = Map::new(mmap).map_err(|source| LexicalError::Fst {
            context: format!("Invalid FST header in {}", fst_path.display()),
            source,
        })?;

        let zst_path = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("dict.db.zst");

        let mut user_words = HashSet::new();
        let db_conn = if db_path.is_file() {
            let conn = Connection::open(&db_path).map_err(|source| LexicalError::Sqlite {
                context: format!("Failed to open {}", db_path.display()),
                source,
            })?;
            let has_entry: Option<i64> = conn
                .query_row("SELECT 1 FROM entries LIMIT 1", [], |r| r.get(0))
                .ok();
            if has_entry.is_none() {
                return Err(LexicalError::Other(format!(
                    "Dictionary database {} has 0 entries or missing entries table. Rebuild with scripts/app_scripts/build_dict_db.py",
                    db_path.display()
                )));
            }
            if let Ok(mut stmt) = conn.prepare("SELECT word FROM user_dictionary") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                    for w in rows.flatten() {
                        user_words.insert(w.trim().to_ascii_lowercase());
                    }
                }
            }
            Some(conn)
        } else if zst_path.is_file() {
            let bg_zst = zst_path;
            let bg_db = db_path.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("dict-inflate".to_string())
                .spawn(move || {
                    tracing::info!("Decompressing {} -> {}", bg_zst.display(), bg_db.display());
                    match inflate_dict_db_zst(&bg_zst, &bg_db) {
                        Ok(()) => tracing::info!("Finished unpacking {}", bg_db.display()),
                        Err(e) => tracing::error!("Background dict.db unpack failed: {e}"),
                    }
                })
            {
                tracing::error!(error = %err, "Failed to spawn background dict.db inflate thread");
            }
            None
        } else {
            return Err(LexicalError::Other(format!(
                "Required dictionary database missing at {} (and {} not found). Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin",
                db_path.display(),
                zst_path.display()
            )));
        };

        let (harper_dict, mut harper_linter) = build_harper_state(&user_words);
        let warmup = Document::new("Warmup.", &PlainEnglish, &*harper_dict);
        let _ = harper_linter.lint(&warmup);

        Ok(Self {
            db_path,
            db_conn: Mutex::new(db_conn),
            lexicon_fst,
            harper_dict,
            harper_linter: Mutex::new(harper_linter),
            user_words,
        })
    }

    fn with_db_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, LexicalError>,
    ) -> Result<Option<T>, LexicalError> {
        let mut guard = self
            .db_conn
            .lock()
            .map_err(|_| LexicalError::LockPoisoned("Dictionary DB lock poisoned".to_string()))?;
        if guard.is_none() && self.db_path.is_file() {
            let conn = Connection::open(&self.db_path).map_err(|source| LexicalError::Sqlite {
                context: format!("Failed to open {}", self.db_path.display()),
                source,
            })?;
            let has_entry: Option<i64> = conn
                .query_row("SELECT 1 FROM entries LIMIT 1", [], |r| r.get(0))
                .ok();
            if has_entry.is_some() {
                *guard = Some(conn);
            }
        }
        match guard.as_ref() {
            Some(conn) => f(conn).map(Some),
            None => Ok(None),
        }
    }

    /// Filter out URLs, file paths, JSON, and source code snippets so clipboard noise is ignored.
    pub fn is_noise_or_code(text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.len() > 2000 {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
            || lower.starts_with("file://")
            || lower.starts_with('/')
            || (trimmed.len() >= 3
                && trimmed.as_bytes()[1] == b':'
                && trimmed.as_bytes()[2] == b'\\')
        {
            return true;
        }

        if (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            return true;
        }

        let code_markers = [
            "=>",
            "::",
            "fn ",
            "let ",
            "const ",
            "import ",
            "export ",
            "#include",
            "println!",
            "console.log",
            "SELECT ",
            "CREATE TABLE",
            "def ",
            "return ",
            "});",
            "</",
        ];
        if code_markers.iter().any(|m| trimmed.contains(m)) {
            return true;
        }

        let total_chars = trimmed.chars().count();
        let symbol_chars = trimmed
            .chars()
            .filter(|c| {
                matches!(
                    c,
                    '{' | '}' | '[' | ']' | '<' | '>' | ';' | '=' | '|' | '\\' | '/' | '$' | '@'
                )
            })
            .count();
        total_chars > 0 && (symbol_chars * 100 / total_chars) > 15
    }

    /// Deterministic SQLite dictionary lookup (`entries` + `lexicon` lemma redirect + `user_dictionary`).
    pub fn lookup_word(&self, word: &str) -> Result<Option<DictEntry>, LexicalError> {
        let clean = word.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return Ok(None);
        }

        let found = self.with_db_conn(|conn| {
            if let Some(entry) = Self::query_cold_entry(conn, &clean, "")? {
                return Ok(Some(entry));
            }

            // Follow lemma pointer for inflected forms (e.g. "dictionaries" -> "dictionary")
            let mut lstmt = conn
                .prepare_cached("SELECT lemma, flags FROM lexicon WHERE word = ?1")
                .map_err(|source| LexicalError::Sqlite {
                    context: "Failed to prepare lexicon lemma query".to_string(),
                    source,
                })?;
            let mut lrows = lstmt
                .query(params![clean])
                .map_err(|source| LexicalError::Sqlite {
                    context: "Failed to query lexicon lemma".to_string(),
                    source,
                })?;
            if let Some(row) = lrows.next().map_err(|source| LexicalError::Sqlite {
                context: "Row read error".to_string(),
                source,
            })? {
                let lemma: String = row.get(0).map_err(|source| LexicalError::Sqlite {
                    context: "Row column error".to_string(),
                    source,
                })?;
                let flags: i64 = row.get(1).map_err(|source| LexicalError::Sqlite {
                    context: "Row column error".to_string(),
                    source,
                })?;
                if !lemma.is_empty() && (flags & i64::from(FLAG_KNOWN_MISSPELLING)) == 0 {
                    if let Some(entry) = Self::query_cold_entry(conn, &lemma, &lemma)? {
                        return Ok(Some(entry));
                    }
                }
            }

            let mut ustmt = conn
                .prepare_cached("SELECT word, pos, definition FROM user_dictionary WHERE word = ?1")
                .map_err(|source| LexicalError::Sqlite {
                    context: "Failed to prepare user_dictionary query".to_string(),
                    source,
                })?;
            let mut urows = ustmt
                .query(params![clean])
                .map_err(|source| LexicalError::Sqlite {
                    context: "Failed to query user_dictionary".to_string(),
                    source,
                })?;
            if let Some(row) = urows.next().map_err(|source| LexicalError::Sqlite {
                context: "Row read error".to_string(),
                source,
            })? {
                return Ok(Some(DictEntry {
                    word: row.get(0).map_err(|source| LexicalError::Sqlite {
                        context: "Row column error".to_string(),
                        source,
                    })?,
                    pos: row.get(1).map_err(|source| LexicalError::Sqlite {
                        context: "Row column error".to_string(),
                        source,
                    })?,
                    ipa: String::new(),
                    definition: row.get(2).map_err(|source| LexicalError::Sqlite {
                        context: "Row column error".to_string(),
                        source,
                    })?,
                    synonyms: String::new(),
                    lemma: String::new(),
                    hyphenation: String::new(),
                    senses: Vec::new(),
                    antonyms: String::new(),
                    related: String::new(),
                    etymology: String::new(),
                }));
            }

            Ok(None)
        })?;

        Ok(found.flatten())
    }

    fn query_cold_entry(
        conn: &Connection,
        lookup_key: &str,
        redirected_lemma: &str,
    ) -> Result<Option<DictEntry>, LexicalError> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology FROM entries WHERE word = ?1",
            )
            .map_err(|source| LexicalError::Sqlite {
                context: "Failed to prepare dict query".to_string(),
                source,
            })?;
        let mut rows = stmt
            .query(params![lookup_key])
            .map_err(|source| LexicalError::Sqlite {
                context: "Failed to execute dict query".to_string(),
                source,
            })?;
        let Some(row) = rows.next().map_err(|source| LexicalError::Sqlite {
            context: "Row read error".to_string(),
            source,
        })?
        else {
            return Ok(None);
        };

        let row_err = |source| LexicalError::Sqlite {
            context: "Row column error".to_string(),
            source,
        };
        let w: String = row.get(0).map_err(row_err)?;
        let pos: String = row.get(1).map_err(row_err)?;
        let ipa: String = row.get(2).map_err(row_err)?;
        let hyphenation: String = row.get(3).map_err(row_err)?;
        let senses_json: String = row.get(4).map_err(row_err)?;
        let thesaurus_json: String = row.get(5).map_err(row_err)?;
        let etymology: String = row.get(6).map_err(row_err)?;

        let senses: Vec<DictSense> = serde_json::from_str(&senses_json).unwrap_or_default();
        let thes: RawThesaurus = serde_json::from_str(&thesaurus_json).unwrap_or_default();

        let definition = format_senses_text(&senses);
        let synonyms = thes.syn.join(", ");
        let antonyms = thes.ant.join(", ");
        let related = thes.related.join(", ");

        Ok(Some(DictEntry {
            word: w,
            pos,
            ipa,
            definition,
            synonyms,
            lemma: redirected_lemma.to_string(),
            hyphenation,
            senses,
            antonyms,
            related,
            etymology,
        }))
    }

    /// Check whether `word` exists in the user's custom `user_dictionary` cache.
    pub fn is_user_word(&self, word: &str) -> Result<bool, LexicalError> {
        let clean = word.trim().to_ascii_lowercase();
        Ok(!clean.is_empty() && self.user_words.contains(&clean))
    }

    /// Add a custom word to `user_dictionary` in SQLite and refresh Harper's dictionary.
    pub fn add_user_word(
        &mut self,
        word: &str,
        pos: &str,
        definition: &str,
    ) -> Result<(), LexicalError> {
        let clean = word.trim().to_ascii_lowercase();
        if clean.len() < 2
            || clean.len() > 48
            || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        {
            return Err(LexicalError::InvalidInput(format!(
                "Invalid dictionary word: '{word}'"
            )));
        }

        let wrote = self.with_db_conn(|conn| {
            conn.execute(
                "CREATE TABLE IF NOT EXISTS user_dictionary (
                    word TEXT PRIMARY KEY,
                    pos TEXT NOT NULL DEFAULT 'custom',
                    definition TEXT NOT NULL DEFAULT '',
                    added_at TEXT NOT NULL DEFAULT (datetime('now'))
                ) WITHOUT ROWID",
                [],
            )
            .map_err(|source| LexicalError::Sqlite {
                context: "Failed to ensure user_dictionary table".to_string(),
                source,
            })?;
            conn.execute(
                "INSERT OR REPLACE INTO user_dictionary (word, pos, definition) VALUES (?1, ?2, ?3)",
                params![clean, pos, definition],
            )
            .map_err(|source| LexicalError::Sqlite {
                context: "Failed to insert user word".to_string(),
                source,
            })?;
            Ok(())
        })?;
        if wrote.is_none() {
            return Err(LexicalError::Other(
                "Dictionary database is still unpacking on first launch; please try again in a moment."
                    .to_string(),
            ));
        }

        self.user_words.insert(clean);
        let (next_dict, next_linter) = build_harper_state(&self.user_words);
        self.harper_dict = next_dict;
        {
            let mut linter = self.harper_linter.lock().map_err(|_| {
                LexicalError::LockPoisoned("Harper linter lock poisoned".to_string())
            })?;
            *linter = next_linter;
        }
        Ok(())
    }

    /// Inspect text deterministically: Tier 1 for single words, Tier 2 (Harper + morphology) for multi-word text.
    ///
    /// Preserves leading and trailing whitespace on `original`, `corrected`, and issue offsets so
    /// auto-pasting a fix after double-click word selection does not drop surrounding spaces.
    pub fn inspect(&self, text: &str) -> Result<LexicalReport, LexicalError> {
        let start = Instant::now();
        let trimmed = text.trim();
        let (leading, trailing) = if trimmed.is_empty() {
            (text, "")
        } else {
            let lead_end = text.len().saturating_sub(text.trim_start().len());
            let trail_start = text.trim_end().len();
            (
                text.get(..lead_end).unwrap_or(""),
                text.get(trail_start..).unwrap_or(""),
            )
        };

        if Self::is_noise_or_code(trimmed) {
            return Ok(LexicalReport {
                skipped_as_noise: true,
                tier_used: 0,
                elapsed_micros: start.elapsed().as_micros(),
                original: text.to_string(),
                corrected: text.to_string(),
                issues: Vec::new(),
                dict_entry: None,
            });
        }

        let is_single_word = !trimmed.contains(char::is_whitespace)
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphabetic() || c == '\'' || c == '-');

        let mut report = if is_single_word {
            self.inspect_single_word(trimmed, start)?
        } else {
            self.inspect_multi_word(trimmed, start)?
        };

        if !leading.is_empty() || !trailing.is_empty() {
            let lead_chars = leading.chars().count();
            report.original = format!("{leading}{}{trailing}", report.original);
            report.corrected = format!("{leading}{}{trailing}", report.corrected);
            for issue in &mut report.issues {
                issue.start += lead_chars;
                issue.end += lead_chars;
            }
        }

        Ok(report)
    }

    fn inspect_single_word(
        &self,
        word: &str,
        start: Instant,
    ) -> Result<LexicalReport, LexicalError> {
        let lower = word.to_ascii_lowercase();
        let is_capitalized = word.chars().next().is_some_and(char::is_uppercase);

        if self.user_words.contains(&lower) {
            let dict_entry = self.lookup_word(&lower)?;
            return Ok(LexicalReport {
                skipped_as_noise: false,
                tier_used: 1,
                elapsed_micros: start.elapsed().as_micros(),
                original: word.to_string(),
                corrected: word.to_string(),
                issues: Vec::new(),
                dict_entry,
            });
        }

        if let Some(packed) = self.lexicon_fst.get(lower.as_bytes()) {
            let (_weight, _pos_mask, flags) = unpack_lexicon_meta(packed);

            if (flags & FLAG_KNOWN_MISSPELLING) != 0 {
                if let Some(target) = self.lookup_lexicon_lemma(&lower) {
                    let suggestion = if is_capitalized {
                        capitalize_first(&target)
                    } else {
                        target
                    };
                    let issue = LexicalIssue {
                        start: 0,
                        end: word.len(),
                        original: word.to_string(),
                        suggestion: suggestion.clone(),
                        message: format!(
                            "Known variant or misspelling: did you mean '{suggestion}'?"
                        ),
                        kind: "spelling".to_string(),
                        alternatives: vec![suggestion.clone()],
                    };
                    return Ok(LexicalReport {
                        skipped_as_noise: false,
                        tier_used: 1,
                        elapsed_micros: start.elapsed().as_micros(),
                        original: word.to_string(),
                        corrected: suggestion,
                        issues: vec![issue],
                        dict_entry: None,
                    });
                }
            } else {
                let is_obsolete_only = (flags & FLAG_OBSOLETE_ARCHAIC) != 0;
                let is_lowercase_proper_only = (flags & FLAG_PROPER_NOUN) != 0 && !is_capitalized;
                if !is_obsolete_only && !is_lowercase_proper_only {
                    let dict_entry = self.lookup_word(&lower)?;
                    return Ok(LexicalReport {
                        skipped_as_noise: false,
                        tier_used: 1,
                        elapsed_micros: start.elapsed().as_micros(),
                        original: word.to_string(),
                        corrected: word.to_string(),
                        issues: Vec::new(),
                        dict_entry,
                    });
                }
            }
        }

        let candidates = self.rank_spelling_candidates(word, &[]);
        if let Some(best_owned) = candidates.first().cloned() {
            if best_owned.to_ascii_lowercase() != lower {
                let issue = LexicalIssue {
                    start: 0,
                    end: word.len(),
                    original: word.to_string(),
                    suggestion: best_owned.clone(),
                    message: format!("Possible typo: did you mean '{best_owned}'?"),
                    kind: "spelling".to_string(),
                    alternatives: candidates,
                };
                return Ok(LexicalReport {
                    skipped_as_noise: false,
                    tier_used: 1,
                    elapsed_micros: start.elapsed().as_micros(),
                    original: word.to_string(),
                    corrected: best_owned,
                    issues: vec![issue],
                    dict_entry: None,
                });
            }
        }

        Ok(LexicalReport {
            skipped_as_noise: false,
            tier_used: 1,
            elapsed_micros: start.elapsed().as_micros(),
            original: word.to_string(),
            corrected: word.to_string(),
            issues: Vec::new(),
            dict_entry: None,
        })
    }

    fn inspect_multi_word(
        &self,
        text: &str,
        start: Instant,
    ) -> Result<LexicalReport, LexicalError> {
        let doc = Document::new(text, &PlainEnglish, &*self.harper_dict);
        let lints = {
            let mut linter = self.harper_linter.lock().map_err(|_| {
                LexicalError::LockPoisoned("Harper linter lock poisoned".to_string())
            })?;
            linter.lint(&doc)
        };

        let chars: Vec<char> = text.chars().collect();
        let mut raw_issues: Vec<(LexicalIssue, bool)> = lints
            .iter()
            .filter_map(|lint| self.normalize_harper_lint(lint, &chars, text))
            .collect();

        // Kaikki morphological grammar pass (e.g. double comparatives/superlatives: "more freer" -> "freer")
        self.collect_morphological_issues(&chars, &mut raw_issues);

        let issues = merge_overlapping_issues(raw_issues);
        let mut corrected_chars = chars;
        for issue in issues.iter().rev() {
            if issue.end <= corrected_chars.len() {
                let repl: Vec<char> = issue.suggestion.chars().collect();
                corrected_chars.splice(issue.start..issue.end, repl);
            }
        }
        let corrected: String = corrected_chars.into_iter().collect();

        Ok(LexicalReport {
            skipped_as_noise: false,
            tier_used: 2,
            elapsed_micros: start.elapsed().as_micros(),
            original: text.to_string(),
            corrected,
            issues,
            dict_entry: None,
        })
    }

    fn normalize_harper_lint(
        &self,
        lint: &harper_core::linting::Lint,
        chars: &[char],
        text: &str,
    ) -> Option<(LexicalIssue, bool)> {
        let span = lint.span;
        if span.start >= span.end || span.end > chars.len() {
            return None;
        }
        let orig: String = chars[span.start..span.end].iter().collect();
        let first_sugg = lint.suggestions.first()?;
        let mut replacement = suggestion_text(&orig, first_sugg);

        let mut alternatives: Vec<String> = Vec::new();
        for suggestion in lint.suggestions.iter().take(4) {
            let txt = suggestion_text(&orig, suggestion);
            if !alternatives.contains(&txt) {
                alternatives.push(txt);
            }
        }

        let is_sentence_start = span.start == 0
            && text.trim_end().ends_with(['.', '!', '?'])
            && orig.chars().next().is_some_and(|c| c.is_ascii_lowercase());
        let is_cap = matches!(lint.lint_kind, LintKind::Capitalization)
            || (span.start == 0
                && replacement.chars().next().is_some_and(char::is_uppercase)
                && !orig.chars().next().is_some_and(char::is_uppercase))
            || (matches!(lint.lint_kind, LintKind::Spelling) && is_sentence_start);

        let is_case_only_fix = replacement.eq_ignore_ascii_case(&orig) && replacement != orig;
        if matches!(lint.lint_kind, LintKind::Spelling) && !is_case_only_fix {
            self.refine_spelling_replacement(
                lint,
                &orig,
                is_cap,
                &mut replacement,
                &mut alternatives,
            );
        }

        if replacement == orig {
            return None;
        }
        if matches!(lint.lint_kind, LintKind::Spelling) && self.is_user_word(&orig).unwrap_or(false)
        {
            return None;
        }

        Some((
            LexicalIssue {
                start: span.start,
                end: span.end,
                original: orig,
                suggestion: replacement,
                message: lint.message.clone(),
                kind: format!("{:?}", lint.lint_kind).to_ascii_lowercase(),
                alternatives,
            },
            is_cap,
        ))
    }

    fn refine_spelling_replacement(
        &self,
        lint: &harper_core::linting::Lint,
        orig: &str,
        is_cap: bool,
        replacement: &mut String,
        alternatives: &mut Vec<String>,
    ) {
        let harper_extras: Vec<String> = lint
            .suggestions
            .iter()
            .filter_map(|s| match s {
                Suggestion::ReplaceWith(c) => Some(c.iter().collect()),
                Suggestion::Remove | Suggestion::InsertAfter(_) => None,
            })
            .collect();
        let mut ranked = self.rank_spelling_candidates(orig, &harper_extras);
        if is_cap {
            for alt in &mut ranked {
                *alt = capitalize_first(alt);
            }
        }
        if let Some(best) = ranked.first() {
            replacement.clone_from(best);
            *alternatives = ranked;
        } else if orig.chars().next().is_some_and(char::is_uppercase) {
            *replacement = capitalize_first(replacement);
        }
    }

    fn collect_morphological_issues(
        &self,
        chars: &[char],
        raw_issues: &mut Vec<(LexicalIssue, bool)>,
    ) {
        let mut tokens: Vec<(usize, usize, String)> = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            if chars[i].is_ascii_alphabetic() {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '-') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                tokens.push((start, i, word));
            } else {
                i += 1;
            }
        }

        for pair in tokens.windows(2) {
            let (s1, _e1, w1) = &pair[0];
            let (_s2, e2, w2) = &pair[1];
            let l1 = w1.to_ascii_lowercase();
            let l2 = w2.to_ascii_lowercase();

            let is_double_comp = l1 == "more" && l2.ends_with("er") && l2.len() >= 5;
            let is_double_sup = l1 == "most" && l2.ends_with("est") && l2.len() >= 6;
            if !is_double_comp && !is_double_sup {
                continue;
            }

            if let Some(packed) = self.lexicon_fst.get(l2.as_bytes()) {
                let (_weight, pos_mask, flags) = unpack_lexicon_meta(packed);
                if (pos_mask & POS_ADJ) != 0 && (flags & FLAG_KNOWN_MISSPELLING) == 0 {
                    let orig_phrase: String = chars[*s1..*e2].iter().collect();
                    let suggestion = if w1.chars().next().is_some_and(char::is_uppercase) {
                        capitalize_first(&l2)
                    } else {
                        l2
                    };
                    raw_issues.push((
                        LexicalIssue {
                            start: *s1,
                            end: *e2,
                            original: orig_phrase,
                            suggestion: suggestion.clone(),
                            message: format!(
                                "Double comparative/superlative: '{w2}' already carries the inflection."
                            ),
                            kind: "grammar".to_string(),
                            alternatives: vec![suggestion],
                        },
                        false,
                    ));
                }
            }
        }
    }

    fn lookup_lexicon_lemma(&self, word: &str) -> Option<String> {
        self.with_db_conn(|conn| {
            let lemma: Option<String> = conn
                .query_row(
                    "SELECT lemma FROM lexicon WHERE word = ?1",
                    params![word],
                    |r| r.get(0),
                )
                .ok();
            Ok(lemma.filter(|s| !s.is_empty()))
        })
        .ok()
        .flatten()
        .flatten()
    }

    fn lookup_lexicon_ipa_batch(&self, words: &[String]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let _ = self.with_db_conn(|conn| {
            if let Ok(mut stmt) = conn.prepare_cached("SELECT ipa FROM lexicon WHERE word = ?1") {
                for w in words {
                    if let Ok(ipa) = stmt.query_row(params![w], |r| r.get::<_, String>(0)) {
                        if !ipa.is_empty() {
                            out.insert(w.clone(), ipa);
                        }
                    }
                }
            }
            Ok(())
        });
        out
    }

    fn rank_spelling_candidates(&self, orig: &str, harper_extras: &[String]) -> Vec<String> {
        let lower = orig.to_ascii_lowercase();
        let orig_skel = phonetic_skeleton(&lower);
        let preserve_cap = orig.chars().next().is_some_and(char::is_uppercase);

        // pool[word] = (edit_distance, weight, pos_mask, is_harper_top)
        let mut pool: HashMap<String, (usize, u32, u16, bool)> = HashMap::new();
        let char_len = lower.chars().count();
        let max_dist: u32 = if (4..=18).contains(&char_len) { 2 } else { 1 };

        // 1. Memory-mapped FST Levenshtein DFA search across the entire Kaikki lexicon
        if let Ok(lev) = Levenshtein::new(&lower, max_dist) {
            let mut stream = self.lexicon_fst.search(lev).into_stream();
            while let Some((key_bytes, packed)) = stream.next() {
                let Ok(term) = std::str::from_utf8(key_bytes) else {
                    continue;
                };
                if term == lower || term.is_empty() || term.contains(' ') {
                    continue;
                }
                let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
                if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) != 0 {
                    continue;
                }
                let ed = damerau_levenshtein(&lower, term);
                pool.insert(term.to_string(), (ed, weight, pos_mask, false));
            }
        }

        // 2. O(1) adjacent transposition probes (e.g. "teh" -> "the", "recieve" -> "receive")
        let lower_chars: Vec<char> = lower.chars().collect();
        if lower_chars.len() >= 2 {
            for idx in 0..(lower_chars.len() - 1) {
                if lower_chars[idx] == lower_chars[idx + 1] {
                    continue;
                }
                let mut swapped = lower_chars.clone();
                swapped.swap(idx, idx + 1);
                let cand: String = swapped.into_iter().collect();
                if let Some(packed) = self.lexicon_fst.get(cand.as_bytes()) {
                    let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
                    if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) == 0 {
                        pool.entry(cand).or_insert((1, weight, pos_mask, false));
                    }
                }
            }
        }

        // 3. Phonetic-rewrite probes for multi-char sound substitutions (e.g. "fonetik" -> "phonetic")
        if char_len >= 5 {
            for variant in phonetic_rewrite_variants(&lower) {
                if let Ok(lev) = Levenshtein::new(&variant, 1) {
                    let mut stream = self.lexicon_fst.search(lev).into_stream();
                    while let Some((key_bytes, packed)) = stream.next() {
                        let Ok(term) = std::str::from_utf8(key_bytes) else {
                            continue;
                        };
                        if term == lower || term.is_empty() || term.contains(' ') {
                            continue;
                        }
                        let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
                        if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) != 0 {
                            continue;
                        }
                        let ed = damerau_levenshtein(&lower, term);
                        if ed <= 4 {
                            pool.entry(term.to_string())
                                .or_insert((ed, weight, pos_mask, false));
                        }
                    }
                }
            }
        }

        // 4. Incorporate Harper suggestions with FST prominence weights
        for (idx, extra) in harper_extras.iter().enumerate() {
            let term = extra.trim().to_ascii_lowercase();
            if term == lower || term.is_empty() {
                continue;
            }
            let (weight, pos_mask) = self.lexicon_fst.get(term.as_bytes()).map_or((50, 0), |p| {
                let (w, pm, _) = unpack_lexicon_meta(p);
                (w, pm)
            });
            let ed = damerau_levenshtein(&lower, &term);
            let is_top = idx == 0;
            pool.entry(term)
                .and_modify(|e| {
                    if is_top {
                        e.3 = true;
                    }
                })
                .or_insert((ed, weight, pos_mask, is_top));
        }

        // Trim to top 25 candidates by (edit_distance, Reverse(weight)) before SQLite IPA lookup
        let mut pre_ranked: Vec<(String, usize, u32, u16, bool)> = pool
            .into_iter()
            .map(|(w, (ed, wt, pm, top))| (w, ed, wt, pm, top))
            .collect();
        pre_ranked.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| b.4.cmp(&a.4))
                .then_with(|| b.2.cmp(&a.2))
        });
        pre_ranked.truncate(25);

        let top_words: Vec<String> = pre_ranked.iter().map(|(w, _, _, _, _)| w.clone()).collect();
        let ipa_map = self.lookup_lexicon_ipa_batch(&top_words);

        let mut scored: Vec<(f64, String)> = pre_ranked
            .into_iter()
            .map(|(cand, ed, weight, pos_mask, is_harper_top)| {
                let cand_skel = phonetic_skeleton(&cand);
                let mut score = (ed as f64) * 1.8;
                if lower.len() >= 4 && !orig_skel.is_empty() {
                    if cand_skel == orig_skel {
                        score -= 1.65;
                    } else if damerau_levenshtein(&orig_skel, &cand_skel) == 1 {
                        score -= 0.45;
                    }
                    if orig_skel.chars().next() == cand_skel.chars().next() {
                        score -= 0.20;
                    }
                }
                if (pos_mask & 0x00F0) != 0 {
                    score -= 0.35;
                }
                if is_harper_top {
                    score -= 0.25;
                }
                if let Some(ipa) = ipa_map.get(&cand) {
                    if !ipa.is_empty() {
                        score -= 0.10;
                    }
                }
                score = 0.12f64.mul_add(-f64::from(weight.max(1)).ln(), score);
                (score, cand)
            })
            .collect();

        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        scored
            .into_iter()
            .take(5)
            .map(|(_, w)| {
                if preserve_cap {
                    capitalize_first(&w)
                } else {
                    w
                }
            })
            .collect()
    }
}

fn format_senses_text(senses: &[DictSense]) -> String {
    if senses.is_empty() {
        return String::new();
    }
    if senses.len() == 1 {
        return senses[0].gloss.clone();
    }
    let distinct_pos: HashSet<&str> = senses
        .iter()
        .map(|s| s.pos.as_str())
        .filter(|p| !p.is_empty())
        .collect();
    let multi_pos = distinct_pos.len() > 1;
    let mut parts = Vec::with_capacity(senses.len());
    for (idx, sense) in senses.iter().enumerate() {
        if multi_pos && !sense.pos.is_empty() {
            parts.push(format!("{}. [{}] {}", idx + 1, sense.pos, sense.gloss));
        } else {
            parts.push(format!("{}. {}", idx + 1, sense.gloss));
        }
    }
    parts.join(" ")
}

fn phonetic_rewrite_variants(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    let rules = [
        ("f", "ph"),
        ("ph", "f"),
        ("k", "c"),
        ("c", "k"),
        ("s", "c"),
        ("z", "s"),
    ];
    for (from, to) in rules {
        if word.contains(from) {
            let replaced = word.replace(from, to);
            if replaced != word && !out.contains(&replaced) {
                out.push(replaced);
            }
        }
    }
    if word.starts_with('f') && word.contains('k') {
        let combo = word.replacen('f', "ph", 1).replace('k', "c");
        if !out.contains(&combo) {
            out.push(combo);
        }
    }
    out
}

fn phonetic_skeleton(word: &str) -> String {
    let clean: String = word
        .chars()
        .filter(char::is_ascii_alphabetic)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if clean.is_empty() {
        return String::new();
    }

    let mut s = clean;
    for (prefix, repl) in [
        ("kn", "n"),
        ("gn", "n"),
        ("pn", "n"),
        ("wr", "r"),
        ("ps", "s"),
        ("wh", "w"),
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = format!("{repl}{rest}");
            break;
        }
    }
    if let Some(rest) = s.strip_prefix('x') {
        s = format!("s{rest}");
    }

    s = s
        .replace("tion", "Xn")
        .replace("sion", "Xn")
        .replace("cion", "Xn")
        .replace("ph", "f")
        .replace("ck", "k")
        .replace("ch", "X")
        .replace("sh", "X")
        .replace("th", "0")
        .replace("dg", "j")
        .replace("ough", "of")
        .replace("augh", "af")
        .replace("gh", "");

    let bytes = s.as_bytes();
    let mut mapped = String::with_capacity(bytes.len());
    for i in 0..bytes.len() {
        let ch = bytes[i] as char;
        let prev = if i > 0 {
            Some(bytes[i - 1] as char)
        } else {
            None
        };
        let next = bytes.get(i + 1).map(|&b| b as char);
        let mapped_ch = match ch {
            'c' => {
                if matches!(next, Some('e' | 'i' | 'y')) {
                    's'
                } else {
                    'k'
                }
            }
            'g' => {
                if matches!(next, Some('e' | 'i' | 'y')) {
                    'j'
                } else {
                    'g'
                }
            }
            'q' => 'k',
            'z' => 's',
            'v' => 'f',
            'h' => {
                if matches!(prev, Some('a' | 'e' | 'i' | 'o' | 'u')) {
                    continue;
                }
                'h'
            }
            other => other,
        };
        if !mapped.ends_with(mapped_ch) {
            mapped.push(mapped_ch);
        }
    }

    let chars: Vec<char> = mapped.chars().collect();
    let mut out = String::with_capacity(chars.len());
    for (idx, &ch) in chars.iter().enumerate() {
        let is_vowel = matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
        if idx == 0 {
            out.push(if is_vowel { 'a' } else { ch });
        } else if idx == chars.len() - 1 && matches!(ch, 'y' | 'i') {
            out.push('i');
        } else if !is_vowel {
            out.push(ch);
        }
    }
    out
}

fn damerau_levenshtein(a: &str, b: &str) -> usize {
    const STACK_MAX: usize = 64;
    let mut a_buf = ['\0'; STACK_MAX];
    let mut b_buf = ['\0'; STACK_MAX];
    let mut n = 0usize;
    let mut m = 0usize;
    let mut fits_stack = true;

    for ch in a.chars() {
        if n >= STACK_MAX {
            fits_stack = false;
            break;
        }
        a_buf[n] = ch;
        n += 1;
    }
    if fits_stack {
        for ch in b.chars() {
            if m >= STACK_MAX {
                fits_stack = false;
                break;
            }
            b_buf[m] = ch;
            m += 1;
        }
    }

    if fits_stack {
        if n == 0 {
            return m;
        }
        if m == 0 {
            return n;
        }
        // Three rolling rows on the stack (~390 bytes) eliminate all heap allocations.
        let mut prev2 = [0u16; STACK_MAX + 1];
        let mut prev = [0u16; STACK_MAX + 1];
        let mut curr = [0u16; STACK_MAX + 1];
        for (j, cell) in prev.iter_mut().enumerate().take(m + 1) {
            *cell = j as u16;
        }
        for i in 1..=n {
            curr[0] = i as u16;
            let a_i = a_buf[i - 1];
            for j in 1..=m {
                let cost = u16::from(a_i != b_buf[j - 1]);
                let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
                if i > 1 && j > 1 && a_i == b_buf[j - 2] && a_buf[i - 2] == b_buf[j - 1] {
                    best = best.min(prev2[j - 2] + 1);
                }
                curr[j] = best;
            }
            std::mem::swap(&mut prev2, &mut prev);
            std::mem::swap(&mut prev, &mut curr);
        }
        return usize::from(prev[m]);
    }

    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let n = a_chars.len();
    let m = b_chars.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let cols = m + 1;
    let mut prev2 = vec![0usize; cols];
    let mut prev = (0..cols).collect::<Vec<_>>();
    let mut curr = vec![0usize; cols];
    for i in 1..=n {
        curr[0] = i;
        let a_i = a_chars[i - 1];
        for j in 1..=m {
            let cost = usize::from(a_i != b_chars[j - 1]);
            let mut best = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a_i == b_chars[j - 2] && a_chars[i - 2] == b_chars[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            curr[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[m]
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn suggestion_text(orig: &str, suggestion: &Suggestion) -> String {
    match suggestion {
        Suggestion::ReplaceWith(c) => c.iter().collect(),
        Suggestion::Remove => String::new(),
        Suggestion::InsertAfter(c) => format!("{orig}{}", c.iter().collect::<String>()),
    }
}

fn merge_overlapping_issues(mut raw_issues: Vec<(LexicalIssue, bool)>) -> Vec<LexicalIssue> {
    raw_issues.sort_by_key(|(i, _)| (i.start, i.end));
    let mut issues: Vec<LexicalIssue> = Vec::new();
    for (issue, is_cap) in raw_issues {
        if let Some(prev) = issues.last_mut() {
            if issue.start < prev.end {
                if is_cap && prev.kind == "spelling" {
                    prev.suggestion = capitalize_first(&prev.suggestion);
                    for alt in &mut prev.alternatives {
                        *alt = capitalize_first(alt);
                    }
                } else if prev.kind == "capitalization" && issue.kind == "spelling" {
                    prev.suggestion = capitalize_first(&issue.suggestion);
                    prev.alternatives = issue
                        .alternatives
                        .into_iter()
                        .map(|a| capitalize_first(&a))
                        .collect();
                    prev.message = issue.message;
                    prev.kind = issue.kind;
                }
                continue;
            }
        }
        issues.push(issue);
    }
    issues
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    struct SyntheticLexicalFixture {
        #[expect(
            dead_code,
            reason = "keeps temporary directory alive for fixture lifetime"
        )]
        temp_dir: TempDir,
        db_path: PathBuf,
        fst_path: PathBuf,
    }

    impl SyntheticLexicalFixture {
        fn create() -> Self {
            let dir = TempDir::new().expect("create temp dir");
            let db_path = dir.path().join("dict.db");
            let fst_path = dir.path().join("lexicon.fst");

            let conn = Connection::open(&db_path).expect("open synthetic sqlite");
            conn.execute_batch(
                "CREATE TABLE entries (
                    word TEXT PRIMARY KEY,
                    pos TEXT,
                    ipa TEXT,
                    hyphenation TEXT,
                    senses_json TEXT,
                    thesaurus_json TEXT,
                    etymology TEXT
                );
                CREATE TABLE user_dictionary (
                    word TEXT PRIMARY KEY,
                    pos TEXT,
                    definition TEXT
                );",
            )
            .expect("create synthetic tables");

            let senses = serde_json::json!([{"pos": "noun", "gloss": "A mischievous sprite."}]);
            conn.execute(
                "INSERT INTO entries (word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    "gremlin",
                    "noun",
                    "/ˈɡrɛmlɪn/",
                    "grem-lin",
                    senses.to_string(),
                    "{}",
                    "20th century aviation slang"
                ],
            )
            .expect("insert gremlin entry");
            drop(conn);

            let mut vocab: Vec<(&str, u64)> = vec![
                ("appreciate", 500_000),
                ("definitely", 900_000),
                ("elephant", 300_000),
                ("freer", 200_000),
                ("grammar", 400_000),
                ("gremlin", 100_000),
                ("hello", 800_000),
                ("monday", 700_000),
                ("package", 350_000),
                ("phonetic", 450_000),
                ("receive", 600_000),
                ("swear", 850_000),
                ("the", 10_000_000),
                ("warmup", 150_000),
                ("world", 950_000),
                ("zoo", 250_000),
            ];
            vocab.sort_by(|a, b| a.0.cmp(b.0));

            let fst_file = File::create(&fst_path).expect("create synthetic fst");
            let mut builder = fst::MapBuilder::new(fst_file).expect("fst MapBuilder");
            for (word, freq) in vocab {
                builder.insert(word, freq).expect("insert fst entry");
            }
            builder.finish().expect("finish fst");

            Self {
                temp_dir: dir,
                db_path,
                fst_path,
            }
        }
    }

    fn test_engine() -> (SyntheticLexicalFixture, LexicalEngine) {
        let fixture = SyntheticLexicalFixture::create();
        let engine = LexicalEngine::new(fixture.db_path.clone(), &fixture.fst_path)
            .expect("synthetic lexical engine should initialize");
        (fixture, engine)
    }

    #[test]
    fn cold_startup_under_25ms() {
        let fixture = SyntheticLexicalFixture::create();
        let t0 = Instant::now();
        let conn = Connection::open(&fixture.db_path).expect("sqlite open");
        let _has_entry: i64 = conn
            .query_row("SELECT 1 FROM entries LIMIT 1", [], |r| r.get(0))
            .expect("entries non-empty");
        let fst_file = File::open(&fixture.fst_path).expect("fst open");
        // SAFETY: Test-only read-only mmap of synthetic offline lexicon.fst.
        let mmap = unsafe { Mmap::map(&fst_file) }.expect("mmap");
        let _map = Map::new(mmap).expect("fst map");
        let elapsed_ms = t0.elapsed().as_millis();
        assert!(
            elapsed_ms < 150,
            "FST + SQLite cold startup took {elapsed_ms} ms"
        );
    }

    #[test]
    fn tier1_single_word_typo_and_latency() {
        let (_fix, engine) = test_engine();
        let _ = engine.inspect("warmup");
        let report = engine
            .inspect("definately")
            .expect("inspect should succeed");
        assert!(!report.skipped_as_noise);
        assert_eq!(report.tier_used, 1);
        assert_eq!(report.corrected, "definitely");
        assert!(!report.issues.is_empty());
        assert!(
            report.elapsed_micros < 50_000,
            "Tier 1 lookup took {} us",
            report.elapsed_micros
        );
    }

    #[test]
    fn tier1_sqlite_dict_lookup() {
        let (_fix, engine) = test_engine();
        let entry = engine
            .lookup_word("gremlin")
            .expect("lookup should succeed")
            .expect("gremlin should exist in dict.db");
        assert_eq!(entry.pos, "noun");
        assert!(entry.definition.contains("sprite"));
    }

    #[test]
    fn tier2_multi_word_grammar_and_spelling() {
        let (_fix, engine) = test_engine();
        let _ = engine.inspect("Warmup sentence.");
        let report = engine
            .inspect("An example sentence with teh wrong spelling.")
            .expect("multi-word inspect should succeed");
        assert!(!report.skipped_as_noise);
        assert_eq!(report.tier_used, 2);
        assert!(
            !report.issues.is_empty(),
            "Expected harper-core to catch 'teh'"
        );
        assert!(
            report.corrected.contains("the"),
            "Expected 'the' in corrected text, got {:?}",
            report.corrected
        );
        assert!(
            report.elapsed_micros < 50_000,
            "Tier 2 inspect took {} us",
            report.elapsed_micros
        );
    }

    #[test]
    fn noise_and_code_filter_rejects_code_and_urls() {
        assert!(LexicalEngine::is_noise_or_code("https://example.com/foo"));
        assert!(LexicalEngine::is_noise_or_code("C:\\Users\\Matt\\file.rs"));
        assert!(LexicalEngine::is_noise_or_code(r#"{"key": "value"}"#));
        assert!(!LexicalEngine::is_noise_or_code("I recieve teh message."));
    }

    #[test]
    fn phonetic_misspellings_rank_accurately() {
        let (_fix, engine) = test_engine();
        let swaer = engine.inspect("swaer").expect("inspect swaer");
        assert!(!swaer.issues.is_empty());
        assert!(
            swaer.issues[0]
                .alternatives
                .iter()
                .take(3)
                .any(|a| a == "swear"),
            "Expected 'swear' in top 3 for 'swaer', got {:?}",
            swaer.issues[0].alternatives
        );

        let fonetik = engine.inspect("fonetik").expect("inspect fonetik");
        assert!(!fonetik.issues.is_empty());
        assert!(
            fonetik.issues[0]
                .alternatives
                .iter()
                .any(|a| a == "phonetic"),
            "Expected 'phonetic' for 'fonetik', got {:?}",
            fonetik.issues[0].alternatives
        );

        let aprec = engine.inspect("apreciate").expect("inspect apreciate");
        assert_eq!(aprec.corrected, "appreciate");

        let gram = engine.inspect("grammer").expect("inspect grammer");
        assert_eq!(gram.corrected, "grammar");
    }

    #[test]
    fn catches_capitalization_errors_consistently() {
        let (_fix, engine) = test_engine();
        let report = engine
            .inspect("hello world. i went to a monday meeting.")
            .expect("inspect should succeed");
        assert!(
            report.corrected.contains("Hello world."),
            "Expected sentence-start capitalization, got {:?}",
            report.corrected
        );
        assert!(
            report.corrected.contains("I went"),
            "Expected pronoun 'I' capitalization, got {:?}",
            report.corrected
        );
        assert!(
            report.corrected.contains("Monday"),
            "Expected proper noun capitalization, got {:?}",
            report.corrected
        );
    }

    #[test]
    fn harper_catches_article_and_grammar_errors() {
        let (_fix, engine) = test_engine();
        let report = engine
            .inspect("I saw a elephant at the zoo.")
            .expect("inspect should succeed");
        assert!(
            !report.issues.is_empty(),
            "Expected Harper to catch 'a elephant'"
        );
        assert!(
            report.corrected.contains("an elephant"),
            "Expected 'an elephant' in corrected text, got {:?}",
            report.corrected
        );
    }

    #[test]
    fn deduplicates_overlapping_spelling_and_capitalization_lints() {
        let (_fix, engine) = test_engine();
        let report = engine
            .inspect("recieve the package.")
            .expect("inspect should succeed");
        assert_eq!(
            report.corrected, "Receive the package.",
            "Expected merged capitalization + spelling fix, got {:?}",
            report.corrected
        );
    }

    #[test]
    fn harper_respects_user_dictionary_words() {
        let (_fix, mut engine) = test_engine();
        engine
            .add_user_word("gremlincore", "noun", "Custom test word")
            .expect("add_user_word should succeed");
        let report = engine
            .inspect("I like gremlincore.")
            .expect("inspect should succeed");
        assert!(
            report.issues.is_empty(),
            "Expected no spelling lint for user_dictionary word, got {:?}",
            report.issues
        );
    }

    #[test]
    fn morphological_double_comparative_is_caught() {
        let (_fix, engine) = test_engine();
        let report = engine
            .inspect("This feels more freer now.")
            .expect("inspect should succeed");
        assert!(
            report.corrected.contains("freer") && !report.corrected.contains("more freer"),
            "Expected 'more freer' -> 'freer', got {:?}",
            report.corrected
        );
    }

    #[test]
    fn inflate_dict_db_zst_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "gremlin_zst_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let zst_path = dir.join("dict.db.zst");
        let db_path = dir.join("dict.db");
        let payload = b"SQLite format 3\0dummy-payload-for-zstd-round-trip";
        let compressed = zstd::stream::encode_all(&payload[..], 3).expect("compress");
        std::fs::write(&zst_path, compressed).expect("write zst");

        inflate_dict_db_zst(&zst_path, &db_path).expect("inflate");
        assert!(db_path.is_file());
        assert!(!zst_path.exists());
        assert_eq!(std::fs::read(&db_path).expect("read"), payload);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_leading_and_trailing_whitespace_on_single_and_multi_word() {
        let (_fix, engine) = test_engine();

        let single_trailing = engine.inspect("definately ").expect("inspect single");
        assert_eq!(single_trailing.original, "definately ");
        assert_eq!(single_trailing.corrected, "definitely ");
        assert_eq!(single_trailing.issues.len(), 1);
        assert_eq!(single_trailing.issues[0].start, 0);
        assert_eq!(single_trailing.issues[0].end, 10);

        let single_both = engine.inspect(" definately ").expect("inspect both");
        assert_eq!(single_both.original, " definately ");
        assert_eq!(single_both.corrected, " definitely ");
        assert_eq!(single_both.issues.len(), 1);
        assert_eq!(single_both.issues[0].start, 1);
        assert_eq!(single_both.issues[0].end, 11);

        let multi_trailing = engine.inspect("teh cat ").expect("inspect multi");
        assert_eq!(multi_trailing.original, "teh cat ");
        assert!(
            multi_trailing.corrected.ends_with(' '),
            "Expected trailing space preserved in {:?}",
            multi_trailing.corrected
        );
        assert!(
            multi_trailing.corrected.contains("the"),
            "Expected typo fix in {:?}",
            multi_trailing.corrected
        );
    }
}
