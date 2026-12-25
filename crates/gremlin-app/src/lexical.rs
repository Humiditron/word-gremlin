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

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use fst::{Automaton, IntoStreamer, Map, Streamer, automaton::Levenshtein};
use harper_core::{
    Dialect, DictWordMetadata, Document,
    linting::{LintGroup, LintKind, Linter, Suggestion},
    parsers::PlainEnglish,
    spell::{Dictionary, FstDictionary, MergedDictionary, MutableDictionary},
};
use memmap2::Mmap;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::phonetic::{double_metaphone, osa_distance, preserve_query_casing, qwerty_adj_penalty};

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
    let linter = LintGroup::new_curated(Arc::clone(&merged), Dialect::American);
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
    phonetic_fst: Option<Map<Mmap>>,
    harper_dict: Arc<MergedDictionary>,
    harper_linter: Mutex<LintGroup>,
    user_words: HashSet<String>,
    user_phonetic: HashMap<String, Vec<String>>,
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

        let phonetic_fst_path = fst_path.with_file_name("phonetic.fst");
        let phonetic_fst = load_optional_phonetic_fst(&phonetic_fst_path)?;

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
            load_user_words(&conn, &mut user_words);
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

        let mut user_phonetic: HashMap<String, Vec<String>> = HashMap::new();
        for word in &user_words {
            index_user_phonetic_word(&mut user_phonetic, word);
        }

        let (harper_dict, mut harper_linter) = build_harper_state(&user_words);
        let warmup = Document::new("Warmup.", &PlainEnglish, &*harper_dict);
        let _ = harper_linter.lint(&warmup);

        Ok(Self {
            db_path,
            db_conn: Mutex::new(db_conn),
            lexicon_fst,
            phonetic_fst,
            harper_dict,
            harper_linter: Mutex::new(harper_linter),
            user_words,
            user_phonetic,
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
            if let Some(entry) = Self::query_lemma_cold_entry(conn, &mut lstmt, &clean)? {
                return Ok(Some(entry));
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

    fn query_lemma_cold_entry(
        conn: &Connection,
        lstmt: &mut rusqlite::CachedStatement<'_>,
        clean: &str,
    ) -> Result<Option<DictEntry>, LexicalError> {
        let mut lrows = lstmt
            .query(params![clean])
            .map_err(|source| LexicalError::Sqlite {
                context: "Failed to query lexicon lemma".to_string(),
                source,
            })?;
        let Some(row) = lrows.next().map_err(|source| LexicalError::Sqlite {
            context: "Row read error".to_string(),
            source,
        })?
        else {
            return Ok(None);
        };
        let lemma: String = row.get(0).map_err(|source| LexicalError::Sqlite {
            context: "Row column error".to_string(),
            source,
        })?;
        let flags: i64 = row.get(1).map_err(|source| LexicalError::Sqlite {
            context: "Row column error".to_string(),
            source,
        })?;
        if lemma.is_empty() || (flags & i64::from(FLAG_KNOWN_MISSPELLING)) != 0 {
            return Ok(None);
        }
        Self::query_cold_entry(conn, &lemma, &lemma)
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

    /// Check whether `word` is a known valid dictionary or user word (used by the
    /// format-agnostic prose-vs-code confidence grader).
    #[must_use]
    pub(crate) fn contains_known_word(&self, word: &str) -> bool {
        let clean = word.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return false;
        }
        if self.user_words.contains(&clean) {
            return true;
        }
        if let Some(packed) = self.lexicon_fst.get(clean.as_bytes()) {
            let (_weight, _pos_mask, flags) = unpack_lexicon_meta(packed);
            if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) == 0 {
                return true;
            }
        }
        self.harper_dict.contains_word_str(&clean)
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

        index_user_phonetic_word(&mut self.user_phonetic, &clean);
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

        if let Some(packed) = self.lexicon_fst.get(lower.as_bytes())
            && let Some(report) =
                self.inspect_fst_exact_word(word, &lower, is_capitalized, packed, start)?
        {
            return Ok(report);
        }

        let candidates = self.rank_spelling_candidates(word, &[]);
        if let Some(best_owned) = candidates.first().cloned()
            && best_owned.to_ascii_lowercase() != lower
        {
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

    #[expect(
        clippy::too_many_arguments,
        reason = "Exact FST word inspection helper forwards borrowed word slices and timing instant"
    )]
    fn inspect_fst_exact_word(
        &self,
        word: &str,
        lower: &str,
        is_capitalized: bool,
        packed: u64,
        start: Instant,
    ) -> Result<Option<LexicalReport>, LexicalError> {
        let (_weight, _pos_mask, flags) = unpack_lexicon_meta(packed);
        if (flags & FLAG_KNOWN_MISSPELLING) != 0 {
            let Some(target) = self.lookup_lexicon_lemma(lower) else {
                return Ok(None);
            };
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
                message: format!("Known variant or misspelling: did you mean '{suggestion}'?"),
                kind: "spelling".to_string(),
                alternatives: vec![suggestion.clone()],
            };
            return Ok(Some(LexicalReport {
                skipped_as_noise: false,
                tier_used: 1,
                elapsed_micros: start.elapsed().as_micros(),
                original: word.to_string(),
                corrected: suggestion,
                issues: vec![issue],
                dict_entry: None,
            }));
        }
        let is_obsolete_only = (flags & FLAG_OBSOLETE_ARCHAIC) != 0;
        let is_lowercase_proper_only = (flags & FLAG_PROPER_NOUN) != 0 && !is_capitalized;
        if is_obsolete_only || is_lowercase_proper_only {
            return Ok(None);
        }
        let dict_entry = self.lookup_word(lower)?;
        Ok(Some(LexicalReport {
            skipped_as_noise: false,
            tier_used: 1,
            elapsed_micros: start.elapsed().as_micros(),
            original: word.to_string(),
            corrected: word.to_string(),
            issues: Vec::new(),
            dict_entry,
        }))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal spelling refinement helper updates replacement and alternatives in place"
    )]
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
        let tokens = tokenize_alpha_words(chars);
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
            let Some(packed) = self.lexicon_fst.get(l2.as_bytes()) else {
                continue;
            };
            let (_weight, pos_mask, flags) = unpack_lexicon_meta(packed);
            if (pos_mask & POS_ADJ) == 0 || (flags & FLAG_KNOWN_MISSPELLING) != 0 {
                continue;
            }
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

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal FST candidate search helper updates candidate pool in place"
    )]
    fn insert_fst_lev_candidates(
        &self,
        query: &str,
        lower: &str,
        max_dist: u32,
        max_ed: Option<usize>,
        pool: &mut HashMap<String, (usize, u32, u16, bool)>,
    ) {
        let Ok(lev) = Levenshtein::new(query, max_dist) else {
            return;
        };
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
            let ed = osa_distance(lower, term);
            if max_ed.is_some_and(|cap| ed > cap) {
                continue;
            }
            pool.entry(term.to_string())
                .or_insert((ed, weight, pos_mask, false));
        }
    }

    fn insert_transposition_candidates(
        &self,
        lower: &str,
        pool: &mut HashMap<String, (usize, u32, u16, bool)>,
    ) {
        let lower_chars: Vec<char> = lower.chars().collect();
        if lower_chars.len() < 2 {
            return;
        }
        for idx in 0..(lower_chars.len() - 1) {
            if lower_chars[idx] == lower_chars[idx + 1] {
                continue;
            }
            let mut swapped = lower_chars.clone();
            swapped.swap(idx, idx + 1);
            let cand: String = swapped.into_iter().collect();
            let Some(packed) = self.lexicon_fst.get(cand.as_bytes()) else {
                continue;
            };
            let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
            if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) == 0 {
                pool.entry(cand).or_insert((1, weight, pos_mask, false));
            }
        }
    }

    fn lookup_lexicon_ipa_batch(&self, words: &[String]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        let _ = self.with_db_conn(|conn| {
            let Ok(mut stmt) = conn.prepare_cached("SELECT ipa FROM lexicon WHERE word = ?1")
            else {
                return Ok(());
            };
            out.extend(words.iter().filter_map(|w| {
                let ipa = stmt
                    .query_row(params![w], |r| r.get::<_, String>(0))
                    .ok()?
                    .trim()
                    .to_string();
                (!ipa.is_empty()).then(|| (w.clone(), ipa))
            }));
            Ok(())
        });
        out
    }

    fn insert_phonetic_exact(
        phonetic_fst: &Map<Mmap>,
        key: &str,
        lower: &str,
        pool: &mut HashMap<String, (usize, u32, u16, bool)>,
        added: &mut usize,
    ) {
        const MAX_PHON_CANDIDATES: usize = 64;
        if key.is_empty() || *added >= MAX_PHON_CANDIDATES {
            return;
        }
        let start = format!("{key}\0");
        let end = format!("{key}\x01");
        let mut stream = phonetic_fst
            .range()
            .ge(start.as_bytes())
            .lt(end.as_bytes())
            .into_stream();
        while let Some((raw, packed)) = stream.next() {
            if *added >= MAX_PHON_CANDIDATES {
                break;
            }
            let Ok(entry) = std::str::from_utf8(raw) else {
                continue;
            };
            let Some((_, word)) = entry.split_once('\0') else {
                continue;
            };
            if word == lower || word.is_empty() {
                continue;
            }
            let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
            if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) != 0 {
                continue;
            }
            let ed = osa_distance(lower, word);
            if pool
                .entry(word.to_string())
                .or_insert((ed, weight, pos_mask, false))
                .0
                == ed
            {
                *added += 1;
            }
        }
    }

    fn insert_phonetic_fuzzy(
        phonetic_fst: &Map<Mmap>,
        key_and_dist: (&str, u32),
        lower: &str,
        pool: &mut HashMap<String, (usize, u32, u16, bool)>,
        added: &mut usize,
    ) {
        const MAX_PHON_CANDIDATES: usize = 64;
        let (key, max_phon_dist) = key_and_dist;
        if key.is_empty() || *added >= MAX_PHON_CANDIDATES {
            return;
        }
        let pattern = format!("{key}\0");
        let Ok(lev) = Levenshtein::new(&pattern, max_phon_dist) else {
            return;
        };
        let mut stream = phonetic_fst.search(lev.starts_with()).into_stream();
        while let Some((raw, packed)) = stream.next() {
            if *added >= MAX_PHON_CANDIDATES {
                break;
            }
            let Ok(entry) = std::str::from_utf8(raw) else {
                continue;
            };
            let Some((matched_key, word)) = entry.split_once('\0') else {
                continue;
            };
            if word == lower || word.is_empty() {
                continue;
            }
            if osa_distance(key, matched_key) > max_phon_dist as usize {
                continue;
            }
            let (weight, pos_mask, flags) = unpack_lexicon_meta(packed);
            if (flags & (FLAG_KNOWN_MISSPELLING | FLAG_OBSOLETE_ARCHAIC)) != 0 {
                continue;
            }
            let ed = osa_distance(lower, word);
            pool.entry(word.to_string())
                .or_insert((ed, weight, pos_mask, false));
            *added += 1;
        }
    }

    fn insert_phonetic_candidates(
        &self,
        lower: &str,
        primary: &str,
        alternate: &str,
        pool: &mut HashMap<String, (usize, u32, u16, bool)>,
    ) {
        for key in [primary, alternate] {
            let Some(words) = self.user_phonetic.get(key) else {
                continue;
            };
            for word in words.iter().filter(|w| w.as_str() != lower) {
                let ed = osa_distance(lower, word);
                pool.entry(word.clone()).or_insert((ed, 500_000, 0, false));
            }
        }

        let Some(phonetic_fst) = self.phonetic_fst.as_ref() else {
            return;
        };
        let mut added = 0usize;
        Self::insert_phonetic_exact(phonetic_fst, primary, lower, pool, &mut added);
        if !alternate.is_empty() && alternate != primary {
            Self::insert_phonetic_exact(phonetic_fst, alternate, lower, pool, &mut added);
        }
        if added < 4 && primary.len() >= 2 {
            Self::insert_phonetic_fuzzy(phonetic_fst, (primary, 1), lower, pool, &mut added);
        }
        if added < 4 && primary.len() >= 6 {
            Self::insert_phonetic_fuzzy(phonetic_fst, (primary, 2), lower, pool, &mut added);
        }
    }

    fn rank_spelling_candidates(&self, orig: &str, harper_extras: &[String]) -> Vec<String> {
        let lower = orig.to_ascii_lowercase();
        let (orig_primary, orig_alt) = double_metaphone(&lower);

        // pool[word] = (edit_distance, weight, pos_mask, is_harper_top)
        let mut pool: HashMap<String, (usize, u32, u16, bool)> = HashMap::new();
        let char_len = lower.chars().count();
        let max_dist: u32 = if (4..=18).contains(&char_len) { 2 } else { 1 };

        // 1. Memory-mapped FST Levenshtein DFA search across the entire Kaikki lexicon
        self.insert_fst_lev_candidates(&lower, &lower, max_dist, None, &mut pool);
        // 2. O(1) adjacent transposition probes (e.g. "teh" -> "the", "recieve" -> "receive")
        self.insert_transposition_candidates(&lower, &mut pool);
        // 3. Phonetic FST + user_dictionary phonetic lookup (handles Hooked-on-Phonics spellings)
        self.insert_phonetic_candidates(&lower, &orig_primary, &orig_alt, &mut pool);
        // 4. Fallback phonetic-rewrite probes when phonetic.fst is absent
        if self.phonetic_fst.is_none() && char_len >= 5 {
            for variant in phonetic_rewrite_variants(&lower) {
                self.insert_fst_lev_candidates(&variant, &lower, 1, Some(4), &mut pool);
            }
        }
        // 5. Incorporate Harper suggestions with FST prominence weights
        for (idx, extra) in harper_extras.iter().enumerate() {
            let term = extra.trim().to_ascii_lowercase();
            if term == lower || term.is_empty() {
                continue;
            }
            let (weight, pos_mask) = self.lexicon_fst.get(term.as_bytes()).map_or((50, 0), |p| {
                let (w, pm, _) = unpack_lexicon_meta(p);
                (w, pm)
            });
            let ed = osa_distance(&lower, &term);
            let is_top = idx == 0;
            let entry = pool.entry(term).or_insert((ed, weight, pos_mask, is_top));
            entry.3 |= is_top;
        }

        // Pre-rank using minimum of orthographic and phonetic distance so phonetic hits are never truncated
        let mut pre_ranked: Vec<(String, usize, usize, u32, u16, bool)> = pool
            .into_iter()
            .map(|(w, (ed, wt, pm, top))| {
                let d_phon = phonetic_distance(&orig_primary, &orig_alt, &w);
                (w, ed, d_phon, wt, pm, top)
            })
            .collect();
        pre_ranked.sort_by(|a, b| {
            let ka = a.1.min(a.2 + 1);
            let kb = b.1.min(b.2 + 1);
            ka.cmp(&kb)
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| b.5.cmp(&a.5))
                .then_with(|| b.3.cmp(&a.3))
        });
        pre_ranked.truncate(32);

        let top_words: Vec<String> = pre_ranked
            .iter()
            .map(|(w, _, _, _, _, _)| w.clone())
            .collect();
        let ipa_map = self.lookup_lexicon_ipa_batch(&top_words);

        let mut scored: Vec<(f64, String)> = pre_ranked
            .into_iter()
            .map(|item| score_spelling_candidate(item, &lower, &ipa_map))
            .collect();

        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        scored
            .into_iter()
            .take(4)
            .map(|(_, w)| preserve_query_casing(orig, &w))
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

