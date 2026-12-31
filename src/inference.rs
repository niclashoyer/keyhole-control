use crate::model::InferenceStatus;
use regex::Regex;
use serde_json::{Map, Value};
use std::time::Duration;
use ureq::AgentBuilder;

pub fn poll(status_url: &str) -> Result<InferenceStatus, String> {
    let mut status = match fetch(status_url) {
        Ok(body) => parse_response(&body)?,
        Err(status_error) => {
            let Some(health_url) = health_url(status_url) else {
                return Err(status_error);
            };
            let body = fetch(&health_url).map_err(|_| status_error)?;
            parse_response(&body)?
        }
    };

    if status.model == "-" {
        if let Some(models_url) = models_url(status_url) {
            if let Ok(body) = fetch(&models_url) {
                if let Ok(models) = parse_response(&body) {
                    status.model = models.model;
                    if status.detail == "Status response received" {
                        status.detail = models.detail;
                    }
                }
            }
        }
    }
    Ok(status)
}

fn fetch(url: &str) -> Result<String, String> {
    let agent = AgentBuilder::new()
        .timeout(Duration::from_millis(1200))
        .build();
    let response = agent
        .get(url)
        .call()
        .map_err(|error| format!("GET {url}: {error}"))?;
    response
        .into_string()
        .map_err(|error| format!("Could not read {url}: {error}"))
}

fn status_root(status_url: &str) -> Option<&str> {
    let url = status_url.trim_end_matches('/');
    url.strip_suffix("/status")
        .or_else(|| url.strip_suffix("/health"))
}

fn health_url(status_url: &str) -> Option<String> {
    Some(format!("{}/health", status_root(status_url)?))
}

fn models_url(status_url: &str) -> Option<String> {
    Some(format!("{}/v1/models", status_root(status_url)?))
}

fn parse_response(body: &str) -> Result<InferenceStatus, String> {
    let body = body.trim();
    if body.starts_with('{') || body.starts_with('[') {
        let value: Value =
            serde_json::from_str(body).map_err(|error| format!("Invalid status JSON: {error}"))?;
        parse_json(value)
    } else {
        parse_log(body)
    }
}

fn parse_json(value: Value) -> Result<InferenceStatus, String> {
    if value.is_array() {
        return parse_models(&value);
    }
    let Value::Object(map) = value else {
        return Err("Status JSON must be an object or an array".into());
    };
    let counts = map.get("counts").and_then(Value::as_object);

    let state = string_field(&map, &["state", "phase"])
        .or_else(|| {
            map.get("busy").and_then(Value::as_bool).map(|busy| {
                if busy {
                    "Busy".into()
                } else {
                    "Ready".into()
                }
            })
        })
        .or_else(|| string_field(&map, &["status"]))
        .or_else(|| {
            map.get("ready").and_then(Value::as_bool).map(|ready| {
                if ready {
                    "Ready".into()
                } else {
                    "Loading".into()
                }
            })
        });
    let model = string_field(&map, &["model", "model_name", "name"])
        .or_else(|| {
            map.get("model")
                .and_then(Value::as_object)
                .and_then(|model| string_field(model, &["id", "name"]))
        })
        .or_else(|| {
            map.get("data")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_object)
                .and_then(|model| string_field(model, &["id", "name"]))
        });
    let rate = number_field(
        &map,
        &[
            "tok/s",
            "tok_s",
            "tps",
            "tokens_per_second",
            "speed",
            "rate",
        ],
    )
    .or_else(|| {
        counts.and_then(|counts| number_field(counts, &["rate", "lastWrite", "peakWrite"]))
    });
    let tokens = u64_field(&map, &["tokens", "written", "output_tokens", "wrote"])
        .or_else(|| counts.and_then(|counts| u64_field(counts, &["wrote", "written"])));
    let context = u64_field(&map, &["context", "context_tokens", "used"])
        .or_else(|| counts.and_then(|counts| u64_field(counts, &["context", "used"])));
    let requests = u64_field(&map, &["requests"])
        .or_else(|| counts.and_then(|counts| u64_field(counts, &["requests"])));
    let detail = string_field(&map, &["now", "last", "message", "note"]);

    let state = state.unwrap_or_else(|| {
        if rate.is_some() {
            "Writing".into()
        } else if model.is_some() {
            "Ready".into()
        } else {
            "Unknown".into()
        }
    });
    let mut status = InferenceStatus {
        state,
        model: model.unwrap_or_else(|| "-".into()),
        tok_per_sec: rate,
        tokens,
        context,
        requests,
        detail: detail.unwrap_or_else(|| "Status response received".into()),
        error: None,
    };
    if let Some(error) = string_field(&map, &["error"]) {
        status.state = "Error".into();
        status.detail = error.clone();
        status.error = Some(error);
    }
    Ok(status)
}

