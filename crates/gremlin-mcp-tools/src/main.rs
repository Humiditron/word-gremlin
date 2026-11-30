use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader as TokioBufReader};

#[derive(Debug, Clone)]
pub struct ToolContext {
    pub data_dir: PathBuf,
}

impl ToolContext {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
    }

    pub fn dict_db_path(&self) -> PathBuf {
        self.data_dir.join("dict.db")
    }

    pub fn freq_dict_path(&self) -> PathBuf {
        self.data_dir.join("frequency_dictionary_en.txt")
    }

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

fn parse_data_dir_arg(args: &[String]) -> PathBuf {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--data-dir" {
            if let Some(val) = iter.next() {
                if !val.trim().is_empty() && val != "${USER_DATA_DIR}" {
                    return PathBuf::from(val);
                }
            }
        }
    }
    resolve_default_data_dir()
}

/// Validate a note filename strictly to prevent path traversal outside `<data_dir>/notes/`.
pub fn resolve_safe_note_path(notes_dir: &Path, filename: &str) -> Result<PathBuf, String> {
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err("Note filename cannot be empty".to_string());
    }
    if trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.contains('\0')
        || trimmed.starts_with('.')
    {
        return Err(format!("Path traversal or invalid filename rejected: '{filename}'"));
    }

    let valid_chars = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !valid_chars || !(trimmed.ends_with(".md") || trimmed.ends_with(".txt")) {
        return Err(format!(
            "Invalid note filename '{filename}': must be alphanumeric/._- and end with .md or .txt"
        ));
    }

    fs::create_dir_all(notes_dir)
        .map_err(|e| format!("Failed to create notes directory {}: {e}", notes_dir.display()))?;
    let canon_dir = fs::canonicalize(notes_dir)
        .map_err(|e| format!("Failed to canonicalize notes directory: {e}"))?;
    let candidate = canon_dir.join(trimmed);

    if candidate.exists() {
        let canon_file = fs::canonicalize(&candidate)
            .map_err(|e| format!("Failed to canonicalize note path: {e}"))?;
        if !canon_file.starts_with(&canon_dir) {
            return Err("Path traversal outside notes directory rejected".to_string());
        }
    } else if candidate.parent() != Some(canon_dir.as_path()) {
        return Err("Path traversal outside notes directory rejected".to_string());
    }

    Ok(candidate)
}

fn ensure_dict_schema(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS entries (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL,
            ipa TEXT NOT NULL,
            definition TEXT NOT NULL,
            synonyms TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| format!("Failed to ensure entries table: {e}"))?;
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
    Ok(())
}

fn tool_dict_lookup(ctx: &ToolContext, args: &Value) -> Result<String, String> {
    let word = args
        .get("word")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required string parameter 'word'".to_string())?;

    let db_path = ctx.dict_db_path();
    if !db_path.is_file() {
        return Err(format!("Dictionary database not found at {}", db_path.display()));
    }
    let conn = Connection::open(&db_path)
        .map_err(|e| format!("Failed to open {}: {e}", db_path.display()))?;
    ensure_dict_schema(&conn)?;

    let mut stmt = conn
        .prepare("SELECT word, pos, ipa, definition, synonyms FROM entries WHERE word = ?1")
        .map_err(|e| format!("Query prepare failed: {e}"))?;
    let mut rows = stmt
        .query(params![word])
        .map_err(|e| format!("Query failed: {e}"))?;

    if let Some(row) = rows.next().map_err(|e| format!("Row read failed: {e}"))? {
        let w: String = row.get(0).map_err(|e| e.to_string())?;
        let pos: String = row.get(1).map_err(|e| e.to_string())?;
        let ipa: String = row.get(2).map_err(|e| e.to_string())?;
        let def: String = row.get(3).map_err(|e| e.to_string())?;
        let syn: String = row.get(4).map_err(|e| e.to_string())?;
        return Ok(format!(
            "{w} ({pos}) {ipa}\nDefinition: {def}\nSynonyms: {syn}"
        ));
    }

    let mut ustmt = conn
        .prepare("SELECT word, pos, definition FROM user_dictionary WHERE word = ?1")
        .map_err(|e| format!("User query prepare failed: {e}"))?;
    let mut urows = ustmt
        .query(params![word])
        .map_err(|e| format!("User query failed: {e}"))?;

    if let Some(row) = urows.next().map_err(|e| format!("Row read failed: {e}"))? {
        let w: String = row.get(0).map_err(|e| e.to_string())?;
        let pos: String = row.get(1).map_err(|e| e.to_string())?;
        let def: String = row.get(2).map_err(|e| e.to_string())?;
        return Ok(format!("{w} ({pos}) [user_dictionary]\nDefinition: {def}"));
    }

    Ok(format!("No dictionary entry found for '{word}'."))
}

