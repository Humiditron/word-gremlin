/*
######################################################
||                                                  ||
||  File:       stdio_integration.rs                ||
||  Abstract:   MCP stdio integration tests.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn temp_data_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "word_gremlin_mcp_it_{}_{}",
        name,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir created");
    let conn = Connection::open(dir.join("dict.db")).expect("sqlite open");
    conn.execute(
        "CREATE TABLE entries (
            word TEXT PRIMARY KEY,
            pos TEXT NOT NULL,
            ipa TEXT NOT NULL,
            definition TEXT NOT NULL,
            synonyms TEXT NOT NULL
        )",
        [],
    )
    .expect("schema");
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
fn stdio_json_rpc_integration_all_four_tools() {
    let dir = temp_data_dir("stdio");
    let bin = env!("CARGO_BIN_EXE_gremlin-mcp-tools");

    let mut child = Command::new(bin)
        .arg("--data-dir")
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn gremlin-mcp-tools");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);

    let requests = vec![
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"dict_lookup","arguments":{"word":"gremlin"}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"user_dict_add","arguments":{"word":"gremlinize","pos":"verb","definition":"To audit text like a gremlin."}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"dict_lookup","arguments":{"word":"gremlinize"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"notes_append","arguments":{"filename":"vocab.md","content":"Remember deterministic fast path."}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"notes_search","arguments":{"query":"deterministic"}}}),
    ];

    for req in &requests {
        writeln!(stdin, "{}", req).expect("write req");
    }
    stdin.flush().expect("flush");
    drop(stdin);

    let mut responses = Vec::new();
    for _ in 0..requests.len() {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read resp");
        let v: Value = serde_json::from_str(&line).expect("valid json");
        responses.push(v);
    }

    let status = child.wait().expect("wait");
    assert!(status.success());

    assert_eq!(
        responses[0]["result"]["serverInfo"]["name"],
        "gremlin-mcp-tools"
    );
    assert_eq!(
        responses[1]["result"]["tools"].as_array().map(|a| a.len()),
        Some(4)
    );
    assert!(responses[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("sprite"));
    assert_eq!(responses[3]["result"]["isError"], false);
    assert!(responses[4]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("audit text"));
    assert_eq!(responses[5]["result"]["isError"], false);
    assert!(responses[6]["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .contains("vocab.md:1:"));

    let _ = fs::remove_dir_all(&dir);
}
