mod cpu;
mod disk;
mod gpu;
mod history;
mod inference;
mod keyhole;
mod memory;
mod model;
mod ui;

use anyhow::{anyhow, bail, Result};
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use history::History;
use inference::LogParser;
use keyhole::LaunchConfig;
use model::{utc_timestamp_now, InferenceStatus, LogEntry, Snapshot};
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
    time::{Duration, Instant},
};
use sysinfo::{System, MINIMUM_CPU_UPDATE_INTERVAL};

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);
const MAX_LOG_LINES: usize = 200;

#[derive(Clone)]
struct Config {
    poll_interval: Duration,
    context: Option<u64>,
    keyhole: LaunchConfig,
}

fn main() -> Result<()> {
    let Some(config) = parse_args()? else {
        return Ok(());
    };
    run_tui(config)
}

fn parse_args() -> Result<Option<Config>> {
    let mut poll_interval = DEFAULT_POLL_INTERVAL;
    let mut context = None;
    let mut keyhole_executable = None;
    let mut keyhole_args = Vec::new();
    let mut args = env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--keyhole" => {
                keyhole_executable = Some(
                    args.next()
                        .ok_or_else(|| anyhow!("--keyhole requires an executable"))?,
                );
            }
            "--poll-interval" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow!("--poll-interval requires seconds"))?;
                let seconds = value
                    .parse::<f64>()
                    .map_err(|_| anyhow!("Invalid poll interval: {value}"))?;
                if seconds <= 0.0 || !seconds.is_finite() {
                    bail!("Poll interval must be a positive number");
                }
                poll_interval = Duration::from_secs_f64(seconds);
            }
            "--context" => {
                let value = args
                    .next()
                    .ok_or_else(|| anyhow!("--context requires a context size"))?;
                context = Some(parse_context(&value)?);
            }
            "--" => {
                if keyhole_executable.is_none() {
                    bail!("--keyhole EXECUTABLE is required before --");
                }
                keyhole_args.extend(args);
                break;
            }
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            _ => bail!("Unknown argument: {arg}\n\n{}", usage()),
        }
    }

    let executable = match keyhole_executable {
        Some(executable) => executable,
        None => bail!("--keyhole EXECUTABLE is required\n\n{}", usage()),
    };
    Ok(Some(Config {
        poll_interval,
        context,
        keyhole: LaunchConfig {
            executable,
            args: keyhole_args,
        },
    }))
}

fn parse_context(value: &str) -> Result<u64> {
    let (digits, multiplier) = match value.as_bytes().last().copied() {
        Some(b'k') | Some(b'K') => (&value[..value.len() - 1], 1024_u64),
        Some(b'm') | Some(b'M') => (&value[..value.len() - 1], 1024_u64 * 1024),
        Some(b'g') | Some(b'G') => (&value[..value.len() - 1], 1024_u64 * 1024 * 1024),
        _ => (value, 1),
    };
    let number = digits
        .parse::<u64>()
        .map_err(|_| anyhow!("Invalid context size: {value}"))?;
    let parsed = number
        .checked_mul(multiplier)
        .ok_or_else(|| anyhow!("Context size is too large: {value}"))?;
    if parsed == 0 {
        bail!("Context size must be greater than zero");
    }
    Ok(parsed)
}

fn usage() -> &'static str {
    "Usage: keyhole-dashboard --keyhole EXECUTABLE -- [Keyhole args...]\n\
     \n\
     Options:\n\
       --keyhole EXECUTABLE  Launch Keyhole and parse its CLI output (required)\n\
       --poll-interval SECS  Hardware refresh interval (default: 2)\n\
       --context N          Total context size for the writing gauge (dashboard only; examples: 4096, 128k, 2m)\n\
       -h, --help            Show this help\n\
     \n\
     Example:\n\
       keyhole-dashboard --keyhole keyhole -- --model /path/to/model\n\
     \n\
     Controls: 1-5 select panes, Tab/Left/Right cycle tabs, q or Ctrl-C quits."
}

fn print_usage() {
    println!("{}", usage());
}

struct Collector {
    cpu_system: System,
    disk_reader: disk::DiskReader,
}

impl Collector {
    fn new() -> Self {
        let mut cpu_system = System::new();
        cpu_system.refresh_cpu_all();
        thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        Self {
            cpu_system,
            disk_reader: disk::DiskReader::new(),
        }
    }

    fn collect(&mut self) -> Snapshot {
        self.cpu_system.refresh_cpu_all();
        Snapshot {
            inference: InferenceStatus::default(),
            gpu: gpu::read().unwrap_or_else(model::GpuStatus::unavailable),
            memory: memory::read().unwrap_or_else(model::MemoryStatus::unavailable),
            cpu: cpu::read(&mut self.cpu_system).unwrap_or_else(model::CpuStatus::unavailable),
            disk: self
                .disk_reader
                .read()
                .unwrap_or_else(model::DiskStatus::unavailable),
        }
    }
}

