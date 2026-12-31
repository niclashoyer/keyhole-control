mod cpu;
mod gpu;
mod inference;
mod keyhole;
mod memory;
mod model;
mod ui;

use anyhow::{bail, Result};
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use keyhole::LaunchConfig;
use model::Snapshot;
use ratatui::{backend::CrosstermBackend, Terminal};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    env, io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};
use sysinfo::{System, MINIMUM_CPU_UPDATE_INTERVAL};

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 8080;

#[derive(Clone)]
struct Config {
    status_url: String,
    poll_interval: Duration,
    once: bool,
    keyhole: Option<LaunchConfig>,
}

fn main() -> Result<()> {
    let config = parse_args()?;
    if config.once {
        let mut collector = Collector::new(config.status_url.clone());
        let snapshot = collector.collect();
        println!("{}", serde_json::to_string_pretty(&snapshot)?);
        return Ok(());
    }
    run_tui(config)
}

fn parse_args() -> Result<Config> {
    let mut status_url = None;
    let mut host = None;
    let mut port = None;
    let mut poll_interval = Duration::from_secs(1);
    let mut once = false;
    let mut keyhole_executable = None;
    let mut keyhole_args = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--status-url" => {
                status_url = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--status-url needs a URL"))?,
                );
            }
            "--host" => {
                host = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--host needs a hostname"))?,
                );
            }
            "--port" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--port needs a port number"))?;
                let parsed = value
                    .parse::<u16>()
                    .map_err(|_| anyhow::anyhow!("invalid port: {value}"))?;
                if parsed == 0 {
                    bail!("port must be between 1 and 65535");
                }
                port = Some(parsed);
            }
            "--poll-interval" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("--poll-interval needs seconds"))?;
                let seconds = value
                    .parse::<f64>()
                    .map_err(|_| anyhow::anyhow!("invalid poll interval: {value}"))?;
                if !seconds.is_finite() || seconds <= 0.0 {
                    bail!("poll interval must be greater than zero");
                }
                poll_interval = Duration::from_secs_f64(seconds);
            }
            "--once" => once = true,
            "--keyhole" => {
                keyhole_executable = Some(
                    args.next()
                        .ok_or_else(|| anyhow::anyhow!("--keyhole needs an executable"))?,
                );
            }
            "--" => {
                if keyhole_executable.is_none() {
                    bail!("-- must follow --keyhole");
                }
                keyhole_args.extend(args);
                break;
            }
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            _ => bail!("unknown argument: {arg}"),
        }
    }

    if status_url.is_some() && (host.is_some() || port.is_some()) {
        bail!("--status-url cannot be combined with --host or --port");
    }
    if host.as_ref().is_some_and(|value| value.trim().is_empty()) {
        bail!("--host cannot be empty");
    }
    if keyhole_executable
        .as_ref()
        .is_some_and(|value| value.trim().is_empty())
    {
        bail!("--keyhole cannot be empty");
    }
    if once && keyhole_executable.is_some() {
        bail!("--once cannot be combined with --keyhole");
    }
    let status_url = match status_url {
        Some(url) => url,
        None => status_url_from_host_port(
            host.as_deref().unwrap_or(DEFAULT_HOST),
            port.unwrap_or(DEFAULT_PORT),
        ),
    };
    Ok(Config {
        status_url,
        poll_interval,
        once,
        keyhole: keyhole_executable.map(|executable| LaunchConfig {
            executable,
            args: keyhole_args,
        }),
    })
}

fn status_url_from_host_port(host: &str, port: u16) -> String {
    let host = host.trim().trim_end_matches('/');
    let (scheme, host) = if let Some(host) = host.strip_prefix("https://") {
        ("https", host)
    } else if let Some(host) = host.strip_prefix("http://") {
        ("http", host)
    } else {
        ("http", host)
    };
    format!("{scheme}://{host}:{port}/health")
}

