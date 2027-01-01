use crate::keyhole::ProcessEvent;
use chrono::Utc;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_REPORT: AtomicU64 = AtomicU64::new(0);

pub struct CrashReportPaths {
    pub report: PathBuf,
    pub log: PathBuf,
}

pub fn write_crash_report(
    directory: &Path,
    source_log: &Path,
    model: &str,
    context: u64,
    executable: &Path,
    args: &[String],
    engine_version: Option<&str>,
    event: &ProcessEvent,
) -> Result<CrashReportPaths, String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create crash directory: {error}"))?;
    let sequence = NEXT_REPORT.fetch_add(1, Ordering::Relaxed);
    let base = format!(
        "crash-{}-{}-{sequence}",
        Utc::now().format("%Y%m%d-%H%M%S"),
        std::process::id()
    );
    let crash_directory = directory.join(&base);
    fs::create_dir(&crash_directory).map_err(|error| {
        format!(
            "Could not create crash folder {}: {error}",
            crash_directory.display()
        )
    })?;
    let report_path = crash_directory.join("report.md");
    let log_path = crash_directory.join("engine.log");
    fs::copy(source_log, &log_path).map_err(|error| {
        format!(
            "Could not archive engine log {} to {}: {error}",
            source_log.display(),
            log_path.display()
        )
    })?;
    let log = fs::read(&log_path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_else(|error| format!("Could not read archived log: {error}"));

    let (exit_code, signal, stopped, process_error) = match event {
        ProcessEvent::Exited {
            code,
            signal,
            stopped,
        } => (
            code.map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string()),
            signal
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_string()),
            stopped.to_string(),
            None,
        ),
        ProcessEvent::Failed(error) => (
            "n/a".to_string(),
            "n/a".to_string(),
            "unknown".to_string(),
            Some(error.clone()),
        ),
    };
    let command = std::iter::once(executable.to_string_lossy().into_owned())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    let version = engine_version.unwrap_or("unknown (no installed engine metadata)");
    let mut report = format!(
        "# Keyhole engine crash report\n\n\
         ## Run metadata\n\n\
         - Timestamp (UTC): {}\n\
         - keyhole-control version: {}\n\
         - Keyhole engine version: {version}\n\
         - Model: {model}\n\
         - Context: {context}\n\
         - Exit code: {exit_code}\n\
         - Signal: {signal}\n\
         - Stop requested: {stopped}\n\
         - Engine executable: {}\n\
         - Raw log: `{}`\n",
        Utc::now().format("%Y-%m-%d %H:%M:%S UTC"),
        env!("CARGO_PKG_VERSION"),
        executable.display(),
        log_path.display(),
    );
    if let Some(error) = process_error {
        report.push_str(&format!("- Process error: {error}\n"));
    }
    report.push_str(&format!("\n## Command\n\n```text\n{command}\n```\n"));
    report.push_str(&format!("\n## Engine output\n\n```text\n{log}\n```\n"));
    fs::write(&report_path, report).map_err(|error| {
        format!(
            "Could not write crash report {}: {error}",
            report_path.display()
        )
    })?;
    Ok(CrashReportPaths {
        report: report_path,
        log: log_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_self_contained_crash_report() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.log");
        fs::write(&source, "thread 'main' panicked at sampling.rs\n").unwrap();
        let event = ProcessEvent::Exited {
            code: Some(1),
            signal: None,
            stopped: false,
        };
        let paths = write_crash_report(
            &directory.path().join("crashes"),
            &source,
            "nemochonk-gsq-iq3s",
            131_072,
            Path::new("/engines/keyhole-engine"),
            &["serve".to_string(), "model.gguf".to_string()],
            Some("0.1.35"),
            &event,
        )
        .unwrap();

        assert!(paths.report.is_file());
        assert!(paths.log.is_file());
        assert_eq!(
            fs::read_to_string(&paths.log).unwrap(),
            "thread 'main' panicked at sampling.rs\n"
        );
        let report = fs::read_to_string(&paths.report).unwrap();
        assert!(report.contains("Keyhole engine version: 0.1.35"));
        assert!(report.contains("Model: nemochonk-gsq-iq3s"));
        assert!(report.contains("Context: 131072"));
        assert!(report.contains("Exit code: 1"));
        assert!(report.contains("thread 'main' panicked at sampling.rs"));
        assert!(report.contains(&paths.log.display().to_string()));
    }

    #[test]
    fn records_process_spawn_or_wait_failures() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.log");
        fs::write(&source, "engine output\n").unwrap();
        let event = ProcessEvent::Failed("could not wait".to_string());
        let paths = write_crash_report(
            directory.path(),
            &source,
            "model",
            4096,
            Path::new("engine"),
            &[],
            None,
            &event,
        )
        .unwrap();
        let report = fs::read_to_string(paths.report).unwrap();
        assert!(report.contains("Process error: could not wait"));
        assert!(report.contains("Keyhole engine version: unknown"));
    }
}
