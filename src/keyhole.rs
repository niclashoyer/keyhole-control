use std::{
    io::{BufRead, BufReader, Read},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

const OUTPUT_CHANNEL_CAPACITY: usize = 1024;

#[derive(Clone)]
pub struct LaunchConfig {
    pub executable: String,
    pub args: Vec<String>,
}

pub struct KeyholeProcess {
    child: Child,
}

pub struct KeyholeOutput {
    pub events: Receiver<String>,
    pub logs: Receiver<String>,
}

pub fn spawn(config: &LaunchConfig) -> Result<(KeyholeProcess, KeyholeOutput), String> {
    let mut command = Command::new(&config.executable);
    command
        .arg("--json")
        .args(&config.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("Cannot launch Keyhole {}: {error}", config.executable))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Could not capture Keyhole output".into());
    };

    let (event_sender, event_receiver) = mpsc::sync_channel(OUTPUT_CHANNEL_CAPACITY);
    let (log_sender, log_receiver) = mpsc::sync_channel(OUTPUT_CHANNEL_CAPACITY);
    forward_output(stdout, event_sender);
    forward_output(stderr, log_sender);
    Ok((
        KeyholeProcess { child },
        KeyholeOutput {
            events: event_receiver,
            logs: log_receiver,
        },
    ))
}

fn forward_output<R>(output: R, sender: SyncSender<String>)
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
                    if sender.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

impl Drop for KeyholeProcess {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .map(|status| status.is_some())
            .unwrap_or(true)
        {
            return;
        }

        #[cfg(unix)]
        let pid = self.child.id() as i32;
        #[cfg(unix)]
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if self
                .child
                .try_wait()
                .map(|status| status.is_some())
                .unwrap_or(true)
            {
                return;
            }
            if Instant::now() >= deadline {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
                #[cfg(not(unix))]
                {
                    let _ = self.child.kill();
                }
                let _ = self.child.wait();
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}