fn tool_user_dict_add(ctx: &ToolContext, args: &Value) -> Result<String, String> {
    let raw_word = args
        .get("word")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Missing required string parameter 'word'".to_string())?;
    let clean = raw_word.trim().to_ascii_lowercase();
    if clean.len() < 2
        || clean.len() > 48
        || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
    {
        return Err(format!("Invalid dictionary word: '{raw_word}'"));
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

    fs::create_dir_all(&ctx.data_dir)
        .map_err(|e| format!("Failed to create data dir {}: {e}", ctx.data_dir.display()))?;
    let conn = Connection::open(ctx.dict_db_path())
        .map_err(|e| format!("Failed to open dict.db: {e}"))?;
    ensure_dict_schema(&conn)?;

    conn.execute(
        "INSERT OR REPLACE INTO user_dictionary (word, pos, definition) VALUES (?1, ?2, ?3)",
        params![clean, pos, definition],
    )
    .map_err(|e| format!("Failed to insert into user_dictionary: {e}"))?;

    let freq_path = ctx.freq_dict_path();
    let already_present = if freq_path.is_file() {
        fs::read_to_string(&freq_path)
            .map_err(|e| format!("Failed to read frequency dictionary: {e}"))?
            .lines()
            .any(|line| line.split_whitespace().next() == Some(clean.as_str()))
    } else {
        false
    };
    if !already_present {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&freq_path)
            .map_err(|e| format!("Failed to open frequency dictionary for append: {e}"))?;
        writeln!(f, "{clean} 50000")
            .map_err(|e| format!("Failed to append to frequency dictionary: {e}"))?;
    }

    Ok(format!("Added '{clean}' ({pos}) to user dictionary."))
}

fn tool_notes_append(ctx: &ToolContext, args: &Value) -> Result<String, String> {
    let filename = args
        .get("filename")
        .and_then(|v| v.as_str())
        .unwrap_or("scratchpad.md");
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required non-empty string parameter 'content'".to_string())?;

    let target = resolve_safe_note_path(&ctx.notes_dir(), filename)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
        .map_err(|e| format!("Failed to open note {}: {e}", target.display()))?;

    writeln!(f, "- {content}")
        .map_err(|e| format!("Failed to write note {}: {e}", target.display()))?;

    Ok(format!(
        "Appended note entry to {} ({} bytes).",
        filename,
        content.len()
    ))
}

fn tool_notes_search(ctx: &ToolContext, args: &Value) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing required non-empty string parameter 'query'".to_string())?;

    let notes_dir = ctx.notes_dir();
    let explicit_file = args
        .get("filename")
        .and_then(|v| v.as_str())
        .map(|f| resolve_safe_note_path(&notes_dir, f))
        .transpose()?;

    if !notes_dir.is_dir() {
        return Ok("No notes directory found yet; 0 matches.".to_string());
    }

    let files: Vec<PathBuf> = if let Some(path) = explicit_file {
        vec![path]
    } else {
        let mut list = Vec::new();
        let entries = fs::read_dir(&notes_dir)
            .map_err(|e| format!("Failed to read notes dir: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Dir entry error: {e}"))?;
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                    if ext == "md" || ext == "txt" {
                        list.push(path);
                    }
                }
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
        let file = fs::File::open(&path)
            .map_err(|e| format!("Failed to open note {}: {e}", path.display()))?;
        let fname = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("note.md");
        let reader = BufReader::new(file);
        for (idx, line_res) in reader.lines().enumerate() {
            let line = line_res.map_err(|e| format!("Line read error: {e}"))?;
            if line.to_ascii_lowercase().contains(&query) {
                matches.push(format!("{fname}:{}: {line}", idx + 1));
            }
        }
    }

    if matches.is_empty() {
        Ok(format!("No note matches found for '{query}'."))
    } else {
        Ok(matches.join("\n"))
    }
}

fn tools_list_payload() -> Value {
    json!({
        "tools": [
            {
                "name": "dict_lookup",
                "description": "Look up a word in the local SQLite dictionary (POS, IPA, definition, synonyms).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "word": { "type": "string", "description": "Word to look up" }
                    },
                    "required": ["word"]
                }
            },
            {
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
            },
            {
                "name": "notes_append",
                "description": "Append a note line to a markdown or text file in the sandboxed notes directory.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "filename": { "type": "string", "description": "Safe filename inside notes/ (default: scratchpad.md)" },
                        "content": { "type": "string", "description": "Text to append" }
                    },
                    "required": ["content"]
                }
            },
            {
                "name": "notes_search",
                "description": "Search markdown/text files in the sandboxed notes directory.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Case-insensitive search query" },
                        "filename": { "type": "string", "description": "Optional specific note filename" }
                    },
                    "required": ["query"]
                }
            }
        ]
    })
}

pub fn handle_json_rpc_request(ctx: &ToolContext, raw: &str) -> Option<Value> {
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
    let Some(req_id) = id else {
        return None;
    };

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
            "result": tools_list_payload()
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
                _ => Err(format!("Unknown tool: '{tool_name}'")),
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
                        "content": [{ "type": "text", "text": err_msg }],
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
    let data_dir = parse_data_dir_arg(&args);
    let ctx = ToolContext::new(data_dir);

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = TokioBufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_json_rpc_request(&ctx, trimmed) {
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
            "INSERT INTO entries (word, pos, ipa, definition, synonyms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                "gremlin",
                "noun",
                "/ˈɡrɛm.lɪn/",
                "A mischievous sprite blamed for mechanical or text glitches.",
                "imp, sprite"
            ],
        )
        .expect("seed insert");
        dir
    }

    #[test]
    fn path_traversal_is_rejected() {
        let dir = temp_data_dir("traversal");
        let ctx = ToolContext::new(dir.clone());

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
            let resp = handle_json_rpc_request(&ctx, &req.to_string()).expect("response");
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
            let search_resp =
                handle_json_rpc_request(&ctx, &search_req.to_string()).expect("response");
            assert_eq!(
                search_resp["result"]["isError"], true,
                "Expected search error for {bad}"
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
