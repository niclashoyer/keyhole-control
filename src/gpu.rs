use crate::model::GpuStatus;

#[cfg(windows)]
use std::{
    process::Command,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(target_os = "linux")]
pub fn read() -> Result<GpuStatus, String> {
    let entries = fs::read_dir("/sys/class/drm")
        .map_err(|error| format!("Cannot read DRM sysfs: {error}"))?;
    let mut devices: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !is_card_name(&name) {
            continue;
        }
        let device = entry.path().join("device");
        if read_string(&device.join("vendor")).as_deref() != Some("0x1002") {
            continue;
        }
        let has_vram = device.join("mem_info_vram_used").exists()
            && device.join("mem_info_vram_total").exists();
        let has_gtt =
            device.join("mem_info_gtt_used").exists() && device.join("mem_info_gtt_total").exists();
        if has_vram || has_gtt {
            let device_id = read_string(&device.join("device")).unwrap_or_default();
            devices.push((device_id, device));
        }
    }

    let selected = devices
        .iter()
        .max_by_key(|(_, device)| {
            read_u64(&device.join("mem_info_vram_total")).unwrap_or(0)
        })
        .cloned();
    let Some((device_id, device)) = selected else {
        return Err("No AMD GPU with memory sysfs metrics found".into());
    };

    let name = std::env::var("KEYHOLE_DASHBOARD_GPU_NAME")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| read_string(&device.join("product_name")))
        .or_else(|| rocminfo_name(&device_id))
        .unwrap_or_else(|| format!("AMD GPU ({device_id})"));
    let vram_used = read_u64(&device.join("mem_info_vram_used"));
    let vram_total = read_u64(&device.join("mem_info_vram_total"));
    let gtt_used = read_u64(&device.join("mem_info_gtt_used"));
    let gtt_total = read_u64(&device.join("mem_info_gtt_total"));
    let busy_percent = read_f64(&device.join("gpu_busy_percent"));
    let (power_watts, power_limit_watts, temperature_c, sclk_mhz) = hwmon_metrics(&device);
    let fan_rpm = read_fan_rpm(&device);
    let (link_speed, link_width) = pcie_metrics(&device);
    let error = if vram_used.is_none() && gtt_used.is_none() {
        Some("GPU memory metrics unavailable".into())
    } else {
        None
    };
    Ok(GpuStatus {
        name,
        vram_used,
        vram_total,
        gtt_used,
        gtt_total,
        busy_percent,
        power_watts,
        power_limit_watts,
        temperature_c,
        fan_rpm,
        sclk_mhz,
        link_speed,
        link_width,
        error,
    })
}

#[cfg(target_os = "linux")]
pub struct GpuReader;

#[cfg(target_os = "linux")]
impl GpuReader {
    pub fn new() -> Self {
        Self
    }

    pub fn read(&mut self) -> Result<GpuStatus, String> {
        read()
    }
}

#[cfg(target_os = "linux")]
fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[cfg(target_os = "linux")]
fn read_string(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

#[cfg(target_os = "linux")]
fn rocminfo_name(device_id: &str) -> Option<String> {
    let output = Command::new("rocminfo").output().ok()?;
    if !output.status.success() {
        return None;
    }
    parse_rocminfo_name(&String::from_utf8_lossy(&output.stdout), device_id)
}

#[cfg(target_os = "linux")]
fn parse_rocminfo_name(text: &str, device_id: &str) -> Option<String> {
    let device_id = parse_device_id(device_id)?;
    let mut marketing_name = None;
    let mut is_gpu = false;
    let mut chip_id = None;

    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("Agent ") {
            if is_gpu && chip_id == Some(device_id) {
                if let Some(name) = marketing_name.take() {
                    return Some(name);
                }
            }
            marketing_name = None;
            is_gpu = false;
            chip_id = None;
        } else if let Some(value) = line.strip_prefix("Marketing Name:") {
            marketing_name = Some(value.trim().to_string()).filter(|name| !name.is_empty());
        } else if let Some(value) = line.strip_prefix("Device Type:") {
            is_gpu = value.trim() == "GPU";
        } else if let Some(value) = line.strip_prefix("Chip ID:") {
            chip_id = value
                .split_once('(')
                .and_then(|(_, rest)| rest.split_once(')'))
                .and_then(|(id, _)| parse_device_id(id));
        }
    }

    if is_gpu && chip_id == Some(device_id) {
        marketing_name
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn parse_device_id(value: &str) -> Option<u32> {
    let value = value.trim();
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    u32::from_str_radix(digits, 16).ok()
}

#[cfg(target_os = "linux")]
fn read_u64(path: &Path) -> Option<u64> {
    read_string(path).and_then(|text| text.parse().ok())
}

#[cfg(target_os = "linux")]
fn read_f64(path: &Path) -> Option<f64> {
    read_string(path).and_then(|text| text.parse().ok())
}

#[cfg(target_os = "linux")]
fn read_fan_rpm(device: &Path) -> Option<u64> {
    let mut directories = vec![device.to_path_buf()];
    if let Ok(entries) = fs::read_dir(device.join("hwmon")) {
        directories.extend(entries.flatten().map(|entry| entry.path()));
    }

    directories.iter().find_map(|directory| {
        let mut entries: Vec<_> = fs::read_dir(directory).ok()?.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        entries.into_iter().find_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("fan") && name.ends_with("_input") {
                read_u64(&entry.path())
            } else {
                None
            }
        })
    })
}