fn parse_models(value: &Value) -> Result<InferenceStatus, String> {
    let items = value
        .as_array()
        .or_else(|| value.get("data").and_then(Value::as_array))
        .ok_or_else(|| "Model response has no data array".to_string())?;
    let model = items
        .first()
        .and_then(Value::as_object)
        .and_then(|model| string_field(model, &["id", "name"]));
    Ok(InferenceStatus {
        state: if items.is_empty() { "Idle" } else { "Ready" }.into(),
        model: model.unwrap_or_else(|| "-".into()),
        detail: format!("Engine reports {} model(s)", items.len()),
        ..InferenceStatus::default()
    })
}

struct LogPatterns {
    serving: Regex,
    now_write: Regex,
    now_read: Regex,
    now_reading: Regex,
    pictures: Regex,
    record: Regex,
}

impl LogPatterns {
    fn new() -> Self {
        Self {
            serving: Regex::new(r"^serving (\S+)").expect("valid serving regex"),
            now_write: Regex::new(r"^now \S+: written (\d+) in ([\d.]+) s")
                .expect("valid write regex"),
            now_read: Regex::new(r"^now \S+: read (\d+) of (\d+) in ([\d.]+) s")
                .expect("valid read regex"),
            now_reading: Regex::new(r"^now \S+: reading (\d+) of (\d+) prompt tokens")
                .expect("valid reading regex"),
            pictures: Regex::new(r"^now \S+: looking at (\d+) new pictures?")
                .expect("valid pictures regex"),
            record: Regex::new(
                r"^\S+: (\d+) prompt tokens, .*?(\d+) written in ([\d.]+) s = ([\d.]+) tok/s",
            )
            .expect("valid request regex"),
        }
    }
}

pub struct LogParser {
    status: InferenceStatus,
    patterns: LogPatterns,
}

impl LogParser {
    pub fn new() -> Self {
        Self {
            status: InferenceStatus::default(),
            patterns: LogPatterns::new(),
        }
    }

    pub fn push(&mut self, line: &str) -> Option<InferenceStatus> {
        let Self { status, patterns } = self;
        let found = if let Some(captures) = patterns.serving.captures(line) {
            status.state = "Ready".into();
            status.model = captures[1].to_string();
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_write.captures(line) {
            let tokens = captures[1].parse::<u64>().ok();
            let seconds = captures[2].parse::<f64>().unwrap_or(0.0);
            status.state = "Writing".into();
            status.tokens = tokens;
            status.tok_per_sec = tokens.map(|count| count as f64 / seconds.max(0.01));
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_read.captures(line) {
            let tokens = captures[1].parse::<u64>().ok();
            let total = captures[2].parse::<u64>().ok();
            let seconds = captures[3].parse::<f64>().unwrap_or(0.0);
            status.state = "Reading".into();
            status.tokens = tokens;
            status.context = total;
            status.tok_per_sec = tokens.map(|count| count as f64 / seconds.max(0.01));
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_reading.captures(line) {
            status.state = "Reading".into();
            status.tokens = captures[1].parse::<u64>().ok();
            status.context = captures[2].parse::<u64>().ok();
            status.tok_per_sec = None;
            status.detail = line.into();
            true
        } else if patterns.pictures.captures(line).is_some() {
            status.state = "Looking at pictures".into();
            status.tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.record.captures(line) {
            let prompt = captures[1].parse::<u64>().ok();
            let written = captures[2].parse::<u64>().ok();
            status.state = "Idle".into();
            status.tokens = written;
            status.tok_per_sec = captures[4].parse::<f64>().ok();
            status.context = match (prompt, written) {
                (Some(prompt), Some(written)) => Some(prompt.saturating_add(written)),
                _ => None,
            };
            status.requests = Some(status.requests.unwrap_or(0) + 1);
            status.detail = line.into();
            true
        } else {
            false
        };
        found.then(|| status.clone())
    }
}

fn parse_log(body: &str) -> Result<InferenceStatus, String> {
    let mut parser = LogParser::new();
    let mut found = false;
    for line in body.lines() {
        found |= parser.push(line).is_some();
    }
    if found {
        Ok(parser.status)
    } else {
        Err("Response was not JSON or a recognized Keyhole log".into())
    }
}

fn string_field(map: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        map.get(*key)
            .and_then(Value::as_str)
            .map(ToString::to_string)
    })
}

fn number_field(map: &Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        map.get(*key).and_then(|value| {
            value.as_f64().or_else(|| {
                value
                    .as_str()
                    .and_then(|text| text.split_whitespace().next())
                    .and_then(|number| number.parse().ok())
            })
        })
    })
}

