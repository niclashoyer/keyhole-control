use crate::model::InferenceStatus;
use regex::Regex;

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

    #[test]
    fn ignores_unrelated_output() {
        let mut parser = LogParser::new();
        assert!(parser.push("an unrelated log line").is_none());
    }
}