fn print_usage() {
    println!(
        "keyhole-dashboard [OPTIONS]\n\n\
         --status-url URL       Full status endpoint; conflicts with --host/--port\n\
         --host HOST            Hostname for host/port mode [default: {DEFAULT_HOST}]\n\
         --port PORT            Port for host/port mode [default: {DEFAULT_PORT}]\n\
         --poll-interval SECS   Refresh interval [default: 1]\n\
         --once                 Print one snapshot as JSON and exit\n\
         --keyhole EXE          Launch Keyhole and capture its log; pass its args after --\n\
         -h, --help             Show this help\n\n\
         Default status URL: http://{DEFAULT_HOST}:{DEFAULT_PORT}/health\n\n\
         Example: keyhole-dashboard --port 9090 --keyhole /path/keyhole-cli -- serve --port 9090 MODEL"
    );
}

struct Collector {
    status_url: String,
    cpu_system: System,
}

impl Collector {
    fn new(status_url: String) -> Self {
        let cpu_system = System::new_all();
        thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        Self {
            status_url,
            cpu_system,
        }
    }

    fn collect(&mut self) -> Snapshot {
        Snapshot {
            inference: inference::poll(&self.status_url)
                .unwrap_or_else(model::InferenceStatus::offline),
            gpu: gpu::read().unwrap_or_else(model::GpuStatus::unavailable),
            memory: memory::read().unwrap_or_else(model::MemoryStatus::unavailable),
            cpu: cpu::read(&mut self.cpu_system).unwrap_or_else(model::CpuStatus::unavailable),
        }
    }
}

fn run_tui(config: Config) -> Result<()> {
    let (keyhole_process, log_receiver) = match &config.keyhole {
        Some(launch) => {
            let (process, receiver) =
                keyhole::spawn(launch).map_err(|error| anyhow::anyhow!(error))?;
            (Some(process), Some(receiver))
        }
        None => (None, None),
    };
    let terminate = Arc::new(AtomicBool::new(false));
    flag::register(SIGTERM, Arc::clone(&terminate))?;
    flag::register(SIGINT, Arc::clone(&terminate))?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let result = event_loop(&mut terminal, &config, &terminate, log_receiver);
    drop(keyhole_process);
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &Config,
    terminate: &AtomicBool,
    log_receiver: Option<mpsc::Receiver<String>>,
) -> Result<()> {
    let (sender, receiver) = mpsc::channel();
    let worker_config = config.clone();
    thread::spawn(move || {
        let mut collector = Collector::new(worker_config.status_url.clone());
        loop {
            let snapshot = collector.collect();
            if sender.send(snapshot).is_err() {
                break;
            }
            thread::sleep(worker_config.poll_interval);
        }
    });

    let mut snapshot = Snapshot::default();
    let mut manual_collector = Collector::new(config.status_url.clone());
    let mut log_parser = inference::LogParser::new();
    let mut log_lines = log_receiver.as_ref().map(|_| Vec::new());
    let mut log_status = None;
    while !terminate.load(Ordering::Relaxed) {
        if let Some(log_receiver) = &log_receiver {
            while let Ok(line) = log_receiver.try_recv() {
                if let Some(lines) = &mut log_lines {
                    lines.push(line.clone());
                    if lines.len() > 200 {
                        let excess = lines.len() - 200;
                        lines.drain(..excess);
                    }
                }
                if let Some(status) = log_parser.push(&line) {
                    log_status = Some(status.clone());
                    snapshot.inference = status;
                }
            }
        }
        while let Ok(mut next) = receiver.try_recv() {
            if let Some(status) = &log_status {
                next.inference = status.clone();
            }
            snapshot = next;
        }
        terminal
            .draw(|frame| ui::draw(frame, &snapshot, &config.status_url, log_lines.as_deref()))?;
        if event::poll(Duration::from_millis(200))? {
            if let Event::Key(key) = event::read()? {
                match key.code {
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        break;
                    }
                    KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => break,
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        let mut next = manual_collector.collect();
                        if let Some(status) = &log_status {
                            next.inference = status.clone();
                        }
                        snapshot = next;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::status_url_from_host_port;

    #[test]
    fn builds_status_url_from_host_and_port() {
        assert_eq!(
            status_url_from_host_port("192.168.1.20", 8081),
            "http://192.168.1.20:8081/health"
        );
        assert_eq!(
            status_url_from_host_port("https://keyhole.local/", 8443),
            "https://keyhole.local:8443/health"
        );
    }
}
