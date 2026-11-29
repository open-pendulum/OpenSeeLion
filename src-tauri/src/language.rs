use crate::{cmake::Snapshot, process, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const MAX_RESPONSE: usize = 64 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Semantic,
    Definition,
    Declaration,
    Implementation,
    References,
}

#[derive(Deserialize)]
pub struct Query {
    kind: Kind,
    pub path: String,
    contents: String,
    line: Option<u32>,
    column: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "items", rename_all = "lowercase")]
pub enum Reply {
    Tokens(Vec<Token>),
    Locations(Vec<Location>),
}

#[derive(Debug, Serialize)]
pub struct Token {
    line: u32,
    column: u32,
    length: u32,
    kind: String,
    declaration: bool,
    definition: bool,
    virtual_method: bool,
}

#[derive(Debug, Serialize)]
pub struct Location {
    pub path: PathBuf,
    line: u32,
    column: u32,
    #[serde(skip)]
    pub external_allowed: bool,
}

struct Document {
    contents: String,
    version: u32,
}

pub struct Session {
    clangd: PathBuf,
    snapshot: Snapshot,
    child: Child,
    sender: Arc<Mutex<ChildStdin>>,
    replies: mpsc::Receiver<Value>,
    next_id: u64,
    documents: HashMap<String, Document>,
    token_types: Vec<String>,
    token_modifiers: Vec<String>,
    indexing: Arc<AtomicBool>,
}

