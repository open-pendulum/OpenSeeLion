use crate::{process, Result};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    thread,
};

#[derive(Clone, Serialize)]
pub struct Event {
    root: PathBuf,
    id: u64,
    bytes: Vec<u8>,
    exited: bool,
}

struct Pty {
    writer: File,
    pid: Arc<Mutex<Option<u32>>>,
}

impl Drop for Pty {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.lock().unwrap().take() {
            let _ = process::signal_group(pid);
        }
    }
}

#[derive(Default)]
pub struct Terminals(Mutex<BTreeMap<u64, Pty>>);

impl Terminals {
    pub fn open(
        &self,
        root: &Path,
        id: u64,
        cols: u16,
        rows: u16,
        emit: impl Fn(Event) + Send + 'static,
    ) -> Result<()> {
        let mut sessions = self.0.lock().unwrap();
        if sessions.contains_key(&id) {
            return Err("This terminal is already open.".into());
        }
        let (master, slave) =
            open_pty(cols, rows).map_err(|error| format!("Could not open a terminal: {error}"))?;
        let mut reader = master.try_clone().map_err(|error| error.to_string())?;
        let shell = env::var_os("SHELL")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file())
            .unwrap_or_else(|| PathBuf::from("/bin/zsh"));
        let mut command = process::command(&shell, root);
        command
            .arg("-l")
            .env("TERM", "xterm-256color")
            .stdin(Stdio::from(
                slave.try_clone().map_err(|error| error.to_string())?,
            ))
            .stdout(Stdio::from(
                slave.try_clone().map_err(|error| error.to_string())?,
            ))
            .stderr(Stdio::from(slave));
        // Only async-signal-safe syscalls run between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1
                    || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as libc::c_ulong, 0) == -1
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start the shell: {error}"))?;
        drop(command);
        let pid = Arc::new(Mutex::new(Some(child.id())));
        sessions.insert(
            id,
            Pty {
                writer: master,
                pid: Arc::clone(&pid),
            },
        );
        let root = root.to_owned();
        thread::spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => emit(Event {
                        root: root.clone(),
                        id,
                        bytes: buffer[..count].to_vec(),
                        exited: false,
                    }),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = child.wait();
            *pid.lock().unwrap() = None;
            emit(Event {
                root,
                id,
                bytes: Vec::new(),
                exited: true,
            });
        });
        Ok(())
    }

    pub fn write(&self, id: u64, input: &str) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .get_mut(&id)
            .ok_or("The terminal is closed.")?
            .writer
            .write_all(input.as_bytes())
            .map_err(|error| error.to_string())
    }

    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<()> {
        let sessions = self.0.lock().unwrap();
        let terminal = sessions.get(&id).ok_or("The terminal is closed.")?;
        let size = window_size(cols, rows);
        let result = unsafe {
            libc::ioctl(
                terminal.writer.as_raw_fd(),
                libc::TIOCSWINSZ as libc::c_ulong,
                &size,
            )
        };
        if result == -1 {
            Err(io::Error::last_os_error().to_string())
        } else {
            Ok(())
        }
    }

    pub fn close(&self, id: u64) {
        self.0.lock().unwrap().remove(&id);
    }

    pub fn stop(&self) {
        self.0.lock().unwrap().clear();
    }
}

fn window_size(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize {
        ws_row: rows.max(1),
        ws_col: cols.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

fn open_pty(cols: u16, rows: u16) -> io::Result<(File, File)> {
    let mut master = -1;
    let mut slave = -1;
    let mut size = window_size(cols, rows);
    if unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut size,
        )
    } == -1
    {
        return Err(io::Error::last_os_error());
    }
    let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    for file in [&master, &slave] {
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((master, slave))
}
