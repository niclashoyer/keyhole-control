use crate::model::{InferenceState, InferenceStatus, RequestRecord};
use regex::Regex;

const MAX_REQUESTS: usize = 50;

/// Maps full serving names to short model codes.
///
/// FIXME: hardcoded for now; this should eventually be provided properly
/// by the keyhole CLI instead.
fn short_model_code(name: &str) -> String {
    match name {
        "NemoChonk-Nano-95B-A7B-Preview-GSQ-RCO-IQ3_S" => "nemochonk-gsq-iq3s".to_string(),
        _ => name.to_string(),
    }
}

struct LogPatterns {
    loaded: Regex,
    serving: Regex,
    serving_context: Regex,
    now_write: Regex,
    now_read: Regex,
    now_reading: Regex,
    pictures: Regex,
    record: Regex,
}

impl LogPatterns {
    fn new() -> Self {
        Self {
            loaded: Regex::new(r"^loaded in ([\d.]+) s: (\d+) experts in VRAM, room for (\d+) in RAM( \(NOT locked\))?")
                .expect("valid loaded regex"),
            serving: Regex::new(r"^serving (\S+)").expect("valid serving regex"),
            serving_context: Regex::new(r"context of (\d+) tokens")
                .expect("valid serving context regex"),
            now_write: Regex::new(r"^now \S+: written (\d+) in ([\d.]+) s")
                .expect("valid write regex"),
            now_read: Regex::new(r"^now \S+: read (\d+) of (\d+) in ([\d.]+) s")
                .expect("valid read regex"),
            now_reading: Regex::new(r"^now \S+: reading (\d+) of (\d+) prompt tokens")
                .expect("valid reading regex"),
            pictures: Regex::new(r"^now \S+: looking at (\d+) new pictures?")
                .expect("valid pictures regex"),
            record: Regex::new(
                r"^(\S+): (\d+) prompt tokens, (?:(\d+) kept, )?(?:(\d+) run in ([\d.]+) s = ([\d.]+) tok/s; )?(\d+) written in ([\d.]+) s = ([\d.]+) tok/s",
            )
            .expect("valid request regex"),
        }
    }
}

pub struct LogParser {
    status: InferenceStatus,
    patterns: LogPatterns,
    requests: Vec<RequestRecord>,
    context_override: Option<u64>,
}

impl LogParser {
    pub fn new() -> Self {
        Self {
            status: InferenceStatus::default(),
            patterns: LogPatterns::new(),
            requests: Vec::new(),
            context_override: None,
        }
    }

    pub fn with_context(mut self, context: u64) -> Self {
        self.context_override = Some(context);
        self.status.context = Some(context);
        self
    }

    pub fn requests(&self) -> &[RequestRecord] {
        &self.requests
    }

    /// Applies one `keyhole-cli serve --json` lifecycle event.
    ///
    /// The JSON stream does not contain token-level inference statistics; those
    /// continue to come from `push_at` when engine stderr is available.
    pub fn push_json(&mut self, line: &str) -> Option<InferenceStatus> {
        let value: serde_json::Value = serde_json::from_str(line).ok()?;
        let event = value.get("event")?.as_str()?;
        let model = value.get("model").and_then(serde_json::Value::as_str);
        let context = value.get("context").and_then(serde_json::Value::as_u64);
        let Self {
            status,
            context_override,
            ..
        } = self;

        match event {
            "start" => {
                status.state = InferenceState::Starting;
                if let Some(model) = model {
                    status.model = short_model_code(model);
                }
                status.context = (*context_override).or(context);
                status.detail = format!("Keyhole CLI: {event}");
                status.error = None;
            }
            "waiting" | "loading" => {
                status.state = InferenceState::Starting;
                status.detail = format!("Keyhole CLI: {event}");
            }
            "ready" => {
                status.state = InferenceState::Ready;
                if let Some(model) = model {
                    status.model = short_model_code(model);
                }
                status.context = (*context_override).or(context).or(status.context);
                status.tokens = None;
                status.prompt_tokens = None;
                status.reading_total = None;
                status.read_tok_per_sec = None;
                status.write_tok_per_sec = None;
                status.detail = format!("Keyhole CLI: {event}");
                status.error = None;
            }
            "done" => {
                status.state = InferenceState::Offline;
                status.detail = format!("Keyhole CLI: {event}");
                status.error = None;
            }
            "error" => {
                status.state = InferenceState::Error;
                status.error = value
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
                    .or_else(|| Some(format!("Keyhole CLI: {event}")));
                status.detail = status.error.clone().unwrap_or_default();
            }
            _ => return None,
        }
        Some(status.clone())
    }

