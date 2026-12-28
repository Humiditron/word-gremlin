/*
######################################################
||                                                  ||
||  File:       main.rs                             ||
||  Abstract:   Built-in stdio MCP tools server.    ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Built-in Word Gremlin stdio MCP server for web, shell, and file tools.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]
#![warn(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};

pub mod weather;

/// Errors returned by built-in `gremlin-mcp-tools` handlers.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ToolError {
    /// Invalid or missing tool argument.
    #[error("{0}")]
    InvalidInput(String),
    /// Path traversal outside the allowed notes directory was rejected.
    #[error("{0}")]
    PathTraversal(String),
    /// Web-backed tool was invoked while `allow_web` is disabled.
    #[error("Web lookup is disabled (mcp.allow_web = false in config.default.json)")]
    WebDisabled,
    /// Filesystem I/O failure.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// SQLite database failure.
    #[error("{context}: {source}")]
    Sqlite {
        context: String,
        #[source]
        source: rusqlite::Error,
    },
    /// HTTP client or upstream API failure.
    #[error("{0}")]
    Http(String),
    /// JSON or response parsing failure.
    #[error("{0}")]
    Parse(String),
}

#[derive(Debug, Clone)]
pub struct ToolContext {
    pub data_dir: PathBuf,
    pub allow_web: bool,
}

impl ToolContext {
    /// Creates a [`ToolContext`] rooted at `data_dir` with optional `allow_web` gating.
    #[must_use]
    pub const fn new(data_dir: PathBuf, allow_web: bool) -> Self {
        Self {
            data_dir,
            allow_web,
        }
    }

    /// Returns the path to `dict.db` inside `self.data_dir`.
    #[must_use]
    pub fn dict_db_path(&self) -> PathBuf {
        self.data_dir.join("dict.db")
    }

    /// Returns the path to the `notes/` subdirectory inside `self.data_dir`.
    #[must_use]
    pub fn notes_dir(&self) -> PathBuf {
        self.data_dir.join("notes")
    }
}

fn resolve_default_data_dir() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join(".word-gremlin");
        if local.is_dir() {
            return local;
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join(".word-gremlin");
    }
    PathBuf::from(".word-gremlin")
}

fn parse_cli_args(args: &[String]) -> (PathBuf, bool) {
    let mut data_dir = None;
    let mut allow_web = false;
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--allow-web" {
            allow_web = true;
            continue;
        }
        if arg != "--data-dir" {
            continue;
        }
        if let Some(val) = iter
            .next()
            .filter(|v| !v.trim().is_empty() && *v != "${USER_DATA_DIR}")
        {
            data_dir = Some(PathBuf::from(val));
        }
    }
    (data_dir.unwrap_or_else(resolve_default_data_dir), allow_web)
}

/// Validate a note filename strictly to prevent path traversal outside `<data_dir>/notes/`.
/// Strips an optional leading `notes/` or `notes\` prefix that LLMs sometimes include.
///
/// # Errors
///
/// Returns an error if `filename` is empty, contains path traversal sequences or separators,
/// or resolves outside `notes_dir`.
pub fn resolve_safe_note_path(notes_dir: &Path, filename: &str) -> Result<PathBuf, ToolError> {
    let mut trimmed = filename.trim();
    if let Some(rest) = trimmed
        .strip_prefix("notes/")
        .or_else(|| trimmed.strip_prefix("notes\\"))
    {
        trimmed = rest.trim();
    }
    if trimmed.is_empty() {
        return Err(ToolError::InvalidInput(
            "Note filename cannot be empty".to_string(),
        ));
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
    {
        return Err(ToolError::PathTraversal(format!(
            "Path traversal or invalid filename rejected: '{filename}'"
        )));
    }

    let valid_chars = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    let is_supported_ext = Path::new(trimmed)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt"));
    if !valid_chars || !is_supported_ext {
        return Err(ToolError::InvalidInput(format!(
            "Invalid note filename '{filename}': must be alphanumeric/._- and end with .md or .txt"
        )));
    }

    fs::create_dir_all(notes_dir).map_err(|source| ToolError::Io {
        context: format!("Failed to create notes directory {}", notes_dir.display()),
        source,
    })?;
    let canon_dir = fs::canonicalize(notes_dir).map_err(|source| ToolError::Io {
        context: "Failed to canonicalize notes directory".to_string(),
        source,
    })?;
    let candidate = canon_dir.join(trimmed);

    if candidate.exists() {
        let canon_file = fs::canonicalize(&candidate).map_err(|source| ToolError::Io {
            context: "Failed to canonicalize note path".to_string(),
            source,
        })?;
        if !canon_file.starts_with(&canon_dir) {
            return Err(ToolError::PathTraversal(
                "Path traversal outside notes directory rejected".to_string(),
            ));
        }
    } else if candidate.parent() != Some(canon_dir.as_path()) {
        return Err(ToolError::PathTraversal(
            "Path traversal outside notes directory rejected".to_string(),
        ));
    }

    Ok(candidate)
}

fn ensure_dict_schema(conn: &Connection) -> Result<(), ToolError> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS lexicon (
            word TEXT PRIMARY KEY,
            lemma TEXT NOT NULL,
            pos_mask INTEGER NOT NULL,
            flags INTEGER NOT NULL,
            ipa TEXT NOT NULL,
            weight INTEGER NOT NULL
        ) WITHOUT ROWID",
        [],
    )
    .map_err(|source| ToolError::Sqlite {
        context: "Failed to ensure lexicon table".to_string(),
        source,
    })?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS entries (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL,
            ipa TEXT NOT NULL,
            hyphenation TEXT NOT NULL,
            senses_json TEXT NOT NULL,
            thesaurus_json TEXT NOT NULL,
            etymology TEXT NOT NULL
        ) WITHOUT ROWID",
        [],
    )
    .map_err(|source| ToolError::Sqlite {
        context: "Failed to ensure entries table".to_string(),
        source,
    })?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS user_dictionary (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL DEFAULT 'custom',
            definition TEXT NOT NULL DEFAULT '',
            added_at TEXT NOT NULL DEFAULT (datetime('now'))
        ) WITHOUT ROWID",
        [],
    )
    .map_err(|source| ToolError::Sqlite {
        context: "Failed to ensure user_dictionary table".to_string(),
        source,
    })?;
    Ok(())
}

fn open_dict_db(ctx: &ToolContext) -> Result<Connection, ToolError> {
    let db_path = ctx.dict_db_path();
    if !db_path.is_file() {
        if ctx.data_dir.join("dict.db.zst").is_file() {
            return Err(ToolError::Io {
                context: "Dictionary database is still unpacking on first launch; please retry in a moment."
                    .to_string(),
                source: std::io::Error::new(std::io::ErrorKind::WouldBlock, "dict.db unpacking"),
            });
        }
        return Err(ToolError::Io {
            context: format!("Dictionary database not found at {}", db_path.display()),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "dict.db not found"),
        });
    }
    let conn = Connection::open(&db_path).map_err(|source| ToolError::Sqlite {
        context: format!("Failed to open {}", db_path.display()),
        source,
    })?;
    ensure_dict_schema(&conn)?;
    Ok(conn)
}

fn join_string_array(val: &Value, key: &str) -> String {
    val.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

struct DictEntryRow {
    word: String,
    pos: String,
    ipa: String,
    hyph: String,
    senses_json: String,
    thes_json: String,
    etym: String,
}

fn format_dict_entry_markdown(entry: &DictEntryRow) -> String {
    let senses_val: Value =
        serde_json::from_str(&entry.senses_json).unwrap_or(Value::Array(Vec::new()));
    let (def_body, total_senses) = format_senses_markdown(&senses_val);
    let thes_val: Value = serde_json::from_str(&entry.thes_json).unwrap_or(Value::Null);

    let mut out = format!("### {}", entry.word);
    if !entry.hyph.trim().is_empty() {
        let _ = write!(out, " `{}`", entry.hyph.trim());
    }
    if !entry.pos.trim().is_empty() {
        let _ = write!(out, " *({})*", entry.pos.trim());
    }
    if !entry.ipa.trim().is_empty() {
        let _ = write!(out, " `{}`", entry.ipa.trim());
    }

    if !def_body.is_empty() {
        let _ = write!(out, "\n\n{def_body}");
    } else if total_senses == 0 {
        let _ = write!(out, "\n\n*(No definition text)*");
    }

    let mut meta_lines = Vec::new();
    for (key, label) in [
        ("syn", "Synonyms"),
        ("ant", "Antonyms"),
        ("related", "Related"),
    ] {
        let joined = join_string_array(&thes_val, key);
        if !joined.is_empty() {
            meta_lines.push(format!("- **{label}:** {joined}"));
        }
    }
    if !entry.etym.trim().is_empty() {
        meta_lines.push(format!("- **Etymology:** {}", entry.etym.trim()));
    }
    if !meta_lines.is_empty() {
        let _ = write!(out, "\n\n{}", meta_lines.join("\n"));
    }
    out
}

fn query_dict_entry(conn: &Connection, lookup_key: &str) -> Result<Option<String>, ToolError> {
    let mut stmt = conn
        .prepare(
            "SELECT word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology FROM entries WHERE word = ?1",
        )
        .map_err(|source| ToolError::Sqlite {
            context: "Query prepare failed".to_string(),
            source,
        })?;
    let mut rows = stmt
        .query(params![lookup_key])
        .map_err(|source| ToolError::Sqlite {
            context: "Query failed".to_string(),
            source,
        })?;
    let Some(row) = rows.next().map_err(|source| ToolError::Sqlite {
        context: "Row read failed".to_string(),
        source,
    })?
    else {
        return Ok(None);
    };
    let col_err = |source| ToolError::Sqlite {
        context: "Row column error".to_string(),
        source,
    };
    let entry = DictEntryRow {
        word: row.get(0).map_err(col_err)?,
        pos: row.get(1).map_err(col_err)?,
        ipa: row.get(2).map_err(col_err)?,
        hyph: row.get(3).map_err(col_err)?,
        senses_json: row.get(4).map_err(col_err)?,
        thes_json: row.get(5).map_err(col_err)?,
        etym: row.get(6).map_err(col_err)?,
    };
    Ok(Some(format_dict_entry_markdown(&entry)))
}

fn query_user_dict_entry(conn: &Connection, word: &str) -> Result<Option<String>, ToolError> {
    let mut stmt = conn
        .prepare("SELECT word, pos, definition FROM user_dictionary WHERE word = ?1")
        .map_err(|source| ToolError::Sqlite {
            context: "User query prepare failed".to_string(),
            source,
        })?;
    let mut rows = stmt
        .query(params![word])
        .map_err(|source| ToolError::Sqlite {
            context: "User query failed".to_string(),
            source,
        })?;
    let Some(row) = rows.next().map_err(|source| ToolError::Sqlite {
        context: "Row read failed".to_string(),
        source,
    })?
    else {
        return Ok(None);
    };
    let col_err = |source| ToolError::Sqlite {
        context: "Row column error".to_string(),
        source,
    };
    let w: String = row.get(0).map_err(col_err)?;
    let pos: String = row.get(1).map_err(col_err)?;
    let def: String = row.get(2).map_err(col_err)?;
    Ok(Some(format!(
        "### {w} *({pos})* `user_dictionary`\n\n{def}"
    )))
}

fn tool_dict_lookup(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    let word = args
        .get("word")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::InvalidInput("Missing required string parameter 'word'".to_string())
        })?;

    let conn = open_dict_db(ctx)?;
    if let Some(found) = query_dict_entry(&conn, &word)? {
        return Ok(found);
    }
    if let Ok(lemma) = conn.query_row(
        "SELECT lemma FROM lexicon WHERE word = ?1",
        params![word],
        |r| r.get::<_, String>(0),
    ) && !lemma.is_empty()
        && let Some(found) = query_dict_entry(&conn, &lemma)?
    {
        return Ok(found);
    }
    if let Some(found) = query_user_dict_entry(&conn, &word)? {
        return Ok(found);
    }
    Err(ToolError::Parse(format!(
        "No dictionary entry found in local dict.db for '{word}'."
    )))
}

fn tool_user_dict_add(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    let raw_word = args.get("word").and_then(|v| v.as_str()).ok_or_else(|| {
        ToolError::InvalidInput("Missing required string parameter 'word'".to_string())
    })?;
    let clean = raw_word.trim().to_ascii_lowercase();
    if clean.len() < 2
        || clean.len() > 48
        || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
    {
        return Err(ToolError::InvalidInput(format!(
            "Invalid dictionary word: '{raw_word}'"
        )));
    }

    let pos = args
        .get("pos")
        .and_then(|v| v.as_str())
        .unwrap_or("custom")
        .trim();
    let definition = args
        .get("definition")
        .and_then(|v| v.as_str())
        .unwrap_or("User-added custom term")
        .trim();

    fs::create_dir_all(&ctx.data_dir).map_err(|source| ToolError::Io {
        context: format!("Failed to create data dir {}", ctx.data_dir.display()),
        source,
    })?;
    let conn = Connection::open(ctx.dict_db_path()).map_err(|source| ToolError::Sqlite {
        context: "Failed to open dict.db".to_string(),
        source,
    })?;
    ensure_dict_schema(&conn)?;

    conn.execute(
        "INSERT OR REPLACE INTO user_dictionary (word, pos, definition) VALUES (?1, ?2, ?3)",
        params![clean, pos, definition],
    )
    .map_err(|source| ToolError::Sqlite {
        context: "Failed to insert into user_dictionary".to_string(),
        source,
    })?;

    Ok(format!("Added '{clean}' ({pos}) to user dictionary."))
}

fn tool_notes_append(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    let filename = args
        .get("filename")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        .unwrap_or("scratchpad.md");
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::InvalidInput(
                "Missing required non-empty string parameter 'content'".to_string(),
            )
        })?;

    let target = resolve_safe_note_path(&ctx.notes_dir(), filename)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
        .map_err(|source| ToolError::Io {
            context: format!("Failed to open note {}", target.display()),
            source,
        })?;

    writeln!(f, "- {content}").map_err(|source| ToolError::Io {
        context: format!("Failed to write note {}", target.display()),
        source,
    })?;

    Ok(format!(
        "Appended note entry to {} ({} bytes).",
        filename,
        content.len()
    ))
}

fn tool_notes_search(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let list_all = query.is_empty() || query == "*";

    let notes_dir = ctx.notes_dir();
    let explicit_file = args
        .get("filename")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        .map(|f| resolve_safe_note_path(&notes_dir, f))
        .transpose()?;

    if !notes_dir.is_dir() {
        return Ok("No notes directory found yet; 0 matches.".to_string());
    }

    let files: Vec<PathBuf> = if let Some(path) = explicit_file {
        vec![path]
    } else {
        let mut list = Vec::new();
        let entries = fs::read_dir(&notes_dir).map_err(|source| ToolError::Io {
            context: "Failed to read notes dir".to_string(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| ToolError::Io {
                context: "Dir entry error".to_string(),
                source,
            })?;
            let path = entry.path();
            let is_note = path.is_file()
                && matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("md" | "txt")
                );
            if is_note {
                list.push(path);
            }
        }
        list.sort();
        list
    };

    let mut matches = Vec::new();
    for path in files {
        if !path.is_file() {
            continue;
        }
        let file = fs::File::open(&path).map_err(|source| ToolError::Io {
            context: format!("Failed to open note {}", path.display()),
            source,
        })?;
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("note.md");
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.lines().enumerate() {
            let line = line_res.map_err(|source| ToolError::Io {
                context: "Line read error".to_string(),
                source,
            })?;
            if list_all || line.to_ascii_lowercase().contains(&query) {
                matches.push(format!("- {fname}:{}: {line}", idx + 1));
            }
        }
    }

    if matches.is_empty() {
        Ok(format!("No note matches found for '{query}'."))
    } else {
        Ok(matches.join("\n"))
    }
}

fn parse_free_dict_json(val: &Value) -> Result<String, ToolError> {
    let arr = val
        .as_array()
        .ok_or_else(|| ToolError::Parse("No dictionary entries found".to_string()))?;
    let entry = arr
        .first()
        .ok_or_else(|| ToolError::Parse("Empty dictionary response".to_string()))?;
    let word = entry["word"].as_str().unwrap_or("");
    let phonetic = entry["phonetic"]
        .as_str()
        .or_else(|| {
            entry["phonetics"]
                .as_array()
                .and_then(|p| p.iter().find_map(|item| item["text"].as_str()))
        })
        .unwrap_or("");

    let header = if phonetic.trim().is_empty() {
        format!("### {}", word.trim())
    } else {
        format!("### {} `{}`", word.trim(), phonetic.trim())
    };
    let mut lines = vec![header, String::new()];
    append_free_dict_meanings(&entry["meanings"], &mut lines);
    Ok(lines.join("\n"))
}

fn format_senses_markdown(senses_val: &Value) -> (String, usize) {
    const MAX_DISPLAY_SENSES: usize = 6;
    let Some(arr) = senses_val.as_array() else {
        return (String::new(), 0);
    };
    let non_empty: Vec<(&str, &str)> = arr
        .iter()
        .filter_map(|s| {
            let gloss = s.get("gloss").and_then(|v| v.as_str()).unwrap_or("").trim();
            if gloss.is_empty() {
                return None;
            }
            let s_pos = s.get("pos").and_then(|v| v.as_str()).unwrap_or("").trim();
            Some((s_pos, gloss))
        })
        .collect();
    let total_senses = non_empty.len();
    if let [(_, gloss)] = non_empty.as_slice() {
        return ((*gloss).to_string(), 1);
    }
    let mut def_lines: Vec<String> = non_empty
        .iter()
        .take(MAX_DISPLAY_SENSES)
        .enumerate()
        .map(|(idx, (s_pos, gloss))| {
            if s_pos.is_empty() {
                format!("{}. {gloss}", idx + 1)
            } else {
                format!("{}. **[{s_pos}]** {gloss}", idx + 1)
            }
        })
        .collect();
    if total_senses > MAX_DISPLAY_SENSES {
        def_lines.push(format!(
            "*(+{} more senses)*",
            total_senses - MAX_DISPLAY_SENSES
        ));
    }
    (def_lines.join("\n"), total_senses)
}

fn append_free_dict_meanings(meanings_val: &Value, lines: &mut Vec<String>) {
    let Some(meanings) = meanings_val.as_array() else {
        return;
    };
    for m in meanings.iter().take(3) {
        let pos = m["partOfSpeech"].as_str().unwrap_or("unknown");
        let Some(defs) = m["definitions"].as_array() else {
            continue;
        };
        for d in defs.iter().take(2) {
            if let Some(def_txt) = d["definition"].as_str() {
                lines.push(format!("- **({pos})** {def_txt}"));
            }
        }
    }
}

fn clean_wiki_extract(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let cleaned_parens = line.replace(" () ", " ").replace("()", "");
        let collapsed = cleaned_parens
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !collapsed.is_empty() {
            lines.push(collapsed);
        }
    }
    lines.join("\n")
}

fn truncate_logically(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let byte_limit = trimmed
        .char_indices()
        .nth(max_chars)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let prefix = &trimmed[..byte_limit];

    let mut last_sentence_end = None;
    let bytes = prefix.as_bytes();
    for (i, ch) in prefix.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_idx = i + ch.len_utf8();
            if next_idx == prefix.len() || bytes.get(next_idx).is_some_and(u8::is_ascii_whitespace)
            {
                last_sentence_end = Some(next_idx);
            }
        }
    }

    if let Some(end_idx) = last_sentence_end
        && end_idx >= (prefix.len() * 2) / 5
    {
        return prefix[..end_idx].trim_end().to_string();
    }

    if let Some(ws_idx) = prefix.rfind(char::is_whitespace) {
        let head = prefix[..ws_idx].trim_end();
        if !head.is_empty() {
            return format!("{head}…");
        }
    }
    format!("{prefix}…")
}

fn parse_wiki_query_json(val: &Value) -> Result<Option<(String, String)>, ToolError> {
    if let Some(err) = val.get("error") {
        let info = err["info"].as_str().unwrap_or("MediaWiki API error");
        return Err(ToolError::Parse(info.to_string()));
    }
    let pages = val
        .get("query")
        .and_then(|q| q.get("pages"))
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::Parse("Invalid MediaWiki query response".to_string()))?;
    let Some(page) = pages.first() else {
        return Ok(None);
    };
    if page["missing"].as_bool() == Some(true) {
        return Ok(None);
    }
    let title = page["title"].as_str().unwrap_or("").to_string();
    let extract = page["extract"].as_str().unwrap_or("").trim().to_string();
    if extract.is_empty() {
        return Ok(None);
    }
    let clipped = truncate_logically(&clean_wiki_extract(&extract), 700);
    Ok(Some((title, clipped)))
}

async fn tool_web_dict_lookup(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    if !ctx.allow_web {
        return Err(ToolError::WebDisabled);
    }
    let word = args
        .get("word")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::InvalidInput("Missing required string parameter 'word'".to_string())
        })?;

    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "WordGremlin/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/word-gremlin; local-desktop-agent)"
        ))
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ToolError::Http(format!("HTTP client error: {e}")))?;

    let url = format!("https://api.dictionaryapi.dev/api/v2/entries/en/{word}");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| ToolError::Http(format!("Free Dictionary API request failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(ToolError::Http(format!(
            "Free Dictionary API lookup failed for '{word}' (HTTP {}).",
            resp.status()
        )));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| ToolError::Parse(format!("Invalid Free Dictionary API JSON: {e}")))?;
    parse_free_dict_json(&val)
}

async fn tool_wiki_lookup(ctx: &ToolContext, args: &Value) -> Result<String, ToolError> {
    if !ctx.allow_web {
        return Err(ToolError::WebDisabled);
    }
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .or_else(|| args.get("title").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::InvalidInput("Missing required string parameter 'query'".to_string())
        })?;

    let client = reqwest::Client::builder()
        .user_agent(concat!(
            "WordGremlin/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/word-gremlin; local-desktop-agent) reqwest/0.12"
        ))
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ToolError::Http(format!("HTTP client error: {e}")))?;

    // Stage 1: Resolve canonical article title via MediaWiki search API
    let search_resp = client
        .get("https://en.wikipedia.org/w/api.php")
        .query(&[
            ("action", "query"),
            ("list", "search"),
            ("srsearch", query),
            ("srlimit", "1"),
            ("format", "json"),
            ("formatversion", "2"),
        ])
        .send()
        .await
        .map_err(|e| ToolError::Http(format!("Wikipedia search request failed: {e}")))?;

    if !search_resp.status().is_success() {
        return Err(ToolError::Http(format!(
            "Wikipedia search failed for '{query}' (HTTP {}).",
            search_resp.status()
        )));
    }
    let search_val: Value = search_resp
        .json()
        .await
        .map_err(|e| ToolError::Parse(format!("Invalid Wikipedia search JSON: {e}")))?;
    if let Some(err) = search_val.get("error") {
        let info = err["info"].as_str().unwrap_or("MediaWiki API error");
        return Err(ToolError::Parse(info.to_string()));
    }
    let canonical_title = search_val
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(|s| s.get(0))
        .and_then(|item| item.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if canonical_title.is_empty() {
        return Err(ToolError::Parse(format!(
            "Wikipedia lookup failed for '{query}': no matching article found."
        )));
    }

    // Stage 2: Fetch plain-text intro extract for the canonical title
    let resp = client
        .get("https://en.wikipedia.org/w/api.php")
        .query(&[
            ("action", "query"),
            ("titles", canonical_title),
            ("redirects", "1"),
            ("prop", "extracts|info"),
            ("exintro", "1"),
            ("explaintext", "1"),
            ("format", "json"),
            ("formatversion", "2"),
        ])
        .send()
        .await
        .map_err(|e| ToolError::Http(format!("Wikipedia extract request failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(ToolError::Http(format!(
            "Wikipedia extract failed for '{canonical_title}' (HTTP {}).",
            resp.status()
        )));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| ToolError::Parse(format!("Invalid Wikipedia extract JSON: {e}")))?;
    if let Some((title, extract)) = parse_wiki_query_json(&val)? {
        return Ok(format!("### Wikipedia — {title}\n\n{extract}"));
    }
    Err(ToolError::Parse(format!(
        "Wikipedia extract unavailable for '{canonical_title}'."
    )))
}

fn tools_list_payload(allow_web: bool) -> Value {
    let mut tools = vec![
        json!({
            "name": "dict_lookup",
            "description": "Look up a word in the local SQLite dictionary (POS, IPA, definition, synonyms).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "word": { "type": "string", "description": "Word to look up" }
                },
                "required": ["word"]
            }
        }),
        json!({
            "name": "user_dict_add",
            "description": "Add a custom word to the local user dictionary and frequency list.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "word": { "type": "string", "description": "Word to add" },
                    "pos": { "type": "string", "description": "Part of speech (optional)" },
                    "definition": { "type": "string", "description": "Definition (optional)" }
                },
                "required": ["word"]
            }
        }),
        json!({
            "name": "notes_append",
            "description": "Append a note line to a markdown or text file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Optional filename such as 'scratchpad.md' (do not include directory prefix)" },
                    "content": { "type": "string", "description": "Text to append" }
                },
                "required": ["content"]
            }
        }),
        json!({
            "name": "notes_search",
            "description": "Search or list lines in saved markdown/text notes. Omit query or use '*' to list all notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query (or '*' to list all notes)" },
                    "filename": { "type": "string", "description": "Optional filename such as 'scratchpad.md' (omit to search all)" }
                },
                "required": []
            }
        }),
    ];

    if allow_web {
        tools.push(json!({
            "name": "web_dict_lookup",
            "description": "Look up a word's modern definition, phonetics, and examples via Free Dictionary API v2.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "word": { "type": "string", "description": "English word to look up online" }
                },
                "required": ["word"]
            }
        }));
        tools.push(json!({
            "name": "wiki_lookup",
            "description": "Look up an encyclopedia summary from English Wikipedia via the MediaWiki Action API.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Topic or article title to search on Wikipedia" }
                },
                "required": ["query"]
            }
        }));
        tools.push(json!({
            "name": "geocode_place",
            "description": "Resolve a US ZIP code or city/place name (OpenStreetMap Nominatim) to WGS84 latitude/longitude.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "US ZIP code, city, or place name (2-120 UTF-8 bytes)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 5, "description": "Max results (default 3)" }
                },
                "required": ["query"]
            }
        }));
        tools.push(json!({
            "name": "get_current_weather",
            "description": "Fetch current weather conditions via MET Norway (api.met.no) and update the Word Gremlin weather header badge.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "latitude": { "type": "number", "description": "Optional WGS84 latitude (-90..=90); defaults to configured weather.latitude" },
                    "longitude": { "type": "number", "description": "Optional WGS84 longitude (-180..=180); defaults to configured weather.longitude" },
                    "unit": { "type": "string", "enum": ["fahrenheit", "celsius"], "description": "Temperature unit (default fahrenheit)" }
                },
                "required": []
            }
        }));
        tools.push(json!({
            "name": "get_forecast",
            "description": "Fetch bounded hourly (1-24 h) or daily (3-7 d) weather forecast via MET Norway (api.met.no).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["hourly", "daily"], "description": "Forecast granularity" },
                    "days": { "type": "integer", "minimum": 3, "maximum": 7, "description": "Daily forecast horizon (3..=7, default 3)" },
                    "hours": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Hourly forecast horizon (1..=24, default 24)" },
                    "latitude": { "type": "number", "description": "Optional WGS84 latitude (-90..=90)" },
                    "longitude": { "type": "number", "description": "Optional WGS84 longitude (-180..=180)" },
                    "unit": { "type": "string", "enum": ["fahrenheit", "celsius"], "description": "Temperature unit (default fahrenheit)" }
                },
                "required": ["mode"]
            }
        }));
    }

    json!({ "tools": tools })
}

/// Parses and dispatches a single JSON-RPC 2.0 request line, returning `None` for notifications.
pub async fn handle_json_rpc_request(ctx: &ToolContext, raw: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {e}") }
            }));
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");

    // Notifications (no id) do not receive responses
    let req_id = id?;

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "gremlin-mcp-tools",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": tools_list_payload(ctx.allow_web)
        }),
        "tools/call" => {
            let params = req.get("params").unwrap_or(&Value::Null);
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").unwrap_or(&Value::Null);

            let tool_res = match tool_name {
                "dict_lookup" => tool_dict_lookup(ctx, args),
                "user_dict_add" => tool_user_dict_add(ctx, args),
                "notes_append" => tool_notes_append(ctx, args),
                "notes_search" => tool_notes_search(ctx, args),
                "web_dict_lookup" => tool_web_dict_lookup(ctx, args).await,
                "wiki_lookup" => tool_wiki_lookup(ctx, args).await,
                "geocode_place" => weather::tool_geocode_place(&ctx.data_dir, ctx.allow_web, args)
                    .await
                    .map_err(|e| ToolError::Http(e.to_string())),
                "get_current_weather" => {
                    weather::tool_get_current_weather(&ctx.data_dir, ctx.allow_web, args)
                        .await
                        .map_err(|e| ToolError::Http(e.to_string()))
                }
                "get_forecast" => weather::tool_get_forecast(&ctx.data_dir, ctx.allow_web, args)
                    .await
                    .map_err(|e| ToolError::Http(e.to_string())),
                _ => Err(ToolError::InvalidInput(format!(
                    "Unknown tool: '{tool_name}'"
                ))),
            };

            match tool_res {
                Ok(text) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }
                }),
                Err(err_msg) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{ "type": "text", "text": err_msg.to_string() }],
                        "isError": true
                    }
                }),
            }
        }
        _ => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": { "code": -32601, "message": format!("Method not found: {method}") }
        }),
    };

    Some(response)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (data_dir, allow_web) = parse_cli_args(&args);
    let ctx = ToolContext::new(data_dir, allow_web);

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = TokioBufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_json_rpc_request(&ctx, trimmed).await {
            let mut out = serde_json::to_string(&resp)?;
            out.push('\n');
            stdout.write_all(out.as_bytes()).await?;
            stdout.flush().await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_data_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "word_gremlin_mcp_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir created");
        // Seed dict.db with one entry
        let conn = Connection::open(dir.join("dict.db")).expect("sqlite open");
        ensure_dict_schema(&conn).expect("schema");
        conn.execute(
            "INSERT INTO entries (word, pos, ipa, hyphenation, senses_json, thesaurus_json, etymology) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                "gremlin",
                "noun",
                "/ˈɡrɛm.lɪn/",
                "grem·lin",
                r#"[{"pos":"noun","domain":"","gloss":"A mischievous sprite blamed for mechanical or text glitches.","example":""}]"#,
                r#"{"syn":["imp","sprite"],"ant":[],"related":[]}"#,
                ""
            ],
        )
        .expect("seed insert");
        dir
    }

    #[tokio::test]
    async fn path_traversal_is_rejected() {
        let dir = temp_data_dir("traversal");
        let ctx = ToolContext::new(dir.clone(), false);

        for bad in [
            "../secret.md",
            "..\\Windows\\win.ini",
            "/etc/passwd",
            "sub/file.md",
            ".hidden.md",
            "bad.exe",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "notes_append",
                    "arguments": { "filename": bad, "content": "should fail" }
                }
            });
            let resp = handle_json_rpc_request(&ctx, &req.to_string())
                .await
                .expect("response");
            assert_eq!(resp["result"]["isError"], true, "Expected error for {bad}");

            let search_req = json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "notes_search",
                    "arguments": { "filename": bad, "query": "test" }
                }
            });
            let search_resp = handle_json_rpc_request(&ctx, &search_req.to_string())
                .await
                .expect("response");
            assert_eq!(
                search_resp["result"]["isError"], true,
                "Expected search error for {bad}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn web_tools_respect_allow_web_flag_and_parse_apis() {
        let dir = temp_data_dir("webgate");
        let ctx_off = ToolContext::new(dir.clone(), false);
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "wiki_lookup", "arguments": { "query": "Wikipedia" } }
        });
        let resp = handle_json_rpc_request(&ctx_off, &req.to_string())
            .await
            .expect("resp");
        assert_eq!(resp["result"]["isError"], true);
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("disabled")
        );

        let free_dict_sample = json!([{
            "word": "hello",
            "phonetic": "həˈləʊ",
            "meanings": [{
                "partOfSpeech": "exclamation",
                "definitions": [{ "definition": "used as a greeting" }]
            }]
        }]);
        let parsed_dict = parse_free_dict_json(&free_dict_sample).expect("parse dict");
        assert!(parsed_dict.contains("used as a greeting"));

        let wiki_sample = json!({
            "query": {
                "pages": [{
                    "title": "Wikipedia",
                    "extract": "Wikipedia is a free online encyclopedia."
                }]
            }
        });
        let (title, extract) = parse_wiki_query_json(&wiki_sample)
            .expect("parse wiki")
            .expect("some page");
        assert_eq!(title, "Wikipedia");
        assert!(extract.contains("encyclopedia"));

        // Verify optional 'notes/' prefix is accepted while traversal is still rejected
        let safe_prefixed = resolve_safe_note_path(&dir.join("notes"), "notes/scratchpad.md")
            .expect("notes/scratchpad.md should be allowed");
        assert!(safe_prefixed.ends_with("scratchpad.md"));
        assert!(resolve_safe_note_path(&dir.join("notes"), "notes/../secret.md").is_err());

        // Verify notes_append + notes_search with empty/wildcard filename & query
        let append_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "notes_append",
                "arguments": { "filename": "", "content": "Test note line" }
            }
        });
        let append_resp = handle_json_rpc_request(&ctx_off, &append_req.to_string())
            .await
            .expect("resp");
        assert_eq!(append_resp["result"]["isError"], false);

        let list_req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "notes_search",
                "arguments": { "filename": "", "query": "*" }
            }
        });
        let list_resp = handle_json_rpc_request(&ctx_off, &list_req.to_string())
            .await
            .expect("resp");
        assert_eq!(list_resp["result"]["isError"], false);
        assert!(
            list_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .contains("Test note line")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_and_truncate_wiki_extract_logically() {
        let raw = "The potato () is a starchy tuberous vegetable native to the Americas that is consumed as a staple food in many parts of the world. Potatoes are underground stem tubers of the plant Solanum tuberosum, a perennial in the nightshade family Solanaceae.\nWild potato species can be found from the southern United States to southern Chile. Genetic studies show that the cultivated potato has a single origin, in the area of present-day southern Peru and extreme northwestern Bolivia. Potatoes were domesticated there about 7,000–10,000 years ago from a species in the S. brevicaule complex. Many varieties of the potato are cultivated in the Andes region of South America, where the species is indigenous.\nThe potato was introduced to Europe by Spanish conquistadors in the second half of the 16th century.";
        let cleaned = clean_wiki_extract(raw);
        assert!(!cleaned.contains("()"));
        assert!(cleaned.contains("The potato is a starchy"));

        let clipped = truncate_logically(&cleaned, 700);
        assert!(clipped.len() <= 700);
        assert!(clipped.ends_with("indigenous."));
        assert!(!clipped.ends_with("\nT"));
    }
}
