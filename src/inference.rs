use crate::model::{InferenceStatus, RequestRecord};
use regex::Regex;

const MAX_REQUESTS: usize = 50;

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
                r"^(\S+): (\d+) prompt tokens, (?:.*?(\d+) run in ([\d.]+) s = ([\d.]+) tok/s; )?(\d+) written in ([\d.]+) s = ([\d.]+) tok/s",
            )
            .expect("valid request regex"),
        }
    }
}

pub struct LogParser {
    status: InferenceStatus,
    patterns: LogPatterns,
    requests: Vec<RequestRecord>,
    model_code: Option<String>,
}

impl LogParser {
    pub fn new() -> Self {
        Self {
            status: InferenceStatus::default(),
            patterns: LogPatterns::new(),
            requests: Vec::new(),
            model_code: None,
        }
    }

    pub fn with_model_code(mut self, model_code: String) -> Self {
        self.status.model = model_code.clone();
        self.model_code = Some(model_code);
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u64) -> Self {
        self.status.max_tokens = Some(max_tokens);
        self
    }

    pub fn requests(&self) -> &[RequestRecord] {
        &self.requests
    }

    pub fn push(&mut self, line: &str) -> Option<InferenceStatus> {
        let Self {
            status,
            patterns,
            requests,
            model_code,
        } = self;
        let found = if let Some(captures) = patterns.serving.captures(line) {
            status.state = "Ready".into();
            status.model = match model_code {
                Some(code) => code.clone(),
                None => captures[1].to_string(),
            };
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_write.captures(line) {
            let tokens = captures[1].parse::<u64>().ok();
            let seconds = captures[2].parse::<f64>().unwrap_or(0.0);
            status.state = "Writing".into();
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
            status.state = "Reading".into();
            status.tokens = tokens;
            status.context = total;
            let rate = tokens.map(|count| count as f64 / seconds.max(0.01));
            status.tok_per_sec = rate;
            status.read_tok_per_sec = rate;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.now_reading.captures(line) {
            status.state = "Reading".into();
            status.tokens = captures[1].parse::<u64>().ok();
            status.context = captures[2].parse::<u64>().ok();
            status.tok_per_sec = None;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if patterns.pictures.captures(line).is_some() {
            status.state = "Looking at pictures".into();
            status.tok_per_sec = None;
            status.read_tok_per_sec = None;
            status.write_tok_per_sec = None;
            status.detail = line.into();
            true
        } else if let Some(captures) = patterns.record.captures(line) {
            let prompt = captures[2].parse::<u64>().ok();
            let read_tok_per_sec = captures
                .get(5)
                .and_then(|value| value.as_str().parse::<f64>().ok());
            let written = captures[6].parse::<u64>().ok();
            let tok_per_sec = captures[8].parse::<f64>().ok();
            requests.push(RequestRecord {
                id: captures[1].to_string(),
                prompt_tokens: prompt,
                output_tokens: written,
                duration_s: captures[7].parse::<f64>().ok(),
                tok_per_sec,
            });
            if requests.len() > MAX_REQUESTS {
                requests.remove(0);
            }
            status.state = "Idle".into();
            status.tokens = written;
            status.tok_per_sec = tok_per_sec;
            status.read_tok_per_sec = read_tok_per_sec;
            status.write_tok_per_sec = tok_per_sec;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keyhole_log_lines() {
        let mut parser = LogParser::new();
        parser.push("serving keyhole-model on local context of 4096 tokens");
        let status = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(status.state, "Writing");
        assert_eq!(status.model, "keyhole-model");
        assert_eq!(status.tok_per_sec, Some(40.0));
        assert_eq!(status.read_tok_per_sec, None);
        assert_eq!(status.write_tok_per_sec, Some(40.0));
    }

    #[test]
    fn max_tokens_override_persists_across_log_updates() {
        let mut parser = LogParser::new().with_max_tokens(160);
        let status = parser.push("now chatcmpl-1: written 80 in 2 s").unwrap();
        assert_eq!(status.state, "Writing");
        assert_eq!(status.max_tokens, Some(160));

        let status = parser.push("now chatcmpl-1: written 160 in 4 s").unwrap();
        assert_eq!(status.tokens, Some(160));
        assert_eq!(status.max_tokens, Some(160));
    }

    #[test]
    fn parses_reading_rate_separately() {
        let mut parser = LogParser::new();
        let status = parser
            .push("now chatcmpl-1: read 80 of 100 in 2 s")
            .unwrap();
        assert_eq!(status.state, "Reading");
        assert_eq!(status.tok_per_sec, Some(40.0));
        assert_eq!(status.read_tok_per_sec, Some(40.0));
        assert_eq!(status.write_tok_per_sec, None);
    }

    #[test]
    fn prefers_an_explicit_short_model_code() {
        let mut parser = LogParser::new().with_model_code("nemochonk-gsq-iq3s".to_string());
        let status = parser
            .push("serving NemoChonk-Nano-95B-A7B-Preview-GSQ-RCO-IQ3_S on local context of 4096 tokens")
            .unwrap();
        assert_eq!(status.model, "nemochonk-gsq-iq3s");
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
            .push("chatcmpl-1: 100 prompt tokens, 20 kept, 80 run in 4 s = 20 tok/s; 80 written in 2 s = 40 tok/s; finish_reason stop")
            .unwrap();
        assert_eq!(finished.state, "Idle");
        assert_eq!(finished.model, "keyhole-model");
        assert_eq!(finished.tokens, Some(80));
        assert_eq!(finished.context, Some(180));
        assert_eq!(finished.requests, Some(1));
        assert_eq!(finished.tok_per_sec, Some(40.0));
        assert_eq!(finished.read_tok_per_sec, Some(20.0));
        assert_eq!(finished.write_tok_per_sec, Some(40.0));
        assert_eq!(parser.requests().len(), 1);
        let request = &parser.requests()[0];
        assert_eq!(request.id, "chatcmpl-1");
        assert_eq!(request.prompt_tokens, Some(100));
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
        assert_eq!(parser.requests().first().unwrap().id, "request-1");
        assert_eq!(
            parser.requests().last().unwrap().id,
            format!("request-{MAX_REQUESTS}")
        );
    }

    #[test]
    fn ignores_unrelated_output() {
        let mut parser = LogParser::new();
        assert!(parser.push("an unrelated log line").is_none());
    }
}
