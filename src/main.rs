mod assets;
mod catalog;
mod cpu;
mod crash;
mod disk;
mod fit;
mod gpu;
mod history;
mod inference;
mod keyhole;
mod keyhole_control;
mod memory;
mod model;
mod ui;

use anyhow::{anyhow, bail, Result};
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers, MouseButton,
        MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use history::History;
use inference::LogParser;
use keyhole::LaunchConfig;
use model::{utc_timestamp_now, InferenceState, InferenceStatus, LogEntry, Snapshot};
use ratatui::{backend::CrosstermBackend, Terminal};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    flag,
};
use std::{
    env,
    io::{self, IsTerminal, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);
const MIN_POLL_INTERVAL: Duration = Duration::from_millis(200);
const MAX_LOG_LINES: usize = 200;
const CRASH_REPORT_URL: &str = "https://github.com/iTroy0/Keyhole/issues/new?template=BLANK_ISSUE";

#[derive(Clone)]
struct Config {
    poll_interval: Duration,
    context: u64,
    model: String,
    catalog: catalog::Catalog,
    paths: keyhole_control::Paths,
    keyhole: LaunchConfig,
    connection: ui::ConnectionInfo,
    headless: bool,
}

fn main() -> Result<()> {
    let Some(config) = parse_args()? else {
        return Ok(());
    };
    if config.headless {
        run_headless(&config)
    } else {
        run_tui(config)
    }
}

fn confirm_missing_downloads(
    paths: &keyhole_control::Paths,
    model_id: &str,
    missing: &keyhole_control::MissingAssets,
) -> Result<bool> {
    let engine_destination = assets::engine_download_destination(paths).ok();
    if (missing.engine && engine_destination.as_ref() != Some(&paths.engine))
        || (missing.warmup && paths.warm != assets::warmup_download_destination(paths))
        || !io::stdin().is_terminal()
    {
        return Ok(false);
    }

    let mut commands = Vec::new();
    if !missing.model_shards.is_empty() {
        commands.push(format!("keyhole-control pull {model_id}"));
    }
    if missing.engine || missing.warmup {
        commands.push(String::from("keyhole-control engine download"));
    }
    println!("Missing required assets. Download them before starting the engine?");
    for command in commands {
        println!("  {command}");
    }
    print!("Download now? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn parse_args() -> Result<Option<Config>> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        print_usage();
        return Ok(None);
    }
    match args[0].as_str() {
        "-h" | "--help" => {
            print_usage();
            Ok(None)
        }
        "list" => {
            if args.len() != 1 {
                bail!("list takes no arguments");
            }
            let paths = keyhole_control::Paths::resolve().map_err(|error| anyhow!(error))?;
            let models = catalog::Catalog::load(&paths.catalog).map_err(|error| anyhow!(error))?;
            keyhole_control::print_list(&models);
            Ok(None)
        }
        "pull" => {
            if args.len() != 2 {
                bail!("usage: keyhole-control pull MODEL");
            }
            let paths = keyhole_control::Paths::resolve().map_err(|error| anyhow!(error))?;
            paths.ensure().map_err(|error| anyhow!(error))?;
            let models = catalog::Catalog::load(&paths.catalog).map_err(|error| anyhow!(error))?;
            assets::pull_model(&paths, &models, &args[1])?;
            Ok(None)
        }
        "engine" => {
            if args.len() < 2 {
                bail!("usage: keyhole-control engine list|download [VERSION]|update");
            }
            let paths = keyhole_control::Paths::resolve().map_err(|error| anyhow!(error))?;
            paths.ensure().map_err(|error| anyhow!(error))?;
            match args[1].as_str() {
                "list" if args.len() == 2 => assets::engine_list(&paths)?,
                "download" if args.len() <= 3 => {
                    assets::engine_download(&paths, args.get(2).map(String::as_str))?
                }
                "update" if args.len() == 2 => assets::engine_update(&paths)?,
                _ => bail!("usage: keyhole-control engine list|download [VERSION]|update"),
            }
            Ok(None)
        }
        "serve" => {
            let mut poll_interval = DEFAULT_POLL_INTERVAL;
            let mut headless = false;
            let mut launch_args = Vec::new();
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--headless" => headless = true,
                    "--poll-interval" => {
                        index += 1;
                        let value = args
                            .get(index)
                            .ok_or_else(|| anyhow!("--poll-interval requires seconds"))?;
                        let seconds = value
                            .parse::<f64>()
                            .map_err(|_| anyhow!("Invalid poll interval: {value}"))?;
                        if seconds <= 0.0 || !seconds.is_finite() {
                            bail!("Poll interval must be a positive number");
                        }
                        poll_interval = Duration::from_secs_f64(seconds).max(MIN_POLL_INTERVAL);
                    }
                    argument => launch_args.push(argument.to_string()),
                }
                index += 1;
            }
            let (model_id, options) =
                keyhole_control::parse_launch_args(&launch_args).map_err(|error| anyhow!(error))?;
            let models =
                catalog::Catalog::load(&options.paths.catalog).map_err(|error| anyhow!(error))?;
            let model = models
                .find_model(&model_id)
                .ok_or_else(|| anyhow!("unknown model '{model_id}'"))?;
            options.paths.ensure().map_err(|error| anyhow!(error))?;
            let hardware = fit::Hardware::read();
            let mut launch =
                keyhole_control::planned_launch_with_hardware(model, &options, hardware.as_ref());
            if let Err(error) = keyhole_control::validate_launch(model, &options, &launch) {
                let missing = keyhole_control::missing_launch_assets(model, &options, &launch);
                if !confirm_missing_downloads(&options.paths, &model.id, &missing)? {
                    return Err(anyhow!(error));
                }
                if !missing.model_shards.is_empty() {
                    assets::pull_model(&options.paths, &models, &model.id)?;
                }
                if missing.engine || missing.warmup {
                    let installed_version =
                        assets::installed_engine_version(&options.paths, &options.paths.engine);
                    assets::engine_download(&options.paths, installed_version.as_deref())?;
                }
                launch = keyhole_control::planned_launch_with_hardware(
                    model,
                    &options,
                    hardware.as_ref(),
                );
                keyhole_control::validate_launch(model, &options, &launch)
                    .map_err(|error| anyhow!(error))?;
            }
            let model_name = model.id.clone();
            let connection = ui::ConnectionInfo {
                port: options.port,
                lan_addresses: options.address.clone(),
                api_key: options.api_key.clone(),
            };
            Ok(Some(Config {
                poll_interval,
                context: options.context,
                model: model_name,
                catalog: models,
                paths: options.paths.clone(),
                connection,
                keyhole: LaunchConfig {
                    executable: launch.program,
                    args: launch.args,
                    env: launch.env,
                    stop_dir: launch.stop_dir,
                    log_dir: options.paths.data.join("logs"),
                },
                headless,
            }))
        }
        command => bail!("Unknown command '{command}'\n\n{}", usage()),
    }
}