#[cfg(target_os = "linux")]
fn pcie_metrics(device: &Path) -> (Option<String>, Option<u64>) {
    let link_speed = read_string(&device.join("current_link_speed"))
        .or_else(|| read_string(&device.join("link_speed")));
    let link_width = read_u64(&device.join("current_link_width"))
        .or_else(|| read_u64(&device.join("link_width")));
    (link_speed, link_width)
}

#[cfg(target_os = "linux")]
fn read_positive_f64(path: &Path) -> Option<f64> {
    read_f64(path).filter(|value| *value > 0.0)
}

#[cfg(target_os = "linux")]
fn hwmon_metrics(device: &Path) -> (Option<f64>, Option<f64>, Option<f64>, Option<f64>) {
    let mut power = read_f64(&device.join("power1_average")).map(|value| value / 1_000_000.0);
    let mut power_limit = read_f64(&device.join("power1_cap")).map(|value| value / 1_000_000.0);
    let mut temperature = read_f64(&device.join("temp1_input")).map(|value| value / 1000.0);
    let mut sclk_mhz =
        read_positive_f64(&device.join("freq1_input")).map(|value| value / 1_000_000.0);
    if let Ok(entries) = fs::read_dir(device.join("hwmon")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if power.is_none() {
                power = read_f64(&path.join("power1_average")).map(|value| value / 1_000_000.0);
            }
            if power_limit.is_none() {
                power_limit = read_f64(&path.join("power1_cap")).map(|value| value / 1_000_000.0);
            }
            if temperature.is_none() {
                temperature = read_f64(&path.join("temp1_input")).map(|value| value / 1000.0);
            }
            if sclk_mhz.is_none() {
                sclk_mhz =
                    read_positive_f64(&path.join("freq1_input")).map(|value| value / 1_000_000.0);
            }
        }
    }
    if sclk_mhz.is_none() {
        sclk_mhz = read_string(&device.join("pp_dpm_sclk"))
            .as_deref()
            .and_then(parse_pp_dpm_sclk);
    }
    (power, power_limit, temperature, sclk_mhz)
}

#[cfg(target_os = "linux")]
fn parse_pp_dpm_sclk(text: &str) -> Option<f64> {
    text.lines().find_map(|line| {
        let line = line.trim();
        if !line.ends_with('*') {
            return None;
        }
        let (_, clock) = line.strip_suffix('*')?.split_once(':')?;
        let clock = clock.trim();
        let clock = clock
            .strip_suffix("Mhz")
            .or_else(|| clock.strip_suffix("MHz"))
            .unwrap_or(clock)
            .trim();
        clock.parse::<f64>().ok().filter(|value| *value > 0.0)
    })
}

#[cfg(windows)]
pub struct GpuReader {
    cached: Option<(Instant, GpuStatus)>,
}

#[cfg(windows)]
impl GpuReader {
    const REFRESH_INTERVAL: Duration = Duration::from_secs(10);

    pub fn new() -> Self {
        Self { cached: None }
    }

    pub fn read(&mut self) -> Result<GpuStatus, String> {
        if let Some((instant, status)) = &self.cached {
            if instant.elapsed() < Self::REFRESH_INTERVAL {
                return Ok(status.clone());
            }
        }
        let status = query()?;
        self.cached = Some((Instant::now(), status.clone()));
        Ok(status)
    }
}

