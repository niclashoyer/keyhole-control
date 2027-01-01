use crate::catalog::{Model, NemoFit};

const GB: f64 = 1_000_000_000.0;
const GIB: f64 = 1_073_741_824.0;
const CARD: f64 = 16.0 * GIB;
const BUDGET: f64 = 0.885;
const OTHERS: f64 = 1_000_000_000.0;
const KEPT: f64 = 1_460_000_000.0;
const KEYS: u64 = 23_296;
const LAYERS: u64 = 28;
const FREE: u64 = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hardware {
    pub ram_bytes: u64,
    pub gpu_bytes: Option<u64>,
}

impl Hardware {
    pub fn read() -> Option<Self> {
        let ram_bytes = crate::memory::read().ok()?.total_bytes;
        let mut gpu_reader = crate::gpu::GpuReader::new();
        let gpu_bytes = gpu_reader.read().ok().and_then(|status| status.vram_total);
        Some(Self {
            ram_bytes,
            gpu_bytes,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitResult {
    pub ram_gb: u64,
    pub need_gb: Option<u64>,
    pub room_gb: u64,
    pub lacks: u64,
}

fn reserve(total: u64) -> f64 {
    (12.0 * GIB).min(3.0 * total as f64 / 8.0)
}

fn ram_most(total: u64) -> u64 {
    let rounded = (total as f64 / GIB).round() as i64;
    8.max(rounded - 4) as u64
}

fn floor_nonnegative(value: f64) -> u64 {
    if value <= 0.0 {
        0
    } else {
        value.floor() as u64
    }
}

fn round_nonnegative(value: f64) -> u64 {
    if value <= 0.0 {
        0
    } else {
        value.round() as u64
    }
}

fn budget(gpu_bytes: f64) -> f64 {
    gpu_bytes - (gpu_bytes * (1.0 - BUDGET)).min(KEPT)
}

fn each(fit: &NemoFit) -> f64 {
    fit.mean_bytes as f64 + (fit.head_experts * fit.head_mean_bytes) as f64 / fit.experts as f64
}

fn evenly(fit: &NemoFit) -> (f64, f64) {
    let own = match &fit.sizes {
        Some(sizes) if !sizes.is_empty() => {
            let bytes = sizes
                .iter()
                .map(|(size, layers)| *size as f64 * *layers as f64)
                .sum::<f64>();
            let layers = sizes.iter().map(|(_, layers)| *layers as f64).sum::<f64>();
            bytes / layers
        }
        _ => fit.slot_bytes as f64,
    };
    let all = (own * fit.experts as f64 + fit.head_slot_bytes as f64 * fit.head_experts as f64)
        / (fit.experts + fit.head_experts) as f64;
    (own, all)
}

/// Port of the NemoChonk `fitNano` RAM calculation for a requested context.
///
/// The engine's fitting code also tracks previous loads and integrated GPUs. This
/// initial port covers a fresh launch with a discrete GPU, or the RAM-only case
/// when no discrete GPU is reported.
pub fn fit_nemo(model: &Model, context: u64, hardware: &Hardware) -> Option<FitResult> {
    if context == 0 || hardware.ram_bytes == 0 {
        return None;
    }
    let fit = model.fit.as_ref()?;
    if fit.experts == 0 || fit.head_experts == 0 {
        return None;
    }

    let total = hardware.ram_bytes;
    let left = floor_nonnegative((total as f64 - reserve(total)) / GB);
    let room_cap = ram_most(total);
    let Some(gpu_bytes) = hardware.gpu_bytes.filter(|bytes| *bytes > 0) else {
        let room = 8.max(room_cap.min(left));
        return Some(FitResult {
            ram_gb: room,
            need_gb: None,
            room_gb: room,
            lacks: 0,
        });
    };

    let full = context;
    let (own, _) = evenly(fit);
    let each = each(fit);
    let free = left;
    let gpu_budget = budget(gpu_bytes as f64);
    let others = OTHERS;
    let most =
        fit.vram_experts as f64 + (gpu_budget - budget(CARD) - (others - OTHERS).max(0.0)) / each;
    let leave = (full.saturating_sub(FREE)) as f64 * KEYS as f64 / each;
    let loaded = fit.experts.min(round_nonnegative(most));
    let whole = round_nonnegative(most - leave) >= fit.experts;
    let in_vram = if whole {
        fit.experts
    } else {
        loaded.min(round_nonnegative(most - leave))
    };
    let lacks = fit.experts.saturating_sub(in_vram);
    let heads = fit.head_experts - fit.head_experts.min(in_vram / LAYERS);
    let want = lacks as f64 * own + heads as f64 * fit.head_slot_bytes as f64;
    let need = (want / GB + 1.0).ceil() as u64;
    let least = 8_u64;
    let room = least.max(room_cap.min(free));
    let ram = least.max(room.min(need));

    Some(FitResult {
        ram_gb: ram,
        need_gb: Some(need),
        room_gb: room,
        lacks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;

    #[test]
    fn nemo_iq3s_matches_node_on_reference_hardware() {
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let hardware = Hardware {
            ram_bytes: 64_816_660_480,
            gpu_bytes: Some(21_458_059_264),
        };
        let result = fit_nemo(model, 131_072, &hardware).unwrap();
        assert_eq!(result.ram_gb, 26);
        assert_eq!(result.need_gb, Some(26));
        assert_eq!(result.room_gb, 51);
    }

    #[test]
    fn nemo_without_a_discrete_gpu_uses_ram_room() {
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let hardware = Hardware {
            ram_bytes: 64_816_660_480,
            gpu_bytes: None,
        };
        let result = fit_nemo(model, 131_072, &hardware).unwrap();
        assert_eq!(result.ram_gb, result.room_gb);
        assert_eq!(result.need_gb, None);
    }
}
