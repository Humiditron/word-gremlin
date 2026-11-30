use harper_core::{
    linting::{LintGroup, LintGroupConfig, Linter},
    parsers::PlainEnglish,
    Document, FstDictionary,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use symspell::{AsciiStringStrategy, SymSpell, SymSpellBuilder, Verbosity};

thread_local! {
    static THREAD_LINTER: RefCell<Option<LintGroup<Arc<FstDictionary>>>> = const { RefCell::new(None) };
}

fn with_linter<R>(
    dict: &Arc<FstDictionary>,
    f: impl FnOnce(&mut LintGroup<Arc<FstDictionary>>) -> R,
) -> R {
    THREAD_LINTER.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let linter = borrow.get_or_insert_with(|| LintGroup::new(LintGroupConfig::default(), dict.clone()));
        f(linter)
    })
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
    symspell: SymSpell<AsciiStringStrategy>,
    harper_dict: Arc<FstDictionary>,
}

impl LexicalEngine {
    /// Initialize deterministic Tier 1 (SymSpell + SQLite) and Tier 2 (Harper) engines.
    /// Fails loudly if `dict.db` or `frequency_dictionary_en.txt` is missing or empty.
    pub fn new(db_path: PathBuf, freq_path: &Path) -> Result<Self, String> {
        if !db_path.is_file() {
            return Err(format!(
                "Required dictionary database missing at {}. Run: python scripts/build_dict_db.py --out-dir .word-gremlin",
                db_path.display()
            ));
        }
        let conn = Connection::open(&db_path)
            .map_err(|e| format!("Failed to open {}: {e}", db_path.display()))?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
            .map_err(|e| format!("Dictionary database {} failed integrity check: {e}", db_path.display()))?;
        if count <= 0 {
            return Err(format!(
                "Dictionary database {} has 0 entries. Rebuild with scripts/build_dict_db.py",
                db_path.display()
            ));
        }

        if !freq_path.is_file() {
            return Err(format!(
                "Required SymSpell frequency dictionary missing at {}. Run: python scripts/build_dict_db.py --out-dir .word-gremlin",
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

        let harper_dict = FstDictionary::curated();
        let warmup = Document::new_curated("Warmup.", &PlainEnglish);
        let _ = with_linter(&harper_dict, |linter| linter.lint(&warmup));

        Ok(Self {
            db_path,
            symspell: sym,
            harper_dict,
        })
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
            || (trimmed.len() >= 3 && trimmed.as_bytes()[1] == b':' && trimmed.as_bytes()[2] == b'\\')
        {
            return true;
        }

        if (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            return true;
        }

        let code_markers = [
            "=>", "::", "fn ", "let ", "const ", "import ", "export ", "#include", "println!",
            "console.log", "SELECT ", "CREATE TABLE", "def ", "return ", "});", "</",
        ];
        if code_markers.iter().any(|m| trimmed.contains(m)) {
            return true;
        }

        let total_chars = trimmed.chars().count();
        let symbol_chars = trimmed
            .chars()
            .filter(|c| matches!(c, '{' | '}' | '[' | ']' | '<' | '>' | ';' | '=' | '|' | '\\' | '/' | '$' | '@'))
            .count();
        if total_chars > 0 && (symbol_chars * 100 / total_chars) > 15 {
            return true;
        }

        false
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

        let conn = Connection::open(&self.db_path)
            .map_err(|e| format!("Failed to open {}: {e}", self.db_path.display()))?;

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

    /// Add a custom word to `user_dictionary` in SQLite and SymSpell frequency dictionary.
    pub fn add_user_word(&mut self, word: &str, pos: &str, definition: &str) -> Result<(), String> {
        let clean = word.trim().to_ascii_lowercase();
        if clean.len() < 2
            || clean.len() > 48
            || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        {
            return Err(format!("Invalid dictionary word: '{word}'"));
        }

        let conn = Connection::open(&self.db_path)
            .map_err(|e| format!("Failed to open {}: {e}", self.db_path.display()))?;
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

        self.symspell.load_dictionary_line(&format!("{clean} 50000"), 0, 1, " ");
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

        // Check SymSpell first
        let suggestions = self.symspell.lookup(&lower, Verbosity::Top, 2);
        if let Some(best) = suggestions.first() {
            if best.distance == 0 {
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
            if best.term != lower {
                let issue = LexicalIssue {
                    start: 0,
                    end: word.len(),
                    original: word.to_string(),
                    suggestion: best.term.clone(),
                    message: format!("Possible typo: did you mean '{}'?", best.term),
                    kind: "spelling".to_string(),
                };
                return Ok(LexicalReport {
                    skipped_as_noise: false,
                    tier_used: 1,
                    elapsed_micros: start.elapsed().as_micros(),
                    original: word.to_string(),
                    corrected: best.term.clone(),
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
        let doc = Document::new_curated(text, &PlainEnglish);
        let lints = with_linter(&self.harper_dict, |linter| linter.lint(&doc));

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
                harper_core::linting::Suggestion::ReplaceWith(c) => c.iter().collect(),
                harper_core::linting::Suggestion::Remove => String::new(),
                harper_core::linting::Suggestion::InsertAfter(c) => {
                    format!("{orig}{}", c.iter().collect::<String>())
                }
            };
            let is_cap = matches!(
                lint.lint_kind,
                harper_core::linting::LintKind::Capitalization
            ) || (span.start == 0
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
            // Prefer SymSpell high-frequency English suggestion for single-word spelling lints
            if matches!(lint.lint_kind, harper_core::linting::LintKind::Spelling) {
                let sym_suggs = self
                    .symspell
                    .lookup(&orig.to_ascii_lowercase(), Verbosity::Top, 2);
                if let Some(best) = sym_suggs.first() {
                    if best.distance > 0 && best.distance <= 2 {
                        replacement = best.term.clone();
                    }
                }
                if orig.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) {
                    replacement = capitalize_first(&replacement);
                }
            }
            if replacement == orig {
                continue;
            }
            // Skip if word is in user_dictionary
            if let Ok(Some(_)) = self.lookup_word(&orig) {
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
                    } else if prev.kind == "capitalization" && issue.kind == "spelling" {
                        prev.suggestion = capitalize_first(&issue.suggestion);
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
        let report = engine.inspect("definately").expect("inspect should succeed");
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
        assert!(report.corrected.contains("the"));
        assert!(
            report.elapsed_micros < 15_000,
            "Tier 2 inspect took {} us",
            report.elapsed_micros
        );
    }

    #[test]
    fn noise_and_code_filter_rejects_code_and_urls() {
        assert!(LexicalEngine::is_noise_or_code("https://example.com/foo"));
        assert!(LexicalEngine::is_noise_or_code(r#"fn main() { println!("hi"); }"#));
        assert!(LexicalEngine::is_noise_or_code(r#"{"key": "value"}"#));
        assert!(!LexicalEngine::is_noise_or_code("I recieve teh message."));
    }

    #[test]
    fn deduplicates_overlapping_spelling_and_capitalization_lints() {
        let engine = test_engine();
        let report = engine
            .inspect("grammer fixes are kinda spotty.")
            .expect("inspect should succeed");
        let first_word_issues: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.start == 0)
            .collect();
        assert_eq!(first_word_issues.len(), 1, "Expected 1 merged issue at span 0");
        assert!(
            first_word_issues[0].suggestion.eq_ignore_ascii_case("grammar"),
            "Unexpected suggestion: {}",
            first_word_issues[0].suggestion
        );
    }
}
