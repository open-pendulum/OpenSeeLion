use crate::Result;
use serde::Serialize;
use std::{
    env,
    ffi::OsString,
    io::{BufRead, BufReader, Read},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::Mutex,
    thread,
};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    CMake,
    Build,
    Run,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event<'a> {
    pub root: &'a Path,
    pub stage: Stage,
    pub kind: &'static str,
    pub message: &'a str,
    pub exit_code: Option<i32>,
}

pub type Output<'a> = dyn Fn(Event<'_>) + Sync + 'a;

pub struct Phase<'a> {
    root: &'a Path,
    stage: Stage,
    emit: &'a Output<'a>,
}

impl<'a> Phase<'a> {
    pub fn run<T>(
        root: &'a Path,
        stage: Stage,
        emit: &'a Output<'a>,
        work: impl FnOnce(&Self) -> Result<T>,
    ) -> Result<T> {
        let phase = Self { root, stage, emit };
        phase.event("start", "", None);
        let result = work(&phase);
        match &result {
            Ok(_) => phase.event("finish", "", None),
            Err(error) => phase.event("error", error, None),
        }
        result
    }

    fn event(&self, kind: &'static str, message: &str, exit_code: Option<i32>) {
        (self.emit)(Event {
            root: self.root,
            stage: self.stage,
            kind,
            message,
            exit_code,
        });
    }

    pub fn line(&self, message: &str) {
        self.event("stdout", message, None);
    }

    pub fn execute(&self, command: &mut Command, control: Option<&Control>) -> Result<ExitStatus> {
        self.line(&format!("$ {}", command.get_program().to_string_lossy()));
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().map_err(|error| {
            format!(
                "Could not start {}: {error}",
                command.get_program().to_string_lossy()
            )
        })?;
        if let Some(control) = control {
            control.attach(child.id());
        }
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let status = thread::scope(|scope| {
            scope.spawn(|| self.stream(stdout, "stdout"));
            scope.spawn(|| self.stream(stderr, "stderr"));
            let status = child.wait();
            if let Some(control) = control {
                control.detach();
            }
            status
        })
        .map_err(|error| format!("Could not wait for the process: {error}"))?;
        self.event("exit", &status.to_string(), status.code());
        Ok(status)
    }

    fn stream(&self, pipe: impl Read, kind: &'static str) {
        let mut reader = BufReader::new(pipe);
        let mut line = Vec::new();
        loop {
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    self.event(kind, text.trim_end_matches(['\r', '\n']), None);
                    line.clear();
                }
                Err(error) => {
                    self.event(
                        "stderr",
                        &format!("Could not read process output: {error}"),
                        None,
                    );
                    break;
                }
            }
        }
    }
}

pub fn search_path() -> OsString {
    let original = env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<_> = env::split_paths(&original).collect();
    for path in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let path = PathBuf::from(path);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    env::join_paths(paths).unwrap_or(original)
}

pub fn command(program: &Path, root: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(root).env("PATH", search_path());
    command
}

pub fn require_success(status: ExitStatus, name: &str) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(format!("{name} failed ({status})."))
    }
}

#[derive(Default)]
pub struct Control(Mutex<(Option<u32>, bool)>);

impl Control {
    pub fn reset(&self) {
        *self.0.lock().unwrap() = (None, false);
    }

    fn attach(&self, pid: u32) {
        let mut state = self.0.lock().unwrap();
        state.0 = Some(pid);
        if state.1 {
            let _ = signal_group(pid);
        }
    }

    fn detach(&self) {
        self.0.lock().unwrap().0 = None;
    }

    pub fn cancelled(&self) -> bool {
        self.0.lock().unwrap().1
    }

    pub fn stop(&self) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        state.1 = true;
        state.0.map_or(Ok(()), signal_group)
    }
}

pub fn signal_group(pid: u32) -> Result<()> {
    // Each child has its own process group. Stop its subprocesses as well.
    let result = unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(format!("Could not stop the program: {error}"));
        }
    }
    Ok(())
}
