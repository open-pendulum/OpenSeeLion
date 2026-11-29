use crate::{process, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    root: PathBuf,
    pub kind: String,
    body: Value,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    Continue,
    Next,
    StepIn,
    StepOut,
    Pause,
    Disconnect,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    status: &'static str,
    frame: Option<Frame>,
    variables: Vec<Variable>,
}

#[derive(Clone, Serialize)]
pub struct Frame {
    path: Option<PathBuf>,
    name: String,
    line: u64,
    column: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Variable {
    name: String,
    value: String,
    #[serde(rename = "type", default)]
    kind: String,
}

#[derive(Default, Clone, Copy)]
struct State {
    ended: bool,
    stopped: bool,
    thread_id: Option<u64>,
}

struct Wire {
    stdin: Mutex<ChildStdin>,
    sequence: AtomicU64,
    pending: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    initialized: AtomicBool,
    state: Mutex<State>,
}

pub struct Session {
    child: Child,
    wire: Arc<Wire>,
}

impl Session {
    pub fn start(
        adapter: &Path,
        root: &Path,
        program: &Path,
        cwd: &Path,
        breakpoints: BTreeMap<PathBuf, Vec<u64>>,
        output: impl Fn(Event) + Send + Sync + 'static,
    ) -> Result<Self> {
        let mut child = process::command(adapter, root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|error| format!("Could not start lldb-dap: {error}"))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let wire = Arc::new(Wire {
            stdin: Mutex::new(stdin),
            sequence: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            initialized: AtomicBool::new(false),
            state: Mutex::new(State::default()),
        });
        let events = Arc::clone(&wire);
        let root = root.to_owned();
        let callback = Arc::new(output);
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(message)) = read_message(&mut reader) {
                match message["type"].as_str() {
                    Some("response") => {
                        if let Some(channel) = message["request_seq"]
                            .as_u64()
                            .and_then(|seq| events.pending.lock().unwrap().remove(&seq))
                        {
                            let _ = channel.send(message);
                        }
                    }
                    Some("event") => {
                        let Some(kind) = message["event"].as_str() else {
                            continue;
                        };
                        let mut state = events.state.lock().unwrap();
                        match kind {
                            "initialized" => events.initialized.store(true, Ordering::Release),
                            "stopped" => {
                                state.stopped = true;
                                state.thread_id = message["body"]["threadId"].as_u64();
                            }
                            "continued" => state.stopped = false,
                            "terminated" | "exited" => {
                                state.ended = true;
                                state.stopped = false;
                            }
                            _ => {}
                        }
                        drop(state);
                        callback(Event {
                            root: root.clone(),
                            kind: kind.into(),
                            body: message["body"].clone(),
                        });
                    }
                    Some("request") => {
                        let _ = events.write(&json!({
                            "seq": events.sequence.fetch_add(1, Ordering::Relaxed),
                            "type": "response", "request_seq": message["seq"], "success": false,
                            "command": message["command"], "message": "Client request is not supported."
                        }));
                    }
                    _ => {}
                }
            }
            events.state.lock().unwrap().ended = true;
            events.pending.lock().unwrap().clear();
            callback(Event {
                root,
                kind: "terminated".into(),
                body: Value::Null,
            });
        });
        let session = Self { child, wire };
        session.wire.request(
            "initialize",
            json!({
                "adapterID": "lldb-dap", "clientID": "openseelion", "pathFormat": "path",
                "linesStartAt1": true, "columnsStartAt1": true,
                "supportsRunInTerminalRequest": false
            }),
        )?;
        let (seq, launch) = session.wire.send(
            "launch",
            json!({
                "program": program, "cwd": cwd, "stopOnEntry": false, "disableASLR": false,
            }),
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut launch_completed = false;
        while !session.wire.initialized.load(Ordering::Acquire) {
            if !launch_completed {
                if let Ok(reply) = launch.try_recv() {
                    accepted(reply, "launch")?;
                    launch_completed = true;
                }
            }
            if session.wire.state.lock().unwrap().ended || Instant::now() >= deadline {
                return Err("lldb-dap did not initialize the launch.".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
        for (path, lines) in breakpoints {
            session.set_breakpoints(&path, &lines)?;
        }
        session.wire.request("configurationDone", json!({}))?;
        if !launch_completed {
            session.wire.wait(seq, launch, "launch")?;
        }
        Ok(session)
    }

    pub fn alive(&self) -> bool {
        !self.wire.state.lock().unwrap().ended
    }

    pub fn set_breakpoints(&self, path: &Path, lines: &[u64]) -> Result<()> {
        let breakpoints: Vec<_> = lines
            .iter()
            .map(|line| json!({ "line": line + 1 }))
            .collect();
        self.wire.request(
            "setBreakpoints",
            json!({
                "source": { "path": path }, "breakpoints": breakpoints,
            }),
        )?;
        Ok(())
    }

    fn thread_id(&self, state: State) -> Result<u64> {
        if let Some(id) = state.thread_id {
            return Ok(id);
        }
        let result = self.wire.request("threads", json!({}))?;
        result["threads"][0]["id"]
            .as_u64()
            .ok_or_else(|| "There is no active debug thread.".into())
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        let state = *self.wire.state.lock().unwrap();
        let mut snapshot = Snapshot {
            status: if state.ended {
                "ended"
            } else if state.stopped {
                "paused"
            } else {
                "running"
            },
            frame: None,
            variables: Vec::new(),
        };
        if !state.stopped || state.ended {
            return Ok(snapshot);
        }
        let thread = self.thread_id(state)?;
        let trace = self.wire.request(
            "stackTrace",
            json!({ "threadId": thread, "startFrame": 0, "levels": 1 }),
        )?;
        let frame = &trace["stackFrames"][0];
        let Some(frame_id) = frame["id"].as_u64() else {
            return Ok(snapshot);
        };
        snapshot.frame = Some(Frame {
            path: frame["source"]["path"].as_str().map(PathBuf::from),
            name: frame["name"].as_str().unwrap_or_default().into(),
            line: frame["line"].as_u64().unwrap_or(1).saturating_sub(1),
            column: frame["column"].as_u64().unwrap_or(1).saturating_sub(1),
        });
        let scopes = self
            .wire
            .request("scopes", json!({ "frameId": frame_id }))?;
        if let Some(entries) = scopes["scopes"].as_array() {
            for scope in entries.iter().filter(|scope| {
                scope["presentationHint"] == "locals"
                    || scope["presentationHint"] == "arguments"
                    || matches!(scope["name"].as_str(), Some("Locals" | "Arguments"))
            }) {
                if let Some(id) = scope["variablesReference"].as_u64() {
                    let result = self
                        .wire
                        .request("variables", json!({ "variablesReference": id }))?;
                    let variables: Vec<Variable> =
                        serde_json::from_value(result["variables"].clone()).unwrap_or_default();
                    snapshot.variables.extend(variables);
                }
            }
        }
        Ok(snapshot)
    }

    pub fn control(&self, control: Control) -> Result<()> {
        if matches!(control, Control::Disconnect) {
            if self.alive() {
                self.wire
                    .request("disconnect", json!({ "terminateDebuggee": true }))?;
            }
            return Ok(());
        }
        let state = *self.wire.state.lock().unwrap();
        if state.ended {
            return Err("The debug session ended.".into());
        }
        let command = match control {
            Control::Continue => "continue",
            Control::Next => "next",
            Control::StepIn => "stepIn",
            Control::StepOut => "stepOut",
            Control::Pause => "pause",
            Control::Disconnect => unreachable!(),
        };
        self.wire
            .request(command, json!({ "threadId": self.thread_id(state)? }))?;
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = process::signal_group(self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Wire {
    fn request(&self, command: &str, args: Value) -> Result<Value> {
        let (seq, reply) = self.send(command, args)?;
        self.wait(seq, reply, command)
    }

    fn send(&self, command: &str, args: Value) -> Result<(u64, mpsc::Receiver<Value>)> {
        let seq = self.sequence.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel();
        self.pending.lock().unwrap().insert(seq, sender);
        if let Err(error) = self
            .write(&json!({ "seq": seq, "type": "request", "command": command, "arguments": args }))
        {
            self.pending.lock().unwrap().remove(&seq);
            return Err(error);
        }
        Ok((seq, receiver))
    }

    fn wait(&self, seq: u64, reply: mpsc::Receiver<Value>, command: &str) -> Result<Value> {
        let result = reply.recv_timeout(Duration::from_secs(12));
        self.pending.lock().unwrap().remove(&seq);
        accepted(
            result.map_err(|error| format!("lldb-dap did not answer {command}: {error}"))?,
            command,
        )
    }

    fn write(&self, value: &Value) -> Result<()> {
        let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
        let mut writer = self.stdin.lock().unwrap();
        write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())
            .and_then(|_| writer.write_all(&bytes))
            .and_then(|_| writer.flush())
            .map_err(|error| format!("Could not write to lldb-dap: {error}"))
    }
}

fn accepted(reply: Value, command: &str) -> Result<Value> {
    if reply["success"] == true {
        Ok(reply["body"].clone())
    } else {
        Err(format!(
            "lldb-dap {command}: {}",
            reply["message"].as_str().unwrap_or("request rejected")
        ))
    }
}

fn read_message(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut size = None;
    loop {
        let mut header = String::new();
        if reader
            .read_line(&mut header)
            .map_err(|error| error.to_string())?
            == 0
        {
            return Ok(None);
        }
        if header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("Content-Length") {
                size = value.trim().parse::<usize>().ok();
            }
        }
    }
    let size = size
        .filter(|width| *width <= 16 * 1024 * 1024)
        .ok_or("Invalid lldb-dap frame.")?;
    let mut message = vec![0u8; size];
    reader
        .read_exact(&mut message)
        .map_err(|error| error.to_string())?;
    serde_json::from_slice(&message)
        .map(Some)
        .map_err(|error| error.to_string())
}