#[cfg(windows)]
fn query() -> Result<GpuStatus, String> {
    let script = r#"
$gpu = Get-CimInstance Win32_VideoController | Where-Object { $_.Name -match 'Radeon|AMD' } | Select-Object -First 1;
if ($null -eq $gpu) { throw 'No AMD Radeon GPU found' };
$samples = Get-Counter -Counter '\\GPU Engine(*)\\Utilization Percentage','\\GPU Adapter Memory(*)\\Dedicated Memory Usage' -ErrorAction SilentlyContinue;
[PSCustomObject]@{
    Name = $gpu.Name;
    Total = [uint64]$gpu.AdapterRAM;
    Samples = @($samples.CounterSamples | ForEach-Object { [PSCustomObject]@{ Path = $_.Path; Value = [double]$_.CookedValue } });
} | ConvertTo-Json -Compress
"#;
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .map_err(|error| format!("Cannot run Windows GPU counters: {error}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if message.is_empty() {
            "Windows GPU counter query failed".into()
        } else {
            message
        });
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Invalid Windows GPU counter response: {error}"))?;
    let name = value
        .get("Name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("AMD GPU")
        .to_string();
    let total = value
        .get("Total")
        .and_then(serde_json::Value::as_u64)
        .filter(|total| *total > 0);
    let samples = value
        .get("Samples")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut busy: Option<f64> = None;
    let mut used: Option<u64> = None;
    for sample in samples {
        let path = sample
            .get("Path")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let number = sample.get("Value").and_then(serde_json::Value::as_f64);
        if path.contains("Utilization Percentage") {
            if let Some(number) = number {
                busy = Some(busy.map_or(number, |current| current + number));
            }
        } else if path.contains("Dedicated Memory Usage") {
            if let Some(number) = number {
                used = Some((number * 1024.0 * 1024.0) as u64);
            }
        }
    }
    let error = if busy.is_none() && used.is_none() {
        Some("GPU performance counters unavailable".into())
    } else {
        None
    };
    Ok(GpuStatus {
        name,
        vram_used: used,
        vram_total: total,
        gtt_used: None,
        gtt_total: None,
        busy_percent: busy.map(|value| value.clamp(0.0, 100.0)),
        power_watts: None,
        power_limit_watts: None,
        temperature_c: None,
        fan_rpm: None,
        sclk_mhz: None,
        link_speed: None,
        link_width: None,
        error,
    })
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub struct GpuReader;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
impl GpuReader {
    pub fn new() -> Self {
        Self
    }

    pub fn read(&mut self) -> Result<GpuStatus, String> {
        Err("GPU metrics are not supported on this platform".into())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{parse_pp_dpm_sclk, parse_rocminfo_name, pcie_metrics, read_fan_rpm};
    use std::{fs, path::PathBuf};

    #[test]
    fn parses_active_pp_dpm_sclk() {
        let text = "0: 500Mhz\n1: 2759Mhz *\n2: 2175Mhz\n";
        assert_eq!(parse_pp_dpm_sclk(text), Some(2759.0));
    }

    #[test]
    fn ignores_inactive_and_invalid_pp_dpm_sclk() {
        assert_eq!(parse_pp_dpm_sclk("0: 500Mhz\n"), None);
        assert_eq!(parse_pp_dpm_sclk("1: 0Mhz *\n"), None);
        assert_eq!(parse_pp_dpm_sclk("1: invalidMhz *\n"), None);
    }

    #[test]
    fn finds_rocminfo_name_by_gpu_chip_id() {
        let text = "\
Agent 1
  Marketing Name:          AMD Ryzen 9 9900X 12-Core Processor
  Device Type:             CPU
  Chip ID:                 29772(0x744c)
Agent 2
  Marketing Name:          AMD Radeon RX 7900 XT
  Device Type:             GPU
  Chip ID:                 29772(0x744c)
Agent 3
  Marketing Name:          AMD Radeon 610M
  Device Type:             GPU
  Chip ID:                 5056(0x13c0)
";
        assert_eq!(
            parse_rocminfo_name(text, "0x744c"),
            Some("AMD Radeon RX 7900 XT".into())
        );
        assert_eq!(
            parse_rocminfo_name(text, "0X744C"),
            Some("AMD Radeon RX 7900 XT".into())
        );
        assert_eq!(
            parse_rocminfo_name(text, "0x13c0"),
            Some("AMD Radeon 610M".into())
        );
    }

    #[test]
    fn ignores_cpu_and_unknown_rocminfo_agents() {
        let text = "\
Agent 1
  Marketing Name:          AMD Ryzen 9 9900X 12-Core Processor
  Device Type:             CPU
  Chip ID:                 29772(0x744c)
";
        assert_eq!(parse_rocminfo_name(text, "0x744c"), None);
        assert_eq!(parse_rocminfo_name(text, "0x13c0"), None);
    }

    fn sensor_fixture(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "keyhole-dashboard-sensor-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn reads_fan_rpm_from_standard_hwmon_files() {
        let device = sensor_fixture("fan");
        let hwmon = device.join("hwmon/hwmon1");
        fs::create_dir_all(&hwmon).unwrap();
        fs::write(hwmon.join("fan1_input"), "1441\n").unwrap();
        assert_eq!(read_fan_rpm(&device), Some(1441));
        fs::remove_dir_all(&device).unwrap();
    }

    #[test]
    fn ignores_missing_fan_rpm() {
        let device = sensor_fixture("missing-fan");
        assert_eq!(read_fan_rpm(&device), None);
        fs::remove_dir_all(&device).unwrap();
    }

    #[test]
    fn reads_current_pcie_link_attributes() {
        let device = sensor_fixture("current");
        fs::write(device.join("current_link_speed"), "16.0 GT/s PCIe\n").unwrap();
        fs::write(device.join("current_link_width"), "16\n").unwrap();
        let metrics = pcie_metrics(&device);
        fs::remove_dir_all(&device).unwrap();
        assert_eq!(metrics, (Some("16.0 GT/s PCIe".into()), Some(16)));
    }

    #[test]
    fn falls_back_to_legacy_pcie_link_attributes() {
        let device = sensor_fixture("legacy");
        fs::write(device.join("link_speed"), "8.0 GT/s PCIe\n").unwrap();
        fs::write(device.join("link_width"), "8\n").unwrap();
        let metrics = pcie_metrics(&device);
        fs::remove_dir_all(&device).unwrap();
        assert_eq!(metrics, (Some("8.0 GT/s PCIe".into()), Some(8)));
    }
}
