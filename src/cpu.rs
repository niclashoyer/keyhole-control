use crate::model::CpuStatus;
use sysinfo::System;

#[cfg(target_os = "linux")]
use std::{fs, path::Path, time::Instant};

pub struct CpuReader {
    system: System,
    #[cfg(target_os = "linux")]
    rapl: RaplReader,
}

impl CpuReader {
    pub fn new() -> Result<Self, String> {
        let mut system = System::new().map_err(|error| error.to_string())?;
        system.refresh_cpu_all();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        Ok(Self {
            system,
            #[cfg(target_os = "linux")]
            rapl: RaplReader::default(),
        })
    }

    pub fn read(&mut self) -> Result<CpuStatus, String> {
        self.system.refresh_cpu_all();
        let global_usage = self.system.global_cpu_usage();
        let (name, core_count, min, avg, max) = {
            let cpus = self.system.cpus();
            if cpus.is_empty() {
                return Err("sysinfo returned no CPUs".into());
            }

            let name = cpus
                .first()
                .map(|cpu| cpu.brand())
                .filter(|brand| !brand.is_empty())
                .unwrap_or("CPU")
                .to_string();
            let usages = cpus
                .iter()
                .map(|cpu| f64::from(cpu.usage()))
                .collect::<Vec<_>>();
            let min = usages.iter().copied().fold(f64::INFINITY, f64::min);
            let max = usages.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let avg = usages.iter().sum::<f64>() / usages.len() as f64;
            (name, usages.len(), min, avg, max)
        };

        #[cfg(target_os = "linux")]
        let (power_watts, power_limit_watts) = self.rapl.read();
        #[cfg(not(target_os = "linux"))]
        let (power_watts, power_limit_watts): (Option<f64>, Option<f64>) = (None, None);

        Ok(CpuStatus {
            name,
            usage_percent: Some(f64::from(global_usage)),
            core_count,
            per_core_min_percent: Some(min),
            per_core_avg_percent: Some(avg),
            per_core_max_percent: Some(max),
            power_watts,
            power_limit_watts,
            error: None,
        })
    }
}

#[cfg(target_os = "linux")]
#[derive(Default)]
struct RaplReader {
    previous: Option<RaplSample>,
}

#[cfg(target_os = "linux")]
struct RaplSample {
    domains: Vec<RaplDomain>,
    timestamp: Instant,
}

#[cfg(target_os = "linux")]
struct RaplDomain {
    name: String,
    energy_uj: u64,
    max_energy_range_uj: Option<u64>,
    power_limit_watts: Option<f64>,
}

#[cfg(target_os = "linux")]
impl RaplReader {
    fn read(&mut self) -> (Option<f64>, Option<f64>) {
        let domains = read_rapl_domains();
        if domains.is_empty() {
            self.previous = None;
            return (None, None);
        }

        let now = Instant::now();
        let power = self.previous.as_ref().and_then(|previous| {
            let elapsed = now
                .checked_duration_since(previous.timestamp)?
                .as_secs_f64();
            power_from_energy(&previous.domains, &domains, elapsed)
        });
        let power_limit = domains
            .iter()
            .filter_map(|domain| domain.power_limit_watts)
            .reduce(|sum, value| sum + value);
        self.previous = Some(RaplSample {
            domains,
            timestamp: now,
        });
        (power, power_limit)
    }
}

#[cfg(target_os = "linux")]
fn read_rapl_domains() -> Vec<RaplDomain> {
    let Ok(entries) = fs::read_dir("/sys/class/powercap") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = read_string(&path.join("name"))?;
            if !name.starts_with("package-") {
                return None;
            }
            let energy_uj = read_u64(&path.join("energy_uj"))?;
            let max_energy_range_uj = read_u64(&path.join("max_energy_range_uj"))
                .or_else(|| read_u64(&path.join("max_energy_uj")));
            let power_limit_watts = read_u64(&path.join("constraint_0_power_limit_uw"))
                .map(|value| value as f64 / 1_000_000.0);
            Some(RaplDomain {
                name,
                energy_uj,
                max_energy_range_uj,
                power_limit_watts,
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn read_string(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

#[cfg(target_os = "linux")]
fn read_u64(path: &Path) -> Option<u64> {
    read_string(path).and_then(|text| text.parse().ok())
}

#[cfg(target_os = "linux")]
fn power_from_energy(
    previous: &[RaplDomain],
    current: &[RaplDomain],
    elapsed_seconds: f64,
) -> Option<f64> {
    if elapsed_seconds <= 0.0 || !elapsed_seconds.is_finite() {
        return None;
    }

    let mut total = 0.0;
    let mut found = false;
    for current_domain in current {
        let Some(previous_domain) = previous
            .iter()
            .find(|domain| domain.name == current_domain.name)
        else {
            continue;
        };
        let Some(delta_uj) = energy_delta(previous_domain, current_domain) else {
            continue;
        };
        total += delta_uj as f64 / 1_000_000.0 / elapsed_seconds;
        found = true;
    }
    found.then_some(total)
}

#[cfg(target_os = "linux")]
fn energy_delta(previous: &RaplDomain, current: &RaplDomain) -> Option<u64> {
    if current.energy_uj >= previous.energy_uj {
        return Some(current.energy_uj - previous.energy_uj);
    }
    let range = current
        .max_energy_range_uj
        .or(previous.max_energy_range_uj)?;
    if range == 0 || previous.energy_uj > range {
        return None;
    }
    current
        .energy_uj
        .checked_add(range)?
        .checked_sub(previous.energy_uj)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{power_from_energy, RaplDomain};

    fn domain(name: &str, energy_uj: u64, max_energy_range_uj: Option<u64>) -> RaplDomain {
        RaplDomain {
            name: name.into(),
            energy_uj,
            max_energy_range_uj,
            power_limit_watts: None,
        }
    }

    #[test]
    fn calculates_cpu_power_from_rapl_energy_delta() {
        let previous = vec![domain("package-0", 1_000_000, Some(10_000_000))];
        let current = vec![domain("package-0", 3_000_000, Some(10_000_000))];
        assert_eq!(power_from_energy(&previous, &current, 2.0), Some(1.0));
    }

    #[test]
    fn handles_rapl_counter_wraparound() {
        let previous = vec![domain("package-0", 9_000_000, Some(10_000_000))];
        let current = vec![domain("package-0", 1_000_000, Some(10_000_000))];
        assert_eq!(power_from_energy(&previous, &current, 2.0), Some(1.0));
    }

    #[test]
    fn sums_package_domains_and_rejects_invalid_samples() {
        let previous = vec![
            domain("package-0", 1_000_000, Some(10_000_000)),
            domain("package-1", 2_000_000, Some(10_000_000)),
        ];
        let current = vec![
            domain("package-0", 3_000_000, Some(10_000_000)),
            domain("package-1", 4_000_000, Some(10_000_000)),
        ];
        assert_eq!(power_from_energy(&previous, &current, 2.0), Some(2.0));
        assert_eq!(power_from_energy(&previous, &current, 0.0), None);
        assert_eq!(power_from_energy(&[], &current, 2.0), None);
    }
}