    #[cfg(test)]
    pub fn push(&mut self, line: &str) -> Option<InferenceStatus> {
        self.push_at(line, crate::model::utc_timestamp_now())
    }

    pub fn push_at(&mut self, line: &str, timestamp: String) -> Option<InferenceStatus> {
        let Self {
            status,
            patterns,
            requests,
            context_override,
        } = self;
        let found = if let Some(captures) = patterns.loaded.captures(line) {
            status.experts_vram = captures[2].parse::<u64>().ok();
            status.experts_ram = captures[3].parse::<u64>().ok();
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.serving.captures(line) {
            status.state = InferenceState::Ready;
            status.model = short_model_code(&captures[1]);
            status.context = (*context_override).or_else(|| {
                patterns
                    .serving_context
                    .captures(line)
                    .and_then(|captures| captures[1].parse::<u64>().ok())
            });
            status.tokens = None;
            status.prompt_tokens = None;
            status.reading_total = None;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_write.captures(line) {
            let tokens = captures[1].parse::<u64>().ok();
            let seconds = captures[2].parse::<f64>().unwrap_or(0.0);
            status.state = InferenceState::Writing;
            status.tokens = tokens;
            let rate = tokens.map(|count| count as f64 / seconds.max(0.01));
            status.tok_per_sec = rate;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = rate;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_read.captures(line) {
            let tokens = captures[1].parse::<u64>().ok();
            let total = captures[2].parse::<u64>().ok();
            let seconds = captures[3].parse::<f64>().unwrap_or(0.0);
            status.state = InferenceState::Reading;
            status.tokens = tokens;
            if status.prompt_tokens.is_none() {
                status.prompt_tokens = total;
            }
            status.reading_total = total;
            let rate = tokens.map(|count| count as f64 / seconds.max(0.01));
            status.tok_per_sec = rate;
            status.read_tok_per_sec = rate;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_reading.captures(line) {
            status.state = InferenceState::Reading;
            status.tokens = captures[1].parse::<u64>().ok();
            status.prompt_tokens = captures[2].parse::<u64>().ok();
            status.reading_total = None;
            status.tok_per_sec = None;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if patterns.pictures.captures(line).is_some() {
            status.state = InferenceState::LookingAtPictures;
            status.tok_per_sec = None;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.record.captures(line) {
            let prompt = captures[2].parse::<u64>().ok();
            let cached_percent = match (
                captures
                    .get(3)
                    .and_then(|value| value.as_str().parse::<u64>().ok()),
                prompt,
            ) {
                (Some(kept), Some(prompt)) if prompt > 0 => {
                    Some(kept as f64 * 100.0 / prompt as f64)
                }
                _ => None,
            };
            let read_tok_per_sec = captures
                .get(6)
                .and_then(|value| value.as_str().parse::<f64>().ok());
            let written = captures[7].parse::<u64>().ok();
            let tok_per_sec = captures[9].parse::<f64>().ok();
            requests.push(RequestRecord {
                timestamp,
                id: captures[1].to_string(),
                prompt_tokens: prompt,
                cached_percent,
                output_tokens: written,
                duration_s: captures[8].parse::<f64>().ok(),
                tok_per_sec,
            });
            if requests.len() > MAX_REQUESTS {
                requests.remove(0);
            }
            status.state = InferenceState::Idle;
            status.tokens = written;
            status.tok_per_sec = tok_per_sec;
            status.read_tok_per_sec = read_tok_per_sec;
            status.write_tok_per_sec = tok_per_sec;
            status.prompt_tokens = prompt;
            status.reading_total = None;
            status.requests = Some(status.requests.unwrap_or(0) + 1);
            status.detail = line.into();
            true
        } else {
            false
        };
        found.then(|| status.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keyhole_log_lines() {
        let mut parser = LogParser::new();
        parser.push("serving keyhole-model on local context of 4096 tokens");
        let status = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(status.state, InferenceState::Writing);
        assert_eq!(status.model, "keyhole-model");
        assert_eq!(status.tok_per_sec, Some(40.0));
        assert_eq!(status.read_tok_per_sec, None);
        assert_eq!(status.write_tok_per_sec, Some(40.0));
        assert_eq!(status.context, Some(4096));
    }

    #[test]
    fn context_override_persists_across_log_updates() {
        let mut parser = LogParser::new().with_context(4096);
        let status = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(status.state, InferenceState::Writing);
        assert_eq!(status.context, Some(4096));

        let status = parser.push("now chatcmpl-1: written 160 in 4 s").unwrap();
        assert_eq!(status.tokens, Some(160));
        assert_eq!(status.context, Some(4096));
    }

    #[test]
    fn parses_expert_counts_from_the_load_line() {
        let mut parser = LogParser::new();
        let status = parser
            .push("loaded in 12.3 s: 5161 experts in VRAM, room for 1200 in RAM")
            .unwrap();
        assert_eq!(status.experts_vram, Some(5161));
        assert_eq!(status.experts_ram, Some(1200));
        assert_eq!(status.state, InferenceState::Starting);

        let status = parser
            .push("serving keyhole-model on local context of 4096 tokens")
            .unwrap();
        assert_eq!(status.experts_vram, Some(5161));
        assert_eq!(status.experts_ram, Some(1200));
    }

    #[test]
    fn parses_expert_counts_with_unlocked_ram() {
        let mut parser = LogParser::new();
        let status = parser
            .push("loaded in 3.0 s: 4000 experts in VRAM, room for 500 in RAM (NOT locked)")
            .unwrap();
        assert_eq!(status.experts_vram, Some(4000));
        assert_eq!(status.experts_ram, Some(500));
    }

    #[test]
    fn parses_reading_rate_separately() {
        let mut parser = LogParser::new();
        parser.push("now chatcmpl-1: reading 80 of 100 prompt tokens");
        let status = parser.push("now chatcmpl-1: read 40 of 80 in 2 s").unwrap();
        assert_eq!(status.state, InferenceState::Reading);
        assert_eq!(status.tok_per_sec, Some(20.0));
        assert_eq!(status.read_tok_per_sec, Some(20.0));
        assert_eq!(status.write_tok_per_sec, None);
        assert_eq!(status.prompt_tokens, Some(100));
        assert_eq!(status.reading_total, Some(80));
    }

    #[test]
    fn explicit_context_overrides_the_serving_announcement() {
        let mut parser = LogParser::new().with_context(8192);
        let status = parser
            .push("serving keyhole-model on local context of 4096 tokens")
            .unwrap();
        assert_eq!(status.context, Some(8192));
    }

    #[test]
    fn serving_line_uses_short_model_code_when_known() {
        let mut parser = LogParser::new();
        let status = parser
            .push("serving NemoChonk-Nano-95B-A7B-Preview-GSQ-RCO-IQ3_S on local context of 4096 tokens")
            .unwrap();
        assert_eq!(status.model, "nemochonk-gsq-iq3s");
    }

    #[test]
    fn unknown_serving_name_falls_back_to_full_name() {
        let mut parser = LogParser::new();
        let status = parser
            .push("serving some-other-model on local context of 4096 tokens")
            .unwrap();
        assert_eq!(status.model, "some-other-model");
    }

    #[test]
    fn incremental_log_parser_preserves_model_and_counts_requests() {
        let mut parser = LogParser::new();
        parser.push("serving keyhole-model on local context of 4096 tokens");
        parser.push("now chatcmpl-1: reading 80 of 100 prompt tokens");
        let writing = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(writing.state, InferenceState::Writing);
        assert_eq!(writing.model, "keyhole-model");
        assert_eq!(writing.tok_per_sec, Some(40.0));

        let finished = parser
            .push_at(
                "chatcmpl-1: 100 prompt tokens, 20 kept, 80 run in 4 s = 20 tok/s; 80 written in 2 s = 40 tok/s; finish_reason stop",
                "12:34:56".to_string(),
            )
            .unwrap();
        assert_eq!(finished.state, InferenceState::Idle);
        assert_eq!(finished.model, "keyhole-model");
        assert_eq!(finished.tokens, Some(80));
        assert_eq!(finished.context, Some(4096));
        assert_eq!(finished.prompt_tokens, Some(100));
        assert_eq!(finished.requests, Some(1));
        assert_eq!(finished.tok_per_sec, Some(40.0));
        assert_eq!(finished.read_tok_per_sec, Some(20.0));
        assert_eq!(finished.write_tok_per_sec, Some(40.0));
        assert_eq!(parser.requests().len(), 1);
        let request = &parser.requests()[0];
        assert_eq!(request.timestamp, "12:34:56");
        assert_eq!(request.id, "chatcmpl-1");
        assert_eq!(request.prompt_tokens, Some(100));
        assert_eq!(request.cached_percent, Some(20.0));
        assert_eq!(request.output_tokens, Some(80));
        assert_eq!(request.duration_s, Some(2.0));
        assert_eq!(request.tok_per_sec, Some(40.0));
    }

    #[test]
    fn request_history_is_bounded() {
        let mut parser = LogParser::new();
        for index in 0..=MAX_REQUESTS {
            parser.push(&format!(
                "request-{index}: 1 prompt tokens, 1 written in 1 s = 1 tok/s"
            ));
        }
        assert_eq!(parser.requests().len(), MAX_REQUESTS);
        assert!(parser
            .requests()
            .iter()
            .all(|request| request.cached_percent.is_none()));
        assert_eq!(parser.requests().first().unwrap().id, "request-1");
        assert_eq!(
            parser.requests().last().unwrap().id,
            format!("request-{MAX_REQUESTS}")
        );
    }

    #[test]
    fn json_lifecycle_events_drive_model_context_and_state() {
        let mut parser = LogParser::new();
        let started = parser
            .push_json(r#"{"event":"start","model":"keyhole-model","context":4096}"#)
            .unwrap();
        assert_eq!(started.state, InferenceState::Starting);
        assert_eq!(started.model, "keyhole-model");
        assert_eq!(started.context, Some(4096));

        assert_eq!(
            parser
                .push_json(r#"{"event":"loading","pid":123}"#)
                .unwrap()
                .state,
            InferenceState::Starting
        );
        let ready = parser
            .push_json(r#"{"event":"ready","model":"keyhole-model","context":4096}"#)
            .unwrap();
        assert_eq!(ready.state, InferenceState::Ready);
        assert_eq!(ready.model, "keyhole-model");
        assert_eq!(ready.context, Some(4096));
        assert_eq!(
            parser
                .push_json(r#"{"event":"done","model":"keyhole-model","stopped":true}"#)
                .unwrap()
                .state,
            InferenceState::Offline
        );
    }

    #[test]
    fn json_errors_and_context_overrides_are_preserved() {
        let mut parser = LogParser::new().with_context(8192);
        let started = parser
            .push_json(r#"{"event":"start","model":"keyhole-model","context":4096}"#)
            .unwrap();
        assert_eq!(started.context, Some(8192));

        let failed = parser
            .push_json(r#"{"event":"error","message":"the device was lost"}"#)
            .unwrap();
        assert_eq!(failed.state, InferenceState::Error);
        assert_eq!(failed.error.as_deref(), Some("the device was lost"));
        assert_eq!(failed.context, Some(8192));
    }

    #[test]
    fn ignores_invalid_json_and_unknown_events() {
        let mut parser = LogParser::new();
        assert!(parser.push_json("not JSON").is_none());
        assert!(parser.push_json(r#"{"event":"unknown"}"#).is_none());
        assert!(parser.push_json(r#"{"message":"missing event"}"#).is_none());
    }

    #[test]
    fn ignores_unrelated_output() {
        let mut parser = LogParser::new();
        assert!(parser.push("an unrelated log line").is_none());
    }
}