fn u64_field(map: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    number_field(map, keys)
        .filter(|number| *number >= 0.0)
        .map(|number| number as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_status_json() {
        let status = parse_response(
            r#"{"state":"Writing","model":"keyhole-test","tok/s":72.4,"written":120,"context":4096,"requests":3}"#,
        )
        .unwrap();
        assert_eq!(status.state, "Writing");
        assert_eq!(status.model, "keyhole-test");
        assert_eq!(status.tok_per_sec, Some(72.4));
        assert_eq!(status.tokens, Some(120));
        assert_eq!(status.context, Some(4096));
        assert_eq!(status.requests, Some(3));
    }

    #[test]
    fn infers_writing_when_rate_and_model_are_present() {
        let status = parse_response(r#"{"model":"keyhole-test","tok/s":72.4}"#).unwrap();
        assert_eq!(status.state, "Writing");
    }

    #[test]
    fn parses_health_busy_state() {
        let busy = parse_response(r#"{"status":"ok","busy":true}"#).unwrap();
        assert_eq!(busy.state, "Busy");

        let idle = parse_response(r#"{"status":"ok","busy":false}"#).unwrap();
        assert_eq!(idle.state, "Ready");
    }

    #[test]
    fn parses_models_response() {
        let status = parse_response(r#"{"data":[{"id":"keyhole-model"}]}"#).unwrap();
        assert_eq!(status.state, "Ready");
        assert_eq!(status.model, "keyhole-model");
    }

    #[test]
    fn parses_keyhole_log_lines() {
        let status = parse_response(
            "serving keyhole-model on local context of 4096 tokens\nnow chatcmpl-1: written 80 in 2 s",
        )
        .unwrap();
        assert_eq!(status.state, "Writing");
        assert_eq!(status.model, "keyhole-model");
        assert_eq!(status.tok_per_sec, Some(40.0));
    }

    #[test]
    fn incremental_log_parser_preserves_model_and_counts_requests() {
        let mut parser = LogParser::new();
        parser.push("serving keyhole-model on local context of 4096 tokens");
        let writing = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(writing.state, "Writing");
        assert_eq!(writing.model, "keyhole-model");
        assert_eq!(writing.tok_per_sec, Some(40.0));

        let finished = parser
            .push("chatcmpl-1: 100 prompt tokens, 20 kept, 80 run in 2 s = 40 tok/s; 80 written in 2 s = 40 tok/s; finish_reason stop")
            .unwrap();
        assert_eq!(finished.state, "Idle");
        assert_eq!(finished.model, "keyhole-model");
        assert_eq!(finished.tokens, Some(80));
        assert_eq!(finished.context, Some(180));
        assert_eq!(finished.requests, Some(1));
        assert_eq!(finished.tok_per_sec, Some(40.0));
    }
}