fn usage() -> &'static str {
    "Usage: keyhole-control serve MODEL [--headless] [options]\n\
     \n\
     Commands:\n\
       serve MODEL          Start keyhole-engine and show the dashboard\n\
       list                 List models from models.toml\n\
       pull MODEL           Download a model and its optional assets\n\
       engine list          List recent Keyhole engine releases\n\
       engine download VERSION  Download and install an engine release (latest if omitted)\n\
       engine update        Install the latest Keyhole engine release\n\
     \n\
     Serve options:\n\
       --headless           Print engine logs instead of starting the TUI\n\
       --poll-interval SECS Hardware refresh interval (default: 2)\n\
       --faster-reading     Enable fast prompt reading (default)\n\
       --no-faster-reading  Disable fast prompt reading\n\
       --ctx N|NK|NM|NG     Context size (default: 32768)\n\
       --ram-gb GB          Override automatic NemoChonk RAM fitting\n\
       --park N             KEYHOLE_PARK value (default: 2; 0 disables parking)\n\
       --port PORT          Engine port (default: 8080)\n\
       --lan                Listen on all local addresses; reuse or generate a LAN key\n\
       --lan-filter ADDRS   LAN destination IPv4/IPv6 addresses, comma-separated\n\
       --api-key KEY        LAN API key; also enables LAN (not saved)\n\
       -h, --help           Show this help\n\
     \n\
     Data defaults to $XDG_DATA_HOME/keyhole-control or ~/.local/share/keyhole-control.\n\
     models.toml is created there on first use; KEYHOLE_CONTROL_MODELS_TOML overrides its path.\n\
     config.toml stores optional port/context/fast-reading/park defaults and generated LAN keys.\n\
     KEYHOLE_CONTROL_CONFIG overrides the config path; KEYHOLE_CONTROL_MODELS, KEYHOLE_CONTROL_ENGINE, KEYHOLE_CONTROL_WARM,\n\
     and KEYHOLE_ROOT override asset paths.\n\
     NemoChonk fitting uses detected RAM/VRAM; KEYHOLE_RAM_GB or --ram-gb overrides it.\n\
     Model pulls use models.toml; engine downloads use verified Keyhole GitHub releases.\n\
     Rig locking is not implemented yet.\n\
     \n\
     Controls: 1-8 select panes, Tab/Left/Right cycle tabs, r restarts after a crash, q or Ctrl-C quits."
}

