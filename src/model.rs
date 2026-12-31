use serde::Serialize;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Snapshot {
    pub inference: InferenceStatus,
    pub gpu: GpuStatus,
    pub memory: MemoryStatus,
    pub cpu: CpuStatus,
}

#[derive(Clone, Debug, Serialize)]
pub struct InferenceStatus {
    pub state: String,
    pub model: String,
    pub tok_per_sec: Option<f64>,
    pub tokens: Option<u64>,
    pub context: Option<u64>,
    pub requests: Option<u64>,
    pub detail: String,
    pub error: Option<String>,
}

impl Default for InferenceStatus {
    fn default() -> Self {
        Self {
            state: "Connecting".into(),
            model: "-".into(),
            tok_per_sec: None,
            tokens: None,
            context: None,
            requests: None,
            detail: "Waiting for Keyhole status".into(),
            error: None,
        }
    }
}

impl InferenceStatus {
    pub fn offline(error: String) -> Self {
        Self {
            state: "Offline".into(),
            detail: error.clone(),
            error: Some(error),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct GpuStatus {
    pub name: String,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub busy_percent: Option<f64>,
    pub power_watts: Option<f64>,
    pub temperature_c: Option<f64>,
    pub error: Option<String>,
}

impl Default for GpuStatus {
    fn default() -> Self {
        Self {
            name: "AMD GPU".into(),
            vram_used: None,
            vram_total: None,
            busy_percent: None,
            power_watts: None,
            temperature_c: None,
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

#[derive(Clone, Debug, Default, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct CpuStatus {
    pub name: String,
    pub usage_percent: Option<f64>,
    pub core_count: usize,
    pub per_core_min_percent: Option<f64>,
    pub per_core_avg_percent: Option<f64>,
    pub per_core_max_percent: Option<f64>,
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