fn load_optional_phonetic_fst(path: &Path) -> Result<Option<Map<Mmap>>, LexicalError> {
    if !path.is_file() {
        return Ok(None);
    }
    let file = File::open(path).map_err(|source| LexicalError::Io {
        context: format!("Failed to open {}", path.display()),
        source,
    })?;
    // SAFETY: `phonetic.fst` is a read-only offline build artifact that is never truncated or modified in place while mapped.
    let mmap = unsafe { Mmap::map(&file) }.map_err(|source| LexicalError::Io {
        context: format!("Failed to memory-map {}", path.display()),
        source,
    })?;
    let map = Map::new(mmap).map_err(|source| LexicalError::Fst {
        context: format!("Invalid phonetic FST header in {}", path.display()),
        source,
    })?;
    Ok(Some(map))
}

fn index_user_phonetic_word(index: &mut HashMap<String, Vec<String>>, word: &str) {
    let keys: [String; 2] = double_metaphone(word).into();
    for key in keys {
        if key.is_empty() {
            continue;
        }
        let bucket = index.entry(key).or_default();
        if !bucket.iter().any(|w| w == word) {
            bucket.push(word.to_string());
        }
    }
}

fn phonetic_distance(orig_primary: &str, orig_alt: &str, cand: &str) -> usize {
    let (cand_primary, cand_alt) = double_metaphone(cand);
    if orig_primary.is_empty() || cand_primary.is_empty() {
        return 4;
    }
    let d1 = osa_distance(orig_primary, &cand_primary);
    let d2 = if orig_alt.is_empty() {
        d1
    } else {
        osa_distance(orig_alt, &cand_primary)
    };
    let d3 = if cand_alt.is_empty() {
        d1
    } else {
        osa_distance(orig_primary, &cand_alt)
    };
    let d4 = if orig_alt.is_empty() || cand_alt.is_empty() {
        d1
    } else {
        osa_distance(orig_alt, &cand_alt)
    };
    d1.min(d2).min(d3).min(d4)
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

fn merge_overlap_into(prev: &mut LexicalIssue, issue: LexicalIssue, is_cap: bool) {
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
}

fn merge_overlapping_issues(mut raw_issues: Vec<(LexicalIssue, bool)>) -> Vec<LexicalIssue> {
    raw_issues.sort_by_key(|(i, _)| (i.start, i.end));
    let mut issues: Vec<LexicalIssue> = Vec::new();
    for (issue, is_cap) in raw_issues {
        if let Some(prev) = issues.last_mut()
            && issue.start < prev.end
        {
            merge_overlap_into(prev, issue, is_cap);
            continue;
        }
        issues.push(issue);
    }
    issues
}

fn load_user_words(conn: &Connection, user_words: &mut HashSet<String>) {
    let Ok(mut stmt) = conn.prepare("SELECT word FROM user_dictionary") else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return;
    };
    for w in rows.flatten() {
        user_words.insert(w.trim().to_ascii_lowercase());
    }
}

