use crate::model::DiskStatus;
use std::time::Instant;

#[cfg(target_os = "linux")]
use std::fs;

pub struct DiskReader {
    previous: Option<(Instant, u64, u64)>,
}

impl DiskReader {
    pub fn new() -> Self {
        Self { previous: None }
    }

    #[cfg(target_os = "linux")]
    pub fn read(&mut self) -> Result<DiskStatus, String> {
        let text = fs::read_to_string("/proc/diskstats")
            .map_err(|error| format!("Cannot read /proc/diskstats: {error}"))?;
        let (read_sectors, write_sectors) =
            parse_diskstats(&text).ok_or_else(|| "No whole-disk I/O counters found".to_string())?;
        let now = Instant::now();
        let Some((previous_time, previous_read, previous_write)) = self.previous else {
            self.previous = Some((now, read_sectors, write_sectors));
            return Ok(DiskStatus::default());
        };
        self.previous = Some((now, read_sectors, write_sectors));

        let elapsed = (now - previous_time).as_secs_f64();
        if elapsed <= 0.05 {
            return Ok(DiskStatus::default());
        }
        let read_mb_s =
            read_sectors.saturating_sub(previous_read) as f64 * 512.0 / (1024.0 * 1024.0) / elapsed;
        let write_mb_s = write_sectors.saturating_sub(previous_write) as f64 * 512.0
            / (1024.0 * 1024.0)
            / elapsed;
        Ok(DiskStatus {
            read_mb_s: Some(read_mb_s),
            write_mb_s: Some(write_mb_s),
            error: None,
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read(&mut self) -> Result<DiskStatus, String> {
        Err("Disk I/O metrics are not supported on this platform".into())
    }
}

#[cfg(target_os = "linux")]
fn parse_diskstats(text: &str) -> Option<(u64, u64)> {
    let mut read_sectors: u64 = 0;
    let mut write_sectors: u64 = 0;
    let mut found = false;

    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 10 || !is_whole_disk(parts[2]) {
            continue;
        }
        let (Ok(read), Ok(write)) = (parts[5].parse::<u64>(), parts[9].parse::<u64>()) else {
            continue;
        };
        read_sectors = read_sectors.saturating_add(read);
        write_sectors = write_sectors.saturating_add(write);
        found = true;
    }
    found.then_some((read_sectors, write_sectors))
}

#[cfg(target_os = "linux")]
fn is_whole_disk(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("nvme") {
        let Some((controller, partition)) = rest.split_once('n') else {
            return false;
        };
        return !controller.is_empty()
            && !partition.is_empty()
            && controller.bytes().all(|byte| byte.is_ascii_digit())
            && partition.bytes().all(|byte| byte.is_ascii_digit());
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit());
    }
    for prefix in ["sd", "vd", "hd", "xvd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_lowercase());
        }
    }
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::parse_diskstats;

    #[test]
    fn sums_whole_disks_and_ignores_partitions() {
        let text = concat!(
            "8 0 sda 1 0 100 0 1 0 200 0\n",
            "8 1 sda1 1 0 999 0 1 0 999 0\n",
            "259 0 nvme0n1 1 0 300 0 1 0 400 0\n",
            "259 1 nvme0n1p1 1 0 999 0 1 0 999 0\n"
        );
        assert_eq!(parse_diskstats(text), Some((400, 600)));
    }
}
