/*
######################################################
||                                                  ||
||  File:       lexical.rs                          ||
||  Abstract:   SymSpell, SQLite & Harper.          ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use harper_core::{
    linting::{LintGroup, LintKind, Linter, Suggestion},
    parsers::PlainEnglish,
    spell::{FstDictionary, MergedDictionary, MutableDictionary},
    Dialect, DictWordMetadata, Document,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use symspell::{AsciiStringStrategy, SymSpell, SymSpellBuilder, Verbosity};

type PhoneticIndexResult = (HashMap<String, i64>, HashMap<String, Vec<(String, i64)>>);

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DictEntry {
    pub word: String,
    pub pos: String,
    pub ipa: String,
    pub definition: String,
    pub synonyms: String,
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
    db_conn: Mutex<Connection>,
    symspell: SymSpell<AsciiStringStrategy>,
    harper_dict: Arc<MergedDictionary>,
    harper_linter: Mutex<LintGroup>,
    phonetic_index: HashMap<String, Vec<(String, i64)>>,
    word_freqs: HashMap<String, i64>,
    user_words: HashSet<String>,
}

impl LexicalEngine {
    /// Initialize deterministic Tier 1 (SymSpell + SQLite) and Tier 2 (Harper) engines.
    /// Fails loudly if `dict.db` or `frequency_dictionary_en.txt` is missing or empty.
    pub fn new(db_path: PathBuf, freq_path: &Path) -> Result<Self, String> {
        if !db_path.is_file() {
            return Err(format!(
                "Required dictionary database missing at {}. Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin",
                db_path.display()
            ));
        }
        let conn = Connection::open(&db_path)
            .map_err(|e| format!("Failed to open {}: {e}", db_path.display()))?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
            .map_err(|e| {
                format!(
                    "Dictionary database {} failed integrity check: {e}",
                    db_path.display()
                )
            })?;
        if count <= 0 {
            return Err(format!(
                "Dictionary database {} has 0 entries. Rebuild with scripts/app_scripts/build_dict_db.py",
                db_path.display()
            ));
        }

        if !freq_path.is_file() {
            return Err(format!(
                "Required SymSpell frequency dictionary missing at {}. Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin",
                freq_path.display()
            ));
        }

        let mut sym: SymSpell<AsciiStringStrategy> = SymSpellBuilder::default()
            .max_dictionary_edit_distance(2)
            .prefix_length(7)
            .count_threshold(1)
            .build()
            .map_err(|e| format!("Failed to initialize SymSpell: {e}"))?;

        let loaded = sym.load_dictionary(
            freq_path
                .to_str()
                .ok_or_else(|| "Frequency dictionary path is not valid UTF-8".to_string())?,
            0,
            1,
            " ",
        );
        if !loaded {
            return Err(format!(
                "Failed to load frequency dictionary from {}",
                freq_path.display()
            ));
        }

        let (word_freqs, phonetic_index) = Self::build_phonetic_index(freq_path)?;
        let mut user_words = HashSet::new();
        if let Ok(mut stmt) = conn.prepare("SELECT word FROM user_dictionary") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for w in rows.flatten() {
                    user_words.insert(w.trim().to_ascii_lowercase());
                }
            }
        }

        let (harper_dict, mut harper_linter) = build_harper_state(&user_words);
        let warmup = Document::new("Warmup.", &PlainEnglish, &*harper_dict);
        let _ = harper_linter.lint(&warmup);

        Ok(Self {
            db_path,
            db_conn: Mutex::new(conn),
            symspell: sym,
            harper_dict,
            harper_linter: Mutex::new(harper_linter),
            phonetic_index,
            word_freqs,
            user_words,
        })
    }

    fn build_phonetic_index(freq_path: &Path) -> Result<PhoneticIndexResult, String> {
        let raw = fs::read_to_string(freq_path)
            .map_err(|e| format!("Failed to read {}: {e}", freq_path.display()))?;
        let mut word_freqs = HashMap::new();
        let mut phonetic_index: HashMap<String, Vec<(String, i64)>> = HashMap::new();

        for line in raw.trim_start_matches('\u{feff}').lines() {
            let mut parts = line.split_whitespace();
            let Some(word) = parts.next() else { continue };
            let Some(freq_str) = parts.next() else {
                continue;
            };
            let Ok(freq) = freq_str.parse::<i64>() else {
                continue;
            };
            let lower = word.trim_start_matches('\u{feff}').to_ascii_lowercase();
            word_freqs.insert(lower.clone(), freq);

            if lower.len() >= 3 && lower.bytes().all(|b| b.is_ascii_alphabetic()) {
                let skel = phonetic_skeleton(&lower);
                if !skel.is_empty() {
                    phonetic_index.entry(skel).or_default().push((lower, freq));
                }
            }
        }

        for entries in phonetic_index.values_mut() {
            entries.sort_by_key(|a| std::cmp::Reverse(a.1));
            entries.truncate(12);
        }

        Ok((word_freqs, phonetic_index))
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

    /// Deterministic SQLite dictionary lookup (`entries` + `user_dictionary`).
    pub fn lookup_word(&self, word: &str) -> Result<Option<DictEntry>, String> {
        if !self.db_path.is_file() {
            return Err(format!(
                "Dictionary database missing at {}",
                self.db_path.display()
            ));
        }
        let clean = word.trim().to_ascii_lowercase();
        if clean.is_empty() {
            return Ok(None);
        }

        let conn = self
            .db_conn
            .lock()
            .map_err(|_| "Dictionary DB lock poisoned".to_string())?;

        let mut stmt = conn
            .prepare("SELECT word, pos, ipa, definition, synonyms FROM entries WHERE word = ?1")
            .map_err(|e| format!("Failed to prepare dict query: {e}"))?;
        let mut rows = stmt
            .query(params![clean])
            .map_err(|e| format!("Failed to execute dict query: {e}"))?;
        if let Some(row) = rows.next().map_err(|e| format!("Row read error: {e}"))? {
            return Ok(Some(DictEntry {
                word: row.get(0).map_err(|e| e.to_string())?,
                pos: row.get(1).map_err(|e| e.to_string())?,
                ipa: row.get(2).map_err(|e| e.to_string())?,
                definition: row.get(3).map_err(|e| e.to_string())?,
                synonyms: row.get(4).map_err(|e| e.to_string())?,
            }));
        }

        let mut ustmt = conn
            .prepare("SELECT word, pos, definition FROM user_dictionary WHERE word = ?1")
            .map_err(|e| format!("Failed to prepare user_dictionary query: {e}"))?;
        let mut urows = ustmt
            .query(params![clean])
            .map_err(|e| format!("Failed to query user_dictionary: {e}"))?;
        if let Some(row) = urows.next().map_err(|e| format!("Row read error: {e}"))? {
            return Ok(Some(DictEntry {
                word: row.get(0).map_err(|e| e.to_string())?,
                pos: row.get(1).map_err(|e| e.to_string())?,
                ipa: String::new(),
                definition: row.get(2).map_err(|e| e.to_string())?,
                synonyms: String::new(),
            }));
        }

        Ok(None)
    }

    /// Check whether `word` exists in the user's custom `user_dictionary` cache.
    pub fn is_user_word(&self, word: &str) -> Result<bool, String> {
        let clean = word.trim().to_ascii_lowercase();
        Ok(!clean.is_empty() && self.user_words.contains(&clean))
    }

    /// Add a custom word to `user_dictionary` in SQLite and SymSpell frequency dictionary.
    pub fn add_user_word(&mut self, word: &str, pos: &str, definition: &str) -> Result<(), String> {
        let clean = word.trim().to_ascii_lowercase();
        if clean.len() < 2
            || clean.len() > 48
            || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        {
            return Err(format!("Invalid dictionary word: '{word}'"));
        }

        let conn = self
            .db_conn
            .lock()
            .map_err(|_| "Dictionary DB lock poisoned".to_string())?;
        conn.execute(
            "CREATE TABLE IF NOT EXISTS user_dictionary (
                word TEXT PRIMARY KEY,
                pos TEXT NOT NULL DEFAULT 'custom',
                definition TEXT NOT NULL DEFAULT '',
                added_at TEXT NOT NULL DEFAULT (datetime('now'))
            )",
            [],
        )
        .map_err(|e| format!("Failed to ensure user_dictionary table: {e}"))?;
        conn.execute(
            "INSERT OR REPLACE INTO user_dictionary (word, pos, definition) VALUES (?1, ?2, ?3)",
            params![clean, pos, definition],
        )
        .map_err(|e| format!("Failed to insert user word: {e}"))?;

        self.symspell
            .load_dictionary_line(&format!("{clean} 50000"), 0, 1, " ");
        self.user_words.insert(clean.clone());
        let (next_dict, next_linter) = build_harper_state(&self.user_words);
        self.harper_dict = next_dict;
        {
            let mut linter = self
                .harper_linter
                .lock()
                .map_err(|_| "Harper linter lock poisoned".to_string())?;
            *linter = next_linter;
        }
        self.word_freqs.insert(clean.clone(), 50_000);
        let skel = phonetic_skeleton(&clean);
        if !skel.is_empty() {
            let entry = self.phonetic_index.entry(skel).or_default();
            entry.retain(|(w, _)| w != &clean);
            entry.push((clean, 50_000));
            entry.sort_by_key(|a| std::cmp::Reverse(a.1));
            entry.truncate(12);
        }
        Ok(())
    }

    /// Inspect text deterministically: Tier 1 for single words, Tier 2 (Harper) for multi-word text.
    pub fn inspect(&self, text: &str) -> Result<LexicalReport, String> {
        let start = Instant::now();
        let trimmed = text.trim();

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

        if is_single_word {
            return self.inspect_single_word(trimmed, start);
        }

        self.inspect_multi_word(trimmed, start)
    }

    fn inspect_single_word(&self, word: &str, start: Instant) -> Result<LexicalReport, String> {
        let lower = word.to_ascii_lowercase();
        let dict_entry = self.lookup_word(&lower)?;
        if dict_entry.is_some() {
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

        // If exact word exists in SymSpell frequency dictionary, it's valid
        let exact = self.symspell.lookup(&lower, Verbosity::Top, 0);
        if exact.first().map(|s| s.distance == 0).unwrap_or(false) {
            return Ok(LexicalReport {
                skipped_as_noise: false,
                tier_used: 1,
                elapsed_micros: start.elapsed().as_micros(),
                original: word.to_string(),
                corrected: word.to_string(),
                issues: Vec::new(),
                dict_entry: None,
            });
        }

        let candidates = self.rank_spelling_candidates(word, &[]);
        if let Some(best) = candidates.first() {
            if best.to_ascii_lowercase() != lower {
                let issue = LexicalIssue {
                    start: 0,
                    end: word.len(),
                    original: word.to_string(),
                    suggestion: best.clone(),
                    message: format!("Possible typo: did you mean '{}'?", best),
                    kind: "spelling".to_string(),
                    alternatives: candidates.clone(),
                };
                return Ok(LexicalReport {
                    skipped_as_noise: false,
                    tier_used: 1,
                    elapsed_micros: start.elapsed().as_micros(),
                    original: word.to_string(),
                    corrected: best.clone(),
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

    fn inspect_multi_word(&self, text: &str, start: Instant) -> Result<LexicalReport, String> {
        let doc = Document::new(text, &PlainEnglish, &*self.harper_dict);
        let lints = {
            let mut linter = self
                .harper_linter
                .lock()
                .map_err(|_| "Harper linter lock poisoned".to_string())?;
            linter.lint(&doc)
        };

        let chars: Vec<char> = text.chars().collect();
        let mut raw_issues: Vec<(LexicalIssue, bool)> = Vec::new();

        for lint in lints {
            let span = lint.span;
            if span.start >= span.end || span.end > chars.len() {
                continue;
            }
            let orig: String = chars[span.start..span.end].iter().collect();
            let Some(first_sugg) = lint.suggestions.first() else {
                continue;
            };
            let mut replacement: String = match first_sugg {
                Suggestion::ReplaceWith(c) => c.iter().collect(),
                Suggestion::Remove => String::new(),
                Suggestion::InsertAfter(c) => {
                    format!("{orig}{}", c.iter().collect::<String>())
                }
            };
            let mut alternatives: Vec<String> = Vec::new();
            for s in lint.suggestions.iter().take(4) {
                let txt = match s {
                    Suggestion::ReplaceWith(c) => c.iter().collect(),
                    Suggestion::Remove => String::new(),
                    Suggestion::InsertAfter(c) => {
                        format!("{orig}{}", c.iter().collect::<String>())
                    }
                };
                if !alternatives.contains(&txt) {
                    alternatives.push(txt);
                }
            }
            let is_cap = matches!(lint.lint_kind, LintKind::Capitalization)
                || (span.start == 0
                    && replacement
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false)
                    && !orig
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false));
            // Prefer phonetic + frequency re-ranked candidates for single-word spelling lints,
            // unless Harper's suggestion is a case-only capitalization fix (e.g. "monday" -> "Monday").
            let is_case_only_fix = replacement.eq_ignore_ascii_case(&orig) && replacement != orig;
            if matches!(lint.lint_kind, LintKind::Spelling) && !is_case_only_fix {
                let harper_extras: Vec<String> = lint
                    .suggestions
                    .iter()
                    .filter_map(|s| match s {
                        Suggestion::ReplaceWith(c) => Some(c.iter().collect()),
                        _ => None,
                    })
                    .collect();
                let ranked = self.rank_spelling_candidates(&orig, &harper_extras);
                if let Some(best) = ranked.first() {
                    replacement = best.clone();
                    alternatives = ranked;
                } else if orig
                    .chars()
                    .next()
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
                {
                    replacement = capitalize_first(&replacement);
                }
            }
            if replacement == orig {
                continue;
            }
            // Skip spelling lints only if word is explicitly in user_dictionary
            if matches!(lint.lint_kind, LintKind::Spelling)
                && self.is_user_word(&orig).unwrap_or(false)
            {
                continue;
            }
            raw_issues.push((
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
            ));
        }

        // Merge & deduplicate overlapping spans (e.g., SpellCheck + SentenceCapitalization on 0..7)
        raw_issues.sort_by_key(|(i, _)| (i.start, i.end));
        let mut issues: Vec<LexicalIssue> = Vec::new();
        for (issue, is_cap) in raw_issues {
            if let Some(prev) = issues.last_mut() {
                if issue.start < prev.end {
                    // Overlapping span: merge capitalization into spelling fix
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

        // Apply non-overlapping replacements right-to-left to produce `corrected`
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
}

impl LexicalEngine {
    fn rank_spelling_candidates(&self, orig: &str, harper_extras: &[String]) -> Vec<String> {
        let lower = orig.to_ascii_lowercase();
        let orig_skel = phonetic_skeleton(&lower);
        let preserve_cap = orig
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false);

        let mut seen = HashSet::new();
        let mut pool: Vec<String> = Vec::new();

        for s in self
            .symspell
            .lookup(&lower, Verbosity::Top, 2)
            .into_iter()
            .chain(self.symspell.lookup(&lower, Verbosity::All, 2))
        {
            let term = s.term.to_ascii_lowercase();
            if term != lower && !term.is_empty() && seen.insert(term.clone()) {
                pool.push(term);
            }
        }

        if !orig_skel.is_empty() {
            if let Some(phonetic_hits) = self.phonetic_index.get(&orig_skel) {
                for (cand, _) in phonetic_hits {
                    let len_diff = (cand.len() as isize - lower.len() as isize).abs();
                    if cand != &lower
                        && len_diff <= 4
                        && damerau_levenshtein(&lower, cand) <= 4
                        && seen.insert(cand.clone())
                    {
                        pool.push(cand.clone());
                    }
                }
            }
        }

        for extra in harper_extras {
            let term = extra.trim().to_ascii_lowercase();
            if term != lower && !term.is_empty() && seen.insert(term.clone()) {
                pool.push(term);
            }
        }

        let mut scored: Vec<(f64, String)> = pool
            .into_iter()
            .map(|cand| {
                let ed = damerau_levenshtein(&lower, &cand) as f64;
                let cand_skel = phonetic_skeleton(&cand);
                let mut score = ed * 1.8;
                if lower.len() >= 4 && !orig_skel.is_empty() {
                    if cand_skel == orig_skel {
                        score -= 1.35;
                    } else if damerau_levenshtein(&orig_skel, &cand_skel) == 1 {
                        score -= 0.45;
                    }
                    if orig_skel.chars().next() == cand_skel.chars().next() {
                        score -= 0.20;
                    }
                }
                let freq = self.word_freqs.get(&cand).copied().unwrap_or(1).max(1) as f64;
                score -= 0.07 * (freq + 1.0).ln();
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

fn phonetic_skeleton(word: &str) -> String {
    let clean: String = word
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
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
    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in dp.iter_mut().enumerate().take(n + 1) {
        row[0] = i;
    }
    for (j, cell) in dp[0].iter_mut().enumerate().take(m + 1) {
        *cell = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            let mut best = (dp[i - 1][j] + 1)
                .min(dp[i][j - 1] + 1)
                .min(dp[i - 1][j - 1] + cost);
            if i > 1
                && j > 1
                && a_chars[i - 1] == b_chars[j - 2]
                && a_chars[i - 2] == b_chars[j - 1]
            {
                best = best.min(dp[i - 2][j - 2] + 1);
            }
            dp[i][j] = best;
        }
    }
    dp[n][m]
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{resolve_dict_db_path, resolve_frequency_dict_path};

    fn test_engine() -> LexicalEngine {
        LexicalEngine::new(resolve_dict_db_path(), &resolve_frequency_dict_path())
            .expect("lexical engine should initialize")
    }

    #[test]
    fn tier1_single_word_typo_and_latency() {
        let engine = test_engine();
        let _ = engine.inspect("warmup");
        let report = engine
            .inspect("definately")
            .expect("inspect should succeed");
        assert!(!report.skipped_as_noise);
        assert_eq!(report.tier_used, 1);
        assert_eq!(report.corrected, "definitely");
        assert!(!report.issues.is_empty());
        assert!(
            report.elapsed_micros < 5_000,
            "Tier 1 lookup took {} us",
            report.elapsed_micros
        );
    }

    #[test]
    fn tier1_sqlite_dict_lookup() {
        let engine = test_engine();
        let entry = engine
            .lookup_word("gremlin")
            .expect("lookup should succeed")
            .expect("gremlin should exist in dict.db");
        assert_eq!(entry.pos, "noun");
        assert!(entry.definition.contains("sprite"));
    }

    #[test]
    fn tier2_multi_word_grammar_and_spelling() {
        let engine = test_engine();
        // Warm up harper-core lazy tables once (simulating daemon startup)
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
        assert!(LexicalEngine::is_noise_or_code(
            r#"fn main() { println!("hi"); }"#
        ));
        assert!(LexicalEngine::is_noise_or_code(r#"{"key": "value"}"#));
        assert!(!LexicalEngine::is_noise_or_code("I recieve teh message."));
    }

    #[test]
    fn deduplicates_overlapping_spelling_and_capitalization_lints() {
        let engine = test_engine();
        let report = engine
            .inspect("grammer fixes are kinda spotty.")
            .expect("inspect should succeed");
        let first_word_issues: Vec<_> = report.issues.iter().filter(|i| i.start == 0).collect();
        assert_eq!(
            first_word_issues.len(),
            1,
            "Expected 1 merged issue at span 0"
        );
        assert!(
            first_word_issues[0]
                .suggestion
                .eq_ignore_ascii_case("grammar"),
            "Unexpected suggestion: {}",
            first_word_issues[0].suggestion
        );
    }

    #[test]
    fn phonetic_misspellings_rank_accurately() {
        let engine = test_engine();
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
        let engine = test_engine();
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
            "Expected proper noun 'Monday' capitalization, got {:?}",
            report.corrected
        );
    }

    #[test]
    fn harper_catches_article_and_grammar_errors() {
        let engine = test_engine();
        let _ = engine.inspect("Warmup sentence.");
        let report = engine
            .inspect("This is an test.")
            .expect("inspect should succeed");
        assert_eq!(report.tier_used, 2);
        assert!(
            report.corrected.contains("a test"),
            "Expected 'a test' in corrected text, got {:?}",
            report.corrected
        );
    }

    #[test]
    fn harper_respects_user_dictionary_words() {
        let mut words = HashSet::new();
        words.insert("zorblaxian".to_string());
        let (dict, mut linter) = build_harper_state(&words);
        let doc = Document::new("The zorblaxian module works.", &PlainEnglish, &*dict);
        let lints = linter.lint(&doc);
        let spelling_lints: Vec<_> = lints
            .into_iter()
            .filter(|l| matches!(l.lint_kind, LintKind::Spelling))
            .collect();
        assert!(
            spelling_lints.is_empty(),
            "Expected custom user word to suppress spelling lints, got {:?}",
            spelling_lints
                .iter()
                .map(|l| l.message.clone())
                .collect::<Vec<_>>()
        );
    }
}