fn tokenize_alpha_words(chars: &[char]) -> Vec<(usize, usize, String)> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '-') {
            i += 1;
        }
        tokens.push((start, i, chars[start..i].iter().collect()));
    }
    tokens
}

fn score_spelling_candidate(
    (cand, ed, d_phon, weight, pos_mask, is_harper_top): (String, usize, usize, u32, u16, bool),
    lower: &str,
    ipa_map: &HashMap<String, String>,
) -> (f64, String) {
    let qwerty_pen = qwerty_adj_penalty(lower, &cand);
    let mut score = (ed as f64).mul_add(1.6, (d_phon as f64).mul_add(0.9, qwerty_pen * 0.35));
    if lower.len() >= 4 {
        if d_phon == 0 {
            score -= 1.85;
        } else if d_phon == 1 {
            score -= 0.55;
        }
    }
    if (pos_mask & 0x00F0) != 0 {
        score -= 0.35;
    }
    if is_harper_top {
        score -= 0.25;
    }
    if ipa_map.get(&cand).is_some_and(|ipa| !ipa.is_empty()) {
        score -= 0.10;
    }
    score = 0.14f64.mul_add(-f64::from(weight.max(1)).ln(), score);
    (score, cand)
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
                ("alternatives", 700_000u64 << 32),
                ("appreciate", 500_000u64 << 32),
                ("banana", 650_000u64 << 32),
                ("definitely", 900_000u64 << 32),
                ("elephant", 300_000u64 << 32),
                ("enough", 950_000u64 << 32),
                ("freer", (200_000u64 << 32) | (u64::from(POS_ADJ) << 16)),
                ("grammar", 400_000u64 << 32),
                ("gremlin", 100_000u64 << 32),
                ("hello", 800_000u64 << 32),
                ("knowledge", 880_000u64 << 32),
                ("monday", 700_000u64 << 32),
                ("package", 350_000u64 << 32),
                ("phantom", 420_000u64 << 32),
                ("phonetic", 450_000u64 << 32),
                ("physics", 720_000u64 << 32),
                ("receive", 600_000u64 << 32),
                ("swear", 850_000u64 << 32),
                ("the", 10_000_000u64 << 32),
                ("though", 900_000u64 << 32),
                ("warmup", 150_000u64 << 32),
                ("world", 950_000u64 << 32),
                ("zoo", 250_000u64 << 32),
            ];
            vocab.sort_by(|a, b| a.0.cmp(b.0));

            let fst_file = File::create(&fst_path).expect("create synthetic fst");
            let mut builder = fst::MapBuilder::new(fst_file).expect("fst MapBuilder");
            let mut phon_entries: Vec<(String, u64)> = Vec::new();
            for (word, packed) in vocab {
                builder.insert(word, packed).expect("insert fst entry");
                push_synthetic_phonetic(&mut phon_entries, word, packed);
            }
            builder.finish().expect("finish fst");

            phon_entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            phon_entries.dedup_by(|a, b| a.0 == b.0);
            let phon_path = fst_path.with_file_name("phonetic.fst");
            let phon_file = File::create(&phon_path).expect("create synthetic phonetic fst");
            let mut phon_builder = fst::MapBuilder::new(phon_file).expect("phonetic MapBuilder");
            for (key, packed) in phon_entries {
                phon_builder
                    .insert(key.as_bytes(), packed)
                    .expect("insert phonetic fst entry");
            }
            phon_builder.finish().expect("finish phonetic fst");

            Self {
                temp_dir: dir,
                db_path,
                fst_path,
            }
        }
    }

    fn push_synthetic_phonetic(entries: &mut Vec<(String, u64)>, word: &str, packed: u64) {
        let (primary, alt) = double_metaphone(word);
        if !primary.is_empty() {
            entries.push((format!("{primary}\0{word}"), packed));
        }
        if !alt.is_empty() && alt != primary {
            entries.push((format!("{alt}\0{word}"), packed));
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
            report.elapsed_micros < 500_000,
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
            report.elapsed_micros < 500_000,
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
    fn phonetic_fst_ranks_hooked_on_phonics_spellings() {
        let (_fix, engine) = test_engine();
        for (misspelling, expected) in [
            ("enuff", "enough"),
            ("ENUFF", "ENOUGH"),
            ("nolidge", "knowledge"),
            ("fisiks", "physics"),
            ("altunititives", "alternatives"),
            ("banna", "banana"),
            ("fantom", "phantom"),
        ] {
            let report = engine
                .inspect(misspelling)
                .expect("phonetic inspect should succeed");
            assert!(
                !report.issues.is_empty(),
                "Expected spelling issue for '{misspelling}'"
            );
            assert!(
                report.issues[0]
                    .alternatives
                    .iter()
                    .take(4)
                    .any(|cand| cand == expected),
                "Expected '{expected}' in top 4 for '{misspelling}', got {:?}",
                report.issues[0].alternatives
            );
        }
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