fn print_usage() {
    println!("{}", usage());
}

struct Collector {
    cpu_reader: cpu::CpuReader,
    disk_reader: disk::DiskReader,
    gpu_reader: gpu::GpuReader,
}

impl Collector {
    fn new() -> Result<Self, String> {
        Ok(Self {
            cpu_reader: cpu::CpuReader::new()?,
            disk_reader: disk::DiskReader::new(),
            gpu_reader: gpu::GpuReader::new(),
        })
    }

    fn collect(&mut self) -> Snapshot {
        Snapshot {
            inference: InferenceStatus::default(),
            gpu: self
                .gpu_reader
                .read()
                .unwrap_or_else(model::GpuStatus::unavailable),
            memory: memory::read().unwrap_or_else(model::MemoryStatus::unavailable),
            cpu: self
                .cpu_reader
                .read()
                .unwrap_or_else(model::CpuStatus::unavailable),
            disk: self
                .disk_reader
                .read()
                .unwrap_or_else(model::DiskStatus::unavailable),
        }
    }
}

fn run_tui(config: Config) -> Result<()> {
    let (mut keyhole_process, mut output) =
        keyhole::spawn(&config.keyhole).map_err(|error| anyhow!(error))?;

    let terminate = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&terminate))?;
    flag::register(SIGTERM, Arc::clone(&terminate))?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let mut log_lines: Vec<LogEntry> = Vec::new();
    let result = event_loop(
        &mut terminal,
        &config,
        &terminate,
        &mut keyhole_process,
        &mut output,
        &mut log_lines,
    );
    let _ = keyhole_process.shutdown();
    output.finish();
    for line in output.drain() {
        if log_lines.len() >= MAX_LOG_LINES {
            log_lines.remove(0);
        }
        log_lines.push(LogEntry {
            timestamp: utc_timestamp_now(),
            line,
        });
    }
    drop(keyhole_process);

    let cleanup_result: Result<()> = (|| {
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            DisableMouseCapture,
            LeaveAlternateScreen
        )?;
        terminal.show_cursor()?;
        Ok(())
    })();
    let replay_result = write_log_replay(io::stdout(), &log_lines);
    result?;
    cleanup_result?;
    replay_result?;
    Ok(())
}

