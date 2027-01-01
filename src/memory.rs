use crate::model::MemoryStatus;
use sysinfo::System;

#[cfg(target_os = "linux")]
use std::{collections::HashMap, fs};

pub fn read() -> Result<MemoryStatus, String> {
    let mut system = System::new().map_err(|error| error.to_string())?;
    system.refresh_memory();
    let mut total = system.total_memory();
    let mut available = system.available_memory();
    let mut cached = None;
    let mut locked = None;

    #[cfg(target_os = "linux")]
    {
        if let Ok(text) = fs::read_to_string("/proc/meminfo") {
            let values = parse_meminfo(&text);
            if total == 0 {
                total = values.get("MemTotal").copied().unwrap_or(0);
            }
            if available == 0 {
                available = values
                    .get("MemAvailable")
                    .or_else(|| values.get("MemFree"))
                    .copied()
                    .unwrap_or(0);
            }
            cached = values.get("Cached").copied();
            locked = values.get("Mlocked").copied();
        }
    }

    if total == 0 {
        return Err("sysinfo returned no total memory".into());
    }
    Ok(MemoryStatus {
        total_bytes: total,
        available_bytes: available.min(total),
        used_bytes: total.saturating_sub(available),
        cached_bytes: cached,
        locked_bytes: locked,
        error: None,
    })
}

#[cfg(target_os = "linux")]
fn parse_meminfo(text: &str) -> HashMap<String, u64> {
    let mut values = HashMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(value) = parts.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let bytes = if parts.next() == Some("kB") {
            value.saturating_mul(1024)
        } else {
            value
        };
        values.insert(key.to_string(), bytes);
    }
    values
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::parse_meminfo;

    #[test]
    fn converts_meminfo_kibibytes_to_bytes() {
        let values = parse_meminfo("MemTotal:       64000 kB\nMemAvailable:   32000 kB\nCached:         1024 kB\nMlocked:        128 kB\n");
        assert_eq!(values.get("MemTotal"), Some(&65_536_000));
        assert_eq!(values.get("MemAvailable"), Some(&32_768_000));
        assert_eq!(values.get("Cached"), Some(&1_048_576));
        assert_eq!(values.get("Mlocked"), Some(&131_072));
    }
}
