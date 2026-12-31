use crate::model::CpuStatus;
use sysinfo::System;

pub fn read(system: &mut System) -> Result<CpuStatus, String> {
    system.refresh_cpu_all();
    let global_usage = system.global_cpu_usage();
    let cpus = system.cpus();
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
        .map(|cpu| f64::from(cpu.cpu_usage()))
        .collect::<Vec<_>>();
    let min = usages.iter().copied().fold(f64::INFINITY, f64::min);
    let max = usages.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let avg = usages.iter().sum::<f64>() / usages.len() as f64;

    Ok(CpuStatus {
        name,
        usage_percent: Some(f64::from(global_usage)),
        core_count: cpus.len(),
        per_core_min_percent: Some(min),
        per_core_avg_percent: Some(avg),
        per_core_max_percent: Some(max),
        error: None,
    })
}