fn is_auto_selected_nano(name: &str) -> bool {
    let normalized: String = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "nemochonk" | "nemochonknano" | "nemochonknano95ba7bpreview"
    )
}

fn keyhole_model_code(args: &[String]) -> Option<String> {
    let mut command = None;
    let mut model = None;
    let mut parse_flags = true;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if parse_flags && arg == "--" {
            parse_flags = false;
            index += 1;
            continue;
        }
        if parse_flags && arg.starts_with('-') && arg != "-" {
            let flag = arg.split('=').next().unwrap_or(arg);
            let takes_value = matches!(
                flag,
                "--ctx"
                    | "--port"
                    | "--ram-gb"
                    | "--presence-penalty"
                    | "--repetition-penalty"
                    | "--models"
                    | "--from"
            );
            index += if takes_value && !arg.contains('=') {
                2
            } else {
                1
            };
            continue;
        }
        if command.is_none() {
            command = Some(arg.as_str());
        } else if model.is_none() {
            model = Some(arg.clone());
        }
        index += 1;
    }

    if matches!(
        command,
        Some("serve") | Some("run") | Some("start") | Some("up")
    ) {
        model.filter(|name| !is_auto_selected_nano(name))
    } else {
        None
    }
}

fn run_tui(config: Config) -> Result<()> {
    let (keyhole_process, log_receiver) =
        keyhole::spawn(&config.keyhole).map_err(|error| anyhow!(error))?;

    let terminate = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&terminate))?;
    flag::register(SIGTERM, Arc::clone(&terminate))?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut log_lines: Vec<LogEntry> = Vec::new();
    let result = event_loop(
        &mut terminal,
        &config,
        &terminate,
        log_receiver,
        &mut log_lines,
    );
    drop(keyhole_process);

    let cleanup_result: Result<()> = (|| {
        disable_raw_mode()?;
        execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
        terminal.show_cursor()?;
        Ok(())
    })();
    let replay_result = write_log_replay(io::stdout(), &log_lines);
    result?;
    cleanup_result?;
    replay_result?;
    Ok(())
}