impl Session {
    pub fn new(root: &Path, clangd: &Path, snapshot: Snapshot) -> Result<Self> {
        let root_uri = uri(root)?;
        let mut child = process::command(clangd, root)
            .arg(format!(
                "--compile-commands-dir={}",
                snapshot.build_dir.display()
            ))
            .args(["--background-index", "--log=error"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Could not start clangd: {error}"))?;
        let sender = Arc::new(Mutex::new(child.stdin.take().unwrap()));
        let (send, replies) = mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        let writer = Arc::clone(&sender);
        let indexing = Arc::new(AtomicBool::new(false));
        let report_indexing = Arc::clone(&indexing);
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(message)) = read_message(&mut reader) {
                if let Some(id) = message.get("id") {
                    if message.get("method").is_some() {
                        let response = match message["method"].as_str() {
                            Some("workspace/configuration") => {
                                let count =
                                    message["params"]["items"].as_array().map_or(0, Vec::len);
                                json!({ "jsonrpc": "2.0", "id": id, "result": vec![Value::Null; count] })
                            }
                            Some("window/workDoneProgress/create") => {
                                json!({ "jsonrpc": "2.0", "id": id, "result": null })
                            }
                            _ => json!({
                                "jsonrpc": "2.0", "id": id,
                                "error": { "code": -32601, "message": "Method not supported" }
                            }),
                        };
                        if write_message(&writer, &response).is_err() {
                            break;
                        }
                    } else if send.send(message).is_err() {
                        break;
                    }
                } else if message["method"] == "$/progress"
                    && message["params"]["token"] == "backgroundIndexProgress"
                {
                    match message["params"]["value"]["kind"].as_str() {
                        Some("begin") => report_indexing.store(true, Ordering::Relaxed),
                        Some("end") => report_indexing.store(false, Ordering::Relaxed),
                        _ => {}
                    }
                }
            }
        });
        let mut session = Self {
            clangd: clangd.to_owned(),
            snapshot,
            child,
            sender,
            replies,
            next_id: 0,
            documents: HashMap::new(),
            token_types: Vec::new(),
            token_modifiers: Vec::new(),
            indexing,
        };
        let info = session.request("initialize", json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": root.file_name().unwrap_or_default().to_string_lossy() }],
            "clientInfo": { "name": "OpenSeeLion", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "window": { "workDoneProgress": true },
                "textDocument": {
                    "definition": { "linkSupport": true },
                    "semanticTokens": {
                        "requests": { "full": true },
                        "formats": ["relative"],
                        "tokenTypes": [
                            "namespace", "type", "class", "enum", "interface", "struct", "typeParameter",
                            "parameter", "variable", "property", "enumMember", "function", "method",
                            "macro", "keyword", "modifier", "comment", "string", "number", "operator"
                        ],
                        "tokenModifiers": [
                            "declaration", "definition", "readonly", "static", "deprecated", "abstract",
                            "async", "modification", "documentation", "defaultLibrary", "virtual"
                        ]
                    }
                }
            }
        }))?;
        if info["capabilities"]["positionEncoding"]
            .as_str()
            .is_some_and(|encoding| encoding != "utf-16")
        {
            return Err("clangd did not accept UTF-16 editor positions.".into());
        }
        let legend = &info["capabilities"]["semanticTokensProvider"]["legend"];
        session.token_types =
            serde_json::from_value(legend["tokenTypes"].clone()).unwrap_or_default();
        session.token_modifiers =
            serde_json::from_value(legend["tokenModifiers"].clone()).unwrap_or_default();
        session.notify("initialized", json!({}))?;
        Ok(session)
    }

    pub fn matches(&mut self, clangd: &Path, snapshot: &Snapshot) -> bool {
        self.clangd == clangd
            && self.snapshot.same_generation(snapshot)
            && matches!(self.child.try_wait(), Ok(None))
    }

    pub fn query(&mut self, query: Query) -> Result<Reply> {
        let Query {
            kind,
            path,
            contents,
            line,
            column,
        } = query;
        let uri = uri(Path::new(&path))?;
        self.sync_document(&uri, &path, contents)?;
        let document = json!({ "uri": uri });
        if matches!(kind, Kind::Semantic) {
            if self.token_types.is_empty() {
                return Ok(Reply::Tokens(Vec::new()));
            }
            let result = self.request(
                "textDocument/semanticTokens/full",
                json!({ "textDocument": document }),
            )?;
            return self.decode_tokens(result).map(Reply::Tokens);
        }
        let mut params = json!({
            "textDocument": document,
            "position": { "line": line.unwrap_or_default(), "character": column.unwrap_or_default() }
        });
        let (method, allow_external) = match kind {
            Kind::Definition => ("textDocument/definition", true),
            Kind::Declaration => ("textDocument/declaration", true),
            Kind::Implementation => ("textDocument/implementation", true),
            Kind::References => {
                params["context"] = json!({ "includeDeclaration": true });
                ("textDocument/references", false)
            }
            Kind::Semantic => unreachable!(),
        };
        let mut result = self.request(method, params.clone())?;
        if self.indexing.load(Ordering::Relaxed) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while self.indexing.load(Ordering::Relaxed) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
            result = self.request(method, params)?;
        }
        let entries = match result {
            Value::Null => Vec::new(),
            Value::Array(values) => values,
            single => vec![single],
        };
        let mut locations: Vec<_> = entries
            .iter()
            .filter_map(|entry| location(entry, allow_external))
            .collect();
        locations.sort_by(|a, b| {
            a.path
                .cmp(&b.path)
                .then(a.line.cmp(&b.line))
                .then(a.column.cmp(&b.column))
        });
        locations.dedup_by(|a, b| a.path == b.path && a.line == b.line && a.column == b.column);
        Ok(Reply::Locations(locations))
    }

    fn sync_document(&mut self, uri: &str, path: &str, contents: String) -> Result<()> {
        if let Some(document) = self.documents.get(uri) {
            if document.contents == contents {
                return Ok(());
            }
            let version = document.version + 1;
            self.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri, "version": version },
                    "contentChanges": [{ "text": contents }]
                }),
            )?;
            self.documents
                .insert(uri.into(), Document { contents, version });
        } else {
            let language = if Path::new(path)
                .extension()
                .is_some_and(|extension| extension == "c")
            {
                "c"
            } else {
                "cpp"
            };
            self.notify("textDocument/didOpen", json!({
                "textDocument": { "uri": uri, "languageId": language, "version": 1, "text": contents }
            }))?;
            self.documents.insert(
                uri.into(),
                Document {
                    contents,
                    version: 1,
                },
            );
        }
        Ok(())
    }

    fn decode_tokens(&self, result: Value) -> Result<Vec<Token>> {
        if result.is_null() {
            return Ok(Vec::new());
        }
        let data: Vec<u32> = serde_json::from_value(result["data"].clone())
            .map_err(|error| format!("Invalid semantic tokens from clangd: {error}"))?;
        if data.len() % 5 != 0 {
            return Err("clangd returned an incomplete semantic token.".into());
        }
        let mut tokens = Vec::new();
        let modifier = |name: &str| {
            self.token_modifiers
                .iter()
                .position(|value| value == name)
                .and_then(|index| 1_u32.checked_shl(index as u32))
                .unwrap_or(0)
        };
        let declaration = modifier("declaration");
        let definition = modifier("definition");
        let virtual_method = modifier("virtual");
        let mut line: u32 = 0;
        let mut column: u32 = 0;
        for token in data.chunks_exact(5) {
            line = line.saturating_add(token[0]);
            column = if token[0] == 0 {
                column.saturating_add(token[1])
            } else {
                token[1]
            };
            if let Some(kind) = self.token_types.get(token[3] as usize) {
                tokens.push(Token {
                    line,
                    column,
                    length: token[2],
                    // clangd uses semantic comment tokens for inactive preprocessor branches.
                    kind: if kind == "comment" {
                        "inactiveCode".into()
                    } else {
                        kind.clone()
                    },
                    declaration: token[4] & declaration != 0,
                    definition: token[4] & definition != 0,
                    virtual_method: token[4] & virtual_method != 0,
                });
            }
        }
        Ok(tokens)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        write_message(
            &self.sender,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        )?;
        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let response = self
                .replies
                .recv_timeout(remaining)
                .map_err(|error| match error {
                    mpsc::RecvTimeoutError::Timeout => {
                        format!("clangd did not respond to {method}.")
                    }
                    mpsc::RecvTimeoutError::Disconnected => "The clangd connection ended.".into(),
                })?;
            if response["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = response["error"]["message"].as_str() {
                return Err(format!("clangd: {error}"));
            }
            return Ok(response["result"].clone());
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<()> {
        write_message(
            &self.sender,
            &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
        )
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn uri(path: &Path) -> Result<String> {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .map_err(|_| "Could not form a file URI.".into())
}

fn location(value: &Value, external_allowed: bool) -> Option<Location> {
    let address = value["targetUri"]
        .as_str()
        .or_else(|| value["uri"].as_str())?;
    let path = Url::parse(address).ok()?.to_file_path().ok()?;
    let range = if value.get("targetSelectionRange").is_some() {
        &value["targetSelectionRange"]
    } else {
        &value["range"]
    };
    let line = range["start"]["line"].as_u64()?.try_into().ok()?;
    let column = range["start"]["character"].as_u64()?.try_into().ok()?;
    Some(Location {
        path,
        line,
        column,
        external_allowed,
    })
}

fn write_message(pipe: &Mutex<ChildStdin>, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let mut pipe = pipe.lock().unwrap();
    write!(pipe, "Content-Length: {}\r\n\r\n", bytes.len())
        .and_then(|_| pipe.write_all(&bytes))
        .and_then(|_| pipe.flush())
        .map_err(|error| format!("Could not write to clangd: {error}"))
}

fn read_message(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?
            == 0
        {
            return Ok(None);
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length
        .filter(|length| *length <= MAX_RESPONSE)
        .ok_or_else(|| "Invalid clangd message length.".to_string())?;
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| error.to_string())
}
