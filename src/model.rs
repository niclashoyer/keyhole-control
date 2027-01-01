use chrono::Utc;

pub fn utc_timestamp_now() -> String {
    Utc::now().format("%H:%M:%S").to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub timestamp: String,
    pub line: String,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub inference: InferenceStatus,
    pub gpu: GpuStatus,
    pub memory: MemoryStatus,
    pub cpu: CpuStatus,
    pub disk: DiskStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum InferenceState {
    Starting,
    Ready,
    Reading,
    Writing,
    LookingAtPictures,
    Idle,
    Offline,
    Error,
}

impl InferenceState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Ready => "Ready",
            Self::Reading => "Reading",
            Self::Writing => "Writing",
            Self::LookingAtPictures => "Looking at pictures",
            Self::Idle => "Idle",
            Self::Offline => "Offline",
            Self::Error => "Error",
        }
    }
}

impl Default for InferenceState {
    fn default() -> Self {
        Self::Starting
    }
}

#[derive(Clone, Debug)]
pub struct InferenceStatus {
    pub state: InferenceState,
    pub model: String,
    pub tok_per_sec: Option<f64>,
    pub read_tok_per_sec: Option<f64>,
    pub write_tok_per_sec: Option<f64>,
    pub tokens: Option<u64>,
    pub context: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub reading_total: Option<u64>,
    pub requests: Option<u64>,
    pub experts_vram: Option<u64>,
    pub experts_ram: Option<u64>,
    pub detail: String,
    pub error: Option<String>,
}

impl Default for InferenceStatus {
    fn default() -> Self {
        Self {
            state: InferenceState::Starting,
            model: "-".into(),
            tok_per_sec: None,
            read_tok_per_sec: None,
            write_tok_per_sec: None,
            tokens: None,
            context: None,
            prompt_tokens: None,
            reading_total: None,
            requests: None,
            experts_vram: None,
            experts_ram: None,
            detail: "Waiting for keyhole-engine output".into(),
            error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestRecord {
    pub timestamp: String,
    pub id: String,
    pub prompt_tokens: Option<u64>,
    pub cached_percent: Option<f64>,
    pub output_tokens: Option<u64>,
    pub read_duration_s: Option<f64>,
    pub write_duration_s: Option<f64>,
    pub tok_per_sec: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct GpuStatus {
    pub name: String,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub gtt_used: Option<u64>,
    pub gtt_total: Option<u64>,
    pub busy_percent: Option<f64>,
    pub power_watts: Option<f64>,
    pub power_limit_watts: Option<f64>,
    pub temperature_c: Option<f64>,
    pub fan_rpm: Option<u64>,
    pub sclk_mhz: Option<f64>,
    pub link_speed: Option<String>,
    pub link_width: Option<u64>,
    pub error: Option<String>,
}

impl Default for GpuStatus {
    fn default() -> Self {
        Self {
            name: "AMD GPU".into(),
            vram_used: None,
            vram_total: None,
            gtt_used: None,
            gtt_total: None,
            busy_percent: None,
            power_watts: None,
            power_limit_watts: None,
            temperature_c: None,
            fan_rpm: None,
            sclk_mhz: None,
            link_speed: None,
            link_width: None,
            error: None,
        }
    }
}

impl GpuStatus {
    pub fn unavailable(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct MemoryStatus {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub cached_bytes: Option<u64>,
    pub locked_bytes: Option<u64>,
    pub error: Option<String>,
}

impl MemoryStatus {
    pub fn unavailable(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct CpuStatus {
    pub name: String,
    pub usage_percent: Option<f64>,
    pub core_count: usize,
    pub per_core_min_percent: Option<f64>,
    pub per_core_avg_percent: Option<f64>,
    pub per_core_max_percent: Option<f64>,
    pub power_watts: Option<f64>,
    pub power_limit_watts: Option<f64>,
    pub error: Option<String>,
}

impl Default for CpuStatus {
    fn default() -> Self {
        Self {
            name: "CPU".into(),
            usage_percent: None,
            core_count: 0,
            per_core_min_percent: None,
            per_core_avg_percent: None,
            per_core_max_percent: None,
            power_watts: None,
            power_limit_watts: None,
            error: None,
        }
    }
}

impl CpuStatus {
    pub fn unavailable(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiskStatus {
    pub read_mb_s: Option<f64>,
    pub write_mb_s: Option<f64>,
    pub error: Option<String>,
}

impl DiskStatus {
    pub fn unavailable(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}