fn write_log_replay(mut output: impl io::Write, lines: &[LogEntry]) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    writeln!(output, "\nKeyhole log (buffered):")?;
    for entry in lines {
        writeln!(output, "{}", entry.line)?;
    }
    output.flush()
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &Config,
    terminate: &Arc<AtomicBool>,
    log_receiver: mpsc::Receiver<String>,
    log_lines: &mut Vec<LogEntry>,
) -> Result<()> {
    let poll_interval = config.poll_interval;
    let worker_terminate = Arc::clone(terminate);
    let (sender, receiver) = mpsc::channel();

    thread::spawn(move || {
        let mut collector = Collector::new();
        while !worker_terminate.load(Ordering::Relaxed) {
            let snapshot = collector.collect();
            if sender.send(snapshot).is_err() {
                break;
            }
            thread::sleep(poll_interval);
        }
    });
    let mut log_parser = LogParser::new();
    let mut log_status = InferenceStatus::default();
    if let Some(context) = config.context {
        log_parser = log_parser.with_context(context);
        log_status.context = Some(context);
    }
    if let Some(code) = keyhole_model_code(&config.keyhole.args) {
        log_parser = log_parser.with_model_code(code.clone());
        log_status.model = code;
    }
    let mut snapshot = Snapshot {
        inference: log_status.clone(),
        ..Snapshot::default()
    };
    let mut history = History::default();
    let mut selected_tab = ui::Tab::Overview;
    let mut log_scroll = 0;
    let mut logo_tick = 0_u64;
    let mut last_logo_frame = Instant::now();

    terminal.draw(|frame| {
        ui::draw(
            frame,
            &snapshot,
            &history,
            ui::TabData {
                log_lines: log_lines.as_slice(),
                requests: log_parser.requests(),
                log_scroll,
                logo_tick,
            },
            selected_tab,
        )
    })?;

    while !terminate.load(Ordering::Relaxed) {
        let mut should_draw = false;
        let log_page_size = ui::log_page_size(terminal.size()?.height);

        while let Ok(line) = log_receiver.try_recv() {
            let entry = LogEntry {
                timestamp: utc_timestamp_now(),
                line,
            };
            let parsed_status = log_parser.push_at(&entry.line, entry.timestamp.clone());
            if log_lines.len() >= MAX_LOG_LINES {
                log_lines.remove(0);
            }
            log_lines.push(entry);
            if log_scroll > 0 {
                log_scroll = log_scroll.saturating_add(1);
            }
            log_scroll = ui::clamp_log_scroll(log_scroll, log_lines.len(), log_page_size);
            if let Some(status) = parsed_status {
                log_status = status.clone();
                snapshot.inference = status;
                history.update(&snapshot);
            }
            should_draw = true;
        }

        while let Ok(mut next) = receiver.try_recv() {
            next.inference = log_status.clone();
            snapshot = next;
            history.update(&snapshot);
            should_draw = true;
        }

        let animation_interval = match snapshot.inference.state.as_str() {
            "Reading" | "Writing" | "Looking at pictures" => Some(Duration::from_millis(100)),
            "Ready" | "Idle" => Some(Duration::from_millis(250)),
            _ => None,
        };
        if let Some(interval) = animation_interval {
            let now = Instant::now();
            if now.duration_since(last_logo_frame) >= interval {
                logo_tick = logo_tick.wrapping_add(1);
                last_logo_frame = now;
                if selected_tab == ui::Tab::Overview {
                    should_draw = true;
                }
            }
        }

        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Tab | KeyCode::Right => selected_tab = selected_tab.next(),
                    KeyCode::BackTab | KeyCode::Left => selected_tab = selected_tab.previous(),
                    KeyCode::Up if selected_tab == ui::Tab::Log => {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_add(1),
                            log_lines.len(),
                            log_page_size,
                        );
                    }
                    KeyCode::Down if selected_tab == ui::Tab::Log => {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_sub(1),
                            log_lines.len(),
                            log_page_size,
                        );
                    }
                    KeyCode::PageUp if selected_tab == ui::Tab::Log => {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_add(log_page_size),
                            log_lines.len(),
                            log_page_size,
                        );
                    }
                    KeyCode::PageDown if selected_tab == ui::Tab::Log => {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_sub(log_page_size),
                            log_lines.len(),
                            log_page_size,
                        );
                    }
                    KeyCode::Char(digit @ '1'..='9') => {
                        if let Some(tab) = ui::Tab::from_digit(digit) {
                            selected_tab = tab;
                        }
                    }
                    _ => {}
                }
                should_draw = true;
            }
        }

        if should_draw {
            terminal.draw(|frame| {
                ui::draw(
                    frame,
                    &snapshot,
                    &history,
                    ui::TabData {
                        log_lines: log_lines.as_slice(),
                        requests: log_parser.requests(),
                        log_scroll,
                        logo_tick,
                    },
                    selected_tab,
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{keyhole_model_code, parse_context, write_log_replay};
    use crate::model::LogEntry;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn parses_plain_and_suffixed_token_counts() {
        assert_eq!(parse_context("160").unwrap(), 160);
        assert_eq!(parse_context("128k").unwrap(), 131_072);
        assert_eq!(parse_context("2M").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_context("1g").unwrap(), 1024 * 1024 * 1024);
    }

    #[test]
    fn rejects_invalid_or_overflowing_token_counts() {
        for value in ["0", "0k", "nope", "1.5k", "k", "-1"] {
            assert!(parse_context(value).is_err(), "accepted {value}");
        }
        assert!(parse_context(&format!("{}k", u64::MAX)).is_err());
    }

    #[test]
    fn log_replay_preserves_buffered_lines() {
        let lines = vec![
            LogEntry {
                timestamp: "12:00:00".into(),
                line: "first line".into(),
            },
            LogEntry {
                timestamp: "12:00:01".into(),
                line: "second line".into(),
            },
        ];
        let mut output = Vec::new();
        write_log_replay(&mut output, &lines).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "\nKeyhole log (buffered):\nfirst line\nsecond line\n"
        );
    }

    #[test]
    fn empty_log_replay_is_silent() {
        let mut output = Vec::new();
        write_log_replay(&mut output, &[]).unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn extracts_explicit_keyhole_model_code() {
        let arguments = args(&[
            "serve",
            "--port",
            "9090",
            "--faster-reading",
            "--ctx",
            "128k",
            "nemochonk-gsq-iq3s",
        ]);
        assert_eq!(
            keyhole_model_code(&arguments),
            Some("nemochonk-gsq-iq3s".to_string())
        );
    }

    #[test]
    fn skips_flag_values_before_and_after_the_command() {
        let arguments = args(&[
            "--models",
            "/tmp/models",
            "serve",
            "--ctx=128k",
            "nemochonk-gsq-iq3s",
            "--from",
            "/tmp/other",
        ]);
        assert_eq!(
            keyhole_model_code(&arguments),
            Some("nemochonk-gsq-iq3s".to_string())
        );
    }

    #[test]
    fn auto_selected_nano_name_uses_the_serving_fallback() {
        assert_eq!(keyhole_model_code(&args(&["serve", "nemochonk"])), None);
        assert_eq!(keyhole_model_code(&args(&["serve"])), None);
    }
}
