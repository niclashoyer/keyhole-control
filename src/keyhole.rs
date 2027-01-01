use chrono::Utc;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    sync::mpsc::{self, Receiver, Sender},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

static NEXT_STOP_FILE: AtomicU64 = AtomicU64::new(0);
static NEXT_LOG_FILE: AtomicU64 = AtomicU64::new(0);

#[cfg(unix)]
const SIGTERM: i32 = libc::SIGTERM;
#[cfg(unix)]
const SIGKILL: i32 = libc::SIGKILL;
#[cfg(not(unix))]
const SIGTERM: i32 = 0;
#[cfg(not(unix))]
const SIGKILL: i32 = 0;

#[derive(Clone)]
pub struct LaunchConfig {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub stop_dir: PathBuf,
    pub log_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessEvent {
    Exited {
        code: Option<i32>,
        signal: Option<i32>,
        stopped: bool,
    },
    Failed(String),
}

pub struct KeyholeProcess {
    child: Child,
    stop_file: PathBuf,
    stop_requested: bool,
    stop_deadline: Option<Instant>,
    term_sent: bool,
    kill_deadline: Option<Instant>,
}

pub struct KeyholeOutput {
    pub logs: Receiver<String>,
    pub log_file: PathBuf,
    workers: Vec<JoinHandle<()>>,
    finished: bool,
}

impl KeyholeOutput {
    /// Waits for both output readers to reach EOF after the engine has exited.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
        self.finished = true;
    }

    /// Takes lines that arrived after the last event-loop drain.
    pub fn drain(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        while let Ok(line) = self.logs.try_recv() {
            lines.push(line);
        }
        lines
    }
}

fn create_log_file(directory: &Path) -> Result<(PathBuf, fs::File), String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create log directory: {error}"))?;
    let sequence = NEXT_LOG_FILE.fetch_add(1, Ordering::Relaxed);
    let path = directory.join(format!(
        "engine-{}-{}-{sequence}.log",
        Utc::now().format("%Y%m%d-%H%M%S"),
        std::process::id()
    ));
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("Could not create engine log {}: {error}", path.display()))?;
    Ok((path, file))
}

pub fn spawn(config: &LaunchConfig) -> Result<(KeyholeProcess, KeyholeOutput), String> {
    fs::create_dir_all(&config.stop_dir)
        .map_err(|error| format!("Could not create stop directory: {error}"))?;
    let (log_file, log_writer) = create_log_file(&config.log_dir)?;
    let sequence = NEXT_STOP_FILE.fetch_add(1, Ordering::Relaxed);
    let stop_file = config.stop_dir.join(format!(
        "keyhole-control-{}-{sequence}.stop",
        std::process::id()
    ));
    match fs::remove_file(&stop_file) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Could not clear stop file: {error}")),
    }

    let mut command = Command::new(&config.executable);
    command
        .args(&config.args)
        .envs(&config.env)
        .env("KEYHOLE_STOP", &stop_file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = command.spawn().map_err(|error| {
        let _ = fs::remove_file(&stop_file);
        format!(
            "Cannot launch keyhole-engine {}: {error}",
            config.executable.display()
        )
    })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(&stop_file);
        return Err("Could not capture keyhole-engine output".into());
    };

    let (log_sender, log_receiver) = mpsc::channel();
    let log_writer = Arc::new(Mutex::new(log_writer));
    let stdout_worker = forward_output(stdout, log_sender.clone(), Arc::clone(&log_writer));
    let stderr_worker = forward_output(stderr, log_sender, log_writer);
    Ok((
        KeyholeProcess {
            child,
            stop_file,
            stop_requested: false,
            stop_deadline: None,
            term_sent: false,
            kill_deadline: None,
        },
        KeyholeOutput {
            logs: log_receiver,
            log_file,
            workers: vec![stdout_worker, stderr_worker],
            finished: false,
        },
    ))
}

fn forward_output<R>(
    output: R,
    sender: Sender<String>,
    writer: Arc<Mutex<fs::File>>,
) -> JoinHandle<()>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut output = BufReader::new(output);
        loop {
            let mut line = String::new();
            match output.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    while line.ends_with('\n') || line.ends_with('\r') {
                        line.pop();
                    }
                    if let Ok(mut file) = writer.lock() {
                        let _ = file.write_all(line.as_bytes());
                        let _ = file.write_all(b"\n");
                        let _ = file.flush();
                    }
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    })
}

impl KeyholeProcess {
    pub fn poll(&mut self) -> Option<ProcessEvent> {
        if self.stop_file.exists() && !self.stop_requested {
            self.stop_requested = true;
            self.stop_deadline = Some(Instant::now() + Duration::from_secs(3));
        }
        let now = Instant::now();
        if self.stop_requested && !self.term_sent {
            if self
                .stop_deadline
                .map(|deadline| now >= deadline)
                .unwrap_or(false)
            {
                self.signal_group(SIGTERM);
                self.term_sent = true;
                self.kill_deadline = Some(now + Duration::from_secs(2));
            }
        }
        if self.term_sent
            && self
                .kill_deadline
                .map(|deadline| now >= deadline)
                .unwrap_or(false)
        {
            self.signal_group(SIGKILL);
        }
        match self.child.try_wait() {
            Ok(Some(status)) => {
                let stopped = self.stop_requested || self.stop_file.exists();
                let _ = fs::remove_file(&self.stop_file);
                Some(ProcessEvent::Exited {
                    code: status.code(),
                    signal: exit_signal(status),
                    stopped,
                })
            }
            Ok(None) => None,
            Err(error) => {
                let _ = fs::remove_file(&self.stop_file);
                Some(ProcessEvent::Failed(format!(
                    "Could not wait for keyhole-engine: {error}"
                )))
            }
        }
    }

    pub fn request_stop(&mut self) -> Result<(), String> {
        if self
            .child
            .try_wait()
            .map(|status| status.is_some())
            .unwrap_or(true)
        {
            return Ok(());
        }
        fs::write(&self.stop_file, "")
            .map_err(|error| format!("Could not write stop file: {error}"))?;
        self.stop_requested = true;
        self.stop_deadline = Some(Instant::now() + Duration::from_secs(3));
        Ok(())
    }

    pub fn shutdown(&mut self) -> Option<ProcessEvent> {
        if let Err(error) = self.request_stop() {
            self.signal_group(SIGTERM);
            self.term_sent = true;
            self.kill_deadline = Some(Instant::now() + Duration::from_secs(2));
            eprintln!("{error}");
        }
        loop {
            if let Some(event) = self.poll() {
                return Some(event);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(unix)]
    fn signal_group(&mut self, signal: i32) {
        unsafe {
            libc::kill(-(self.child.id() as i32), signal);
        }
    }

    #[cfg(not(unix))]
    fn signal_group(&mut self, _signal: i32) {
        let _ = self.child.kill();
    }
}

#[cfg(unix)]
fn exit_signal(status: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.signal()
}

#[cfg(not(unix))]
fn exit_signal(_status: std::process::ExitStatus) -> Option<i32> {
    None
}

impl Drop for KeyholeProcess {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .map(|status| status.is_some())
            .unwrap_or(true)
        {
            let _ = fs::remove_file(&self.stop_file);
            return;
        }
        self.shutdown();
    }
}
