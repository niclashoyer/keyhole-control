use crate::model::Snapshot;
use std::collections::VecDeque;

pub const MAX_HISTORY_POINTS: usize = 90;

#[derive(Clone, Debug, Default)]
pub struct History {
    pub read_tok_s: VecDeque<f64>,
    pub write_tok_s: VecDeque<f64>,
    pub gpu_util: VecDeque<f64>,
    pub gpu_temp: VecDeque<f64>,
    pub gpu_power: VecDeque<f64>,
    pub ram_gib: VecDeque<f64>,
    pub cpu: VecDeque<f64>,
}

impl History {
    pub fn update(&mut self, snapshot: &Snapshot) {
        push(&mut self.read_tok_s, snapshot.inference.read_tok_per_sec);
        push(&mut self.write_tok_s, snapshot.inference.write_tok_per_sec);
        push(&mut self.gpu_util, snapshot.gpu.busy_percent);
        push(&mut self.gpu_temp, snapshot.gpu.temperature_c);
        push(&mut self.gpu_power, snapshot.gpu.power_watts);
        push(&mut self.cpu, snapshot.cpu.usage_percent);

        if snapshot.memory.total_bytes > 0 {
            let used_gib = snapshot.memory.used_bytes as f64 / 1024.0 / 1024.0 / 1024.0;
            push(&mut self.ram_gib, Some(used_gib));
        }
    }
}

fn push(values: &mut VecDeque<f64>, value: Option<f64>) {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return;
    };
    values.push_back(value);
    if values.len() > MAX_HISTORY_POINTS {
        values.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded() {
        let mut values = VecDeque::new();
        for value in 0..(MAX_HISTORY_POINTS + 10) {
            push(&mut values, Some(value as f64));
        }
        assert_eq!(values.len(), MAX_HISTORY_POINTS);
        assert_eq!(values.front(), Some(&(10.0)));
    }

    #[test]
    fn inference_rates_are_tracked_separately() {
        let mut history = History::default();
        let snapshot = Snapshot {
            inference: crate::model::InferenceStatus {
                read_tok_per_sec: Some(120.0),
                write_tok_per_sec: Some(40.0),
                ..Default::default()
            },
            ..Default::default()
        };
        history.update(&snapshot);
        assert_eq!(history.read_tok_s, VecDeque::from([120.0]));
        assert_eq!(history.write_tok_s, VecDeque::from([40.0]));
    }
}