fn run_headless(config: &Config) -> Result<()> {
    let (mut process, mut output) =
        keyhole::spawn(&config.keyhole).map_err(|error| anyhow!(error))?;
    let terminate = Arc::new(AtomicBool::new(false));
    flag::register(SIGINT, Arc::clone(&terminate))?;
    flag::register(SIGTERM, Arc::clone(&terminate))?;
    eprintln!("Starting keyhole-engine for {}", config.model);
    while !terminate.load(Ordering::Relaxed) {
        for line in output.drain() {
            eprintln!("{line}");
        }
        if let Some(event) = process.poll() {
            print_process_event(&event);
            output.finish();
            for line in output.drain() {
                eprintln!("{line}");
            }
            if process_failed(&event) {
                eprintln!("{}", archive_crash(config, &output.log_file, &event));
            }
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = process.shutdown();
    output.finish();
    for line in output.drain() {
        eprintln!("{line}");
    }
    Ok(())
}

fn scrollable_line_count(
    selected_tab: ui::Tab,
    snapshot: &Snapshot,
    log_lines: &[LogEntry],
    terminal_width: u16,
) -> usize {
    match selected_tab {
        ui::Tab::Log => log_lines.len(),
        ui::Tab::Crashes => {
            ui::crash_line_count(snapshot.inference.error.as_deref(), terminal_width)
        }
        _ => 0,
    }
}

fn process_failed(event: &keyhole::ProcessEvent) -> bool {
    match event {
        keyhole::ProcessEvent::Exited { code, stopped, .. } => !stopped && code != &Some(0),
        keyhole::ProcessEvent::Failed(_) => true,
    }
}

fn archive_crash(
    config: &Config,
    source_log: &std::path::Path,
    event: &keyhole::ProcessEvent,
) -> String {
    let engine_version =
        assets::installed_engine_version(&config.paths, &config.keyhole.executable);
    match crash::write_crash_report(
        &config.paths.data.join("crashes"),
        source_log,
        &config.model,
        config.context,
        &config.keyhole.executable,
        &config.keyhole.args,
        &config.keyhole.env,
        engine_version.as_deref(),
        event,
    ) {
        Ok(paths) => format!(
            "Crash report: {}; archived log: {}; please submit the crash report to {}",
            paths.report.display(),
            paths.log.display(),
            CRASH_REPORT_URL
        ),
        Err(error) => format!(
            "Could not write crash report: {error}; raw log: {}",
            source_log.display()
        ),
    }
}

fn print_process_event(event: &keyhole::ProcessEvent) {
    match event {
        keyhole::ProcessEvent::Exited {
            code,
            signal,
            stopped,
        } => {
            if *stopped {
                eprintln!("keyhole-engine stopped");
            } else if *code == Some(0) {
                eprintln!("keyhole-engine exited");
            } else {
                eprintln!("keyhole-engine exited: code={code:?}, signal={signal:?}");
            }
        }
        keyhole::ProcessEvent::Failed(error) => eprintln!("{error}"),
    }
}

fn write_log_replay(mut output: impl io::Write, lines: &[LogEntry]) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    writeln!(output, "\nkeyhole engine log (buffered):")?;
    for entry in lines {
        writeln!(output, "{}", entry.line)?;
    }
    output.flush()
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &Config,
    terminate: &Arc<AtomicBool>,
    process: &mut keyhole::KeyholeProcess,
    output: &mut keyhole::KeyholeOutput,
    log_lines: &mut Vec<LogEntry>,
) -> Result<()> {
    let poll_interval = config.poll_interval;
    let worker_terminate = Arc::clone(terminate);
    let (sender, receiver) = mpsc::channel();

    thread::spawn(move || {
        let mut collector = match Collector::new() {
            Ok(collector) => collector,
            Err(error) => {
                let cpu = model::CpuStatus::unavailable(error);
                let _ = sender.send(Snapshot {
                    cpu,
                    ..Snapshot::default()
                });
                return;
            }
        };
        while !worker_terminate.load(Ordering::Relaxed) {
            let snapshot = collector.collect();
            if sender.send(snapshot).is_err() {
                break;
            }
            thread::sleep(poll_interval);
        }
    });
    let mut log_parser = LogParser::new()
        .with_context(config.context)
        .with_model(config.model.clone())
        .with_catalog(&config.catalog);
    let mut log_status = log_parser.status();
    log_status.detail = format!("Starting keyhole-engine for {}", config.model);
    let mut snapshot = Snapshot {
        inference: log_status.clone(),
        ..Snapshot::default()
    };
    let mut history = History::default();
    let mut selected_tab = ui::Tab::Overview;
    let mut log_scroll = 0;
    let mut logo_tick = 0_u64;
    let mut last_logo_frame = Instant::now();
    let mut process_active = true;
    let mut restart_available = false;
    let mut assets_info = assets::asset_info(&config.paths, &config.catalog, &config.model);

    let mut click_regions = {
        let mut regions = Vec::new();
        terminal.draw(|frame| {
            regions = ui::draw(
                frame,
                &snapshot,
                &history,
                ui::TabData {
                    assets: &assets_info,
                    log_lines: log_lines.as_slice(),
                    requests: log_parser.requests(),
                    connection: &config.connection,
                    log_scroll,
                    logo_tick,
                },
                selected_tab,
            );
        })?;
        regions
    };

    while !terminate.load(Ordering::Relaxed) {
        let mut should_draw = false;
        let terminal_size = terminal.size()?;
        let log_page_size = ui::log_page_size(terminal_size.height);

        for line in output.drain() {
            let entry = LogEntry {
                timestamp: utc_timestamp_now(),
                line,
            };
            let parsed_status = log_parser.push_at(&entry.line, entry.timestamp.clone());
            if log_lines.len() >= MAX_LOG_LINES {
                log_lines.remove(0);
            }
            log_lines.push(entry);
            if selected_tab == ui::Tab::Log {
                if log_scroll > 0 {
                    log_scroll = log_scroll.saturating_add(1);
                }
                log_scroll = ui::clamp_log_scroll(log_scroll, log_lines.len(), log_page_size);
            }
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

        if process_active {
            if let Some(event) = process.poll() {
                process_active = false;
                let failed = process_failed(&event);
                match &event {
                    keyhole::ProcessEvent::Exited {
                        code,
                        signal,
                        stopped,
                    } => {
                        log_status.state = if failed {
                            InferenceState::Error
                        } else {
                            InferenceState::Offline
                        };
                        log_status.detail = if *stopped {
                            "keyhole-engine stopped".to_string()
                        } else if failed {
                            format!("keyhole-engine exited: code={code:?}, signal={signal:?}")
                        } else {
                            "keyhole-engine exited".to_string()
                        };
                        log_status.error = if failed {
                            Some(log_status.detail.clone())
                        } else {
                            None
                        };
                    }
                    keyhole::ProcessEvent::Failed(error) => {
                        log_status.state = InferenceState::Error;
                        log_status.detail = error.clone();
                        log_status.error = Some(error.clone());
                    }
                }
                output.finish();
                for line in output.drain() {
                    if log_lines.len() >= MAX_LOG_LINES {
                        log_lines.remove(0);
                    }
                    log_lines.push(LogEntry {
                        timestamp: utc_timestamp_now(),
                        line,
                    });
                }
                if failed {
                    restart_available = true;
                    selected_tab = ui::Tab::Crashes;
                    log_scroll = 0;
                    let diagnostic = archive_crash(config, &output.log_file, &event);
                    log_status.error = Some(format!("{}; {diagnostic}", log_status.detail));
                    if log_lines.len() >= MAX_LOG_LINES {
                        log_lines.remove(0);
                    }
                    log_lines.push(LogEntry {
                        timestamp: utc_timestamp_now(),
                        line: diagnostic,
                    });
                }
                snapshot.inference = log_status.clone();
                history.update(&snapshot);
                should_draw = true;
                if !failed {
                    break;
                }
            }
        }

        let animation_interval = match snapshot.inference.state {
            InferenceState::Reading
            | InferenceState::Writing
            | InferenceState::LookingAtPictures => Some(Duration::from_millis(100)),
            InferenceState::Ready | InferenceState::Idle => Some(Duration::from_millis(250)),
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
            match event::read()? {
                Event::Key(key) => {
                    match key.code {
                        KeyCode::Char('r') if restart_available && !process_active => {
                            let _ = process.shutdown();
                            match keyhole::spawn(&config.keyhole) {
                                Ok((new_process, new_output)) => {
                                    *process = new_process;
                                    *output = new_output;
                                    process_active = true;
                                    restart_available = false;
                                    log_parser = LogParser::new()
                                        .with_context(config.context)
                                        .with_model(config.model.clone())
                                        .with_catalog(&config.catalog);
                                    log_status = log_parser.status();
                                    log_status.detail =
                                        format!("Restarting keyhole-engine for {}", config.model);
                                    history = History::default();
                                    selected_tab = ui::Tab::Overview;
                                    log_scroll = 0;
                                }
                                Err(error) => {
                                    log_status.state = InferenceState::Error;
                                    log_status.detail =
                                        format!("Could not restart keyhole-engine: {error}");
                                    log_status.error = Some(format!(
                                        "{}; raw log: {}",
                                        log_status.detail,
                                        output.log_file.display()
                                    ));
                                }
                            }
                            snapshot.inference = log_status.clone();
                            history.update(&snapshot);
                        }
                        KeyCode::Char('q') => break,
                        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            break
                        }
                        KeyCode::Tab | KeyCode::Right => {
                            selected_tab = selected_tab.next();
                            log_scroll = 0;
                        }
                        KeyCode::BackTab | KeyCode::Left => {
                            selected_tab = selected_tab.previous();
                            log_scroll = 0;
                        }
                        KeyCode::Up if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) => {
                            log_scroll = ui::clamp_log_scroll(
                                log_scroll.saturating_add(1),
                                scrollable_line_count(
                                    selected_tab,
                                    &snapshot,
                                    log_lines,
                                    terminal_size.width,
                                ),
                                log_page_size,
                            );
                        }
                        KeyCode::Down
                            if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) =>
                        {
                            log_scroll = ui::clamp_log_scroll(
                                log_scroll.saturating_sub(1),
                                scrollable_line_count(
                                    selected_tab,
                                    &snapshot,
                                    log_lines,
                                    terminal_size.width,
                                ),
                                log_page_size,
                            );
                        }
                        KeyCode::PageUp
                            if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) =>
                        {
                            log_scroll = ui::clamp_log_scroll(
                                log_scroll.saturating_add(log_page_size),
                                scrollable_line_count(
                                    selected_tab,
                                    &snapshot,
                                    log_lines,
                                    terminal_size.width,
                                ),
                                log_page_size,
                            );
                        }
                        KeyCode::PageDown
                            if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) =>
                        {
                            log_scroll = ui::clamp_log_scroll(
                                log_scroll.saturating_sub(log_page_size),
                                scrollable_line_count(
                                    selected_tab,
                                    &snapshot,
                                    log_lines,
                                    terminal_size.width,
                                ),
                                log_page_size,
                            );
                        }
                        KeyCode::Char(digit @ '1'..='9') => {
                            if let Some(tab) = ui::Tab::from_digit(digit) {
                                if tab != selected_tab {
                                    log_scroll = 0;
                                }
                                selected_tab = tab;
                            }
                        }
                        _ => {}
                    }
                    should_draw = true;
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        if let Some(tab) = ui::tab_at(&click_regions, mouse.column, mouse.row) {
                            if tab != selected_tab {
                                log_scroll = 0;
                            }
                            selected_tab = tab;
                            should_draw = true;
                        }
                    }
                    MouseEventKind::ScrollUp
                        if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) =>
                    {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_add(1),
                            scrollable_line_count(
                                selected_tab,
                                &snapshot,
                                log_lines,
                                terminal_size.width,
                            ),
                            log_page_size,
                        );
                        should_draw = true;
                    }
                    MouseEventKind::ScrollDown
                        if matches!(selected_tab, ui::Tab::Log | ui::Tab::Crashes) =>
                    {
                        log_scroll = ui::clamp_log_scroll(
                            log_scroll.saturating_sub(1),
                            scrollable_line_count(
                                selected_tab,
                                &snapshot,
                                log_lines,
                                terminal_size.width,
                            ),
                            log_page_size,
                        );
                        should_draw = true;
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        if should_draw {
            if selected_tab == ui::Tab::Assets {
                assets_info = assets::asset_info(&config.paths, &config.catalog, &config.model);
            }
            terminal.draw(|frame| {
                click_regions = ui::draw(
                    frame,
                    &snapshot,
                    &history,
                    ui::TabData {
                        assets: &assets_info,
                        log_lines: log_lines.as_slice(),
                        requests: log_parser.requests(),
                        connection: &config.connection,
                        log_scroll,
                        logo_tick,
                    },
                    selected_tab,
                );
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{write_log_replay, MIN_POLL_INTERVAL};
    use crate::keyhole_control::parse_context;
    use crate::model::LogEntry;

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
    fn poll_interval_is_clamped_to_a_minimum() {
        assert_eq!(
            std::time::Duration::from_secs_f64(0.05).max(MIN_POLL_INTERVAL),
            MIN_POLL_INTERVAL
        );
        assert_eq!(
            std::time::Duration::from_secs_f64(5.0).max(MIN_POLL_INTERVAL),
            std::time::Duration::from_secs(5)
        );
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
            "\nkeyhole engine log (buffered):\nfirst line\nsecond line\n"
        );
    }

    #[test]
    fn empty_log_replay_is_silent() {
        let mut output = Vec::new();
        write_log_replay(&mut output, &[]).unwrap();
        assert!(output.is_empty());
    }
}
