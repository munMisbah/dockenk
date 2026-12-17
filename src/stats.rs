use std::collections::VecDeque;

/// Maximum number of historical metric samples stored per container (60 ticks).
pub const MAX_STATS_HISTORY: usize = 60;

/// Instantaneous telemetry snapshot for the currently selected container.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerStatsSnapshot {
    pub cpu_percent: f64,
    pub cpu_cores: u32,
    pub mem_used_bytes: u64,
    pub mem_limit_bytes: u64,
    pub mem_percent: f64,
    pub net_rx_bytes: u64,
    pub net_tx_bytes: u64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub blk_read_bytes: u64,
    pub blk_write_bytes: u64,
    pub pids: u64,
}

/// Rolling metrics model holding the latest telemetry snapshot and up to 60 history samples.
#[derive(Clone, Debug, Default)]
pub struct ContainerStatsModel {
    pub current: ContainerStatsSnapshot,
    pub cpu_history: VecDeque<f64>,
    pub mem_history: VecDeque<f64>,
}

impl ContainerStatsModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the current snapshot and appends CPU/Memory samples to bounded 60-point histories.
    pub fn push_sample(&mut self, sample: ContainerStatsSnapshot) {
        if self.cpu_history.len() >= MAX_STATS_HISTORY {
            self.cpu_history.pop_front();
        }
        if self.mem_history.len() >= MAX_STATS_HISTORY {
            self.mem_history.pop_front();
        }
        self.cpu_history.push_back(sample.cpu_percent);
        self.mem_history.push_back(sample.mem_percent);
        self.current = sample;
    }

    /// Resets the current metrics and clears historical sparkline samples.
    pub fn clear(&mut self) {
        self.current = ContainerStatsSnapshot::default();
        self.cpu_history.clear();
        self.mem_history.clear();
    }
}

/// Computes container CPU utilization percentage using the standard Docker Engine delta formula.
pub fn calculate_cpu_percent(
    cpu_total_usage: u64,
    precpu_total_usage: u64,
    system_cpu_usage: u64,
    presystem_cpu_usage: u64,
    online_cpus: u32,
) -> f64 {
    let cpu_delta = cpu_total_usage.saturating_sub(precpu_total_usage) as f64;
    let system_delta = system_cpu_usage.saturating_sub(presystem_cpu_usage) as f64;
    if system_delta > 0.0 && cpu_delta > 0.0 {
        let cores = online_cpus.max(1) as f64;
        (cpu_delta / system_delta) * cores * 100.0
    } else {
        0.0
    }
}

/// Computes memory utilization percentage given used bytes and configured container limit.
pub fn calculate_mem_percent(used_bytes: u64, limit_bytes: u64) -> f64 {
    if limit_bytes == 0 {
        0.0
    } else {
        (used_bytes as f64 / limit_bytes as f64) * 100.0
    }
}

/// Converts a `bollard::container::Stats` payload into a [`ContainerStatsSnapshot`],
/// computing network RX/TX rates against the previous cumulative byte counters.
pub fn from_bollard_stats(
    stats: &bollard::container::Stats,
    prev_net: Option<(u64, u64)>,
    elapsed_secs: f64,
) -> ContainerStatsSnapshot {
    let cpu_cores = stats
        .cpu_stats
        .online_cpus
        .map(|c| c as u32)
        .or_else(|| {
            stats
                .cpu_stats
                .cpu_usage
                .percpu_usage
                .as_ref()
                .map(|v| v.len() as u32)
        })
        .unwrap_or(1)
        .max(1);

    let cpu_percent = calculate_cpu_percent(
        stats.cpu_stats.cpu_usage.total_usage,
        stats.precpu_stats.cpu_usage.total_usage,
        stats.cpu_stats.system_cpu_usage.unwrap_or(0),
        stats.precpu_stats.system_cpu_usage.unwrap_or(0),
        cpu_cores,
    );

    let raw_mem_usage = stats.memory_stats.usage.unwrap_or(0);
    let cache_bytes = match &stats.memory_stats.stats {
        Some(bollard::container::MemoryStatsStats::V1(v1)) => v1.cache,
        Some(bollard::container::MemoryStatsStats::V2(v2)) => v2.inactive_file,
        None => 0,
    };
    let mem_used_bytes = raw_mem_usage.saturating_sub(cache_bytes);
    let mem_limit_bytes = stats.memory_stats.limit.unwrap_or(0);
    let mem_percent = calculate_mem_percent(mem_used_bytes, mem_limit_bytes);

    let (net_rx_bytes, net_tx_bytes) = stats
        .networks
        .as_ref()
        .map(|nets| {
            nets.values().fold((0u64, 0u64), |(rx, tx), n| {
                (rx.saturating_add(n.rx_bytes), tx.saturating_add(n.tx_bytes))
            })
        })
        .unwrap_or((0, 0));

    let (net_rx_rate, net_tx_rate) = if let Some((prev_rx, prev_tx)) = prev_net
        && elapsed_secs > 0.0
    {
        let rx_delta = net_rx_bytes.saturating_sub(prev_rx) as f64;
        let tx_delta = net_tx_bytes.saturating_sub(prev_tx) as f64;
        (rx_delta / elapsed_secs, tx_delta / elapsed_secs)
    } else {
        (0.0, 0.0)
    };

    let (blk_read_bytes, blk_write_bytes) = stats
        .blkio_stats
        .io_service_bytes_recursive
        .as_ref()
        .map(|entries| {
            entries.iter().fold((0u64, 0u64), |(r, w), entry| {
                if entry.op.eq_ignore_ascii_case("read") {
                    (r.saturating_add(entry.value), w)
                } else if entry.op.eq_ignore_ascii_case("write") {
                    (r, w.saturating_add(entry.value))
                } else {
                    (r, w)
                }
            })
        })
        .unwrap_or((0, 0));

    let pids = stats.pids_stats.current.unwrap_or(0);

    ContainerStatsSnapshot {
        cpu_percent,
        cpu_cores,
        mem_used_bytes,
        mem_limit_bytes,
        mem_percent,
        net_rx_bytes,
        net_tx_bytes,
        net_rx_rate,
        net_tx_rate,
        blk_read_bytes,
        blk_write_bytes,
        pids,
    }
}

/// Formats a byte count into a human-readable binary unit string (`B`, `KiB`, `MiB`, `GiB`, `TiB`).
/// Compact byte label for dense summaries (e.g. `1.5M`, `42K`, `0B`).
pub fn format_bytes_compact(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = KIB * 1024;
    const GIB: u64 = MIB * 1024;
    const TIB: u64 = GIB * 1024;
    for (unit, suffix) in [(TIB, "T"), (GIB, "G"), (MIB, "M"), (KIB, "K")] {
        if bytes >= unit {
            let value = bytes as f64 / unit as f64;
            return if value >= 10.0 {
                format!("{value:.0}{suffix}")
            } else {
                format!("{value:.1}{suffix}")
            };
        }
    }
    format!("{bytes}B")
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    const TIB: f64 = GIB * 1024.0;

    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MIB {
        format!("{:.1} KiB", b / KIB)
    } else if b < GIB {
        format!("{:.1} MiB", b / MIB)
    } else if b < TIB {
        format!("{:.2} GiB", b / GIB)
    } else {
        format!("{:.2} TiB", b / TIB)
    }
}

/// Formats a byte-per-second throughput rate into a human-readable string (e.g., `14.2 MiB/s`).
pub fn format_rate(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec <= 0.0 {
        return "0 B/s".to_string();
    }
    format!("{}/s", format_bytes(bytes_per_sec.round() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calculate_cpu_percent_matches_docker_delta_formula() {
        // Container used 500ms of CPU during 2000ms of system CPU across 4 online cores -> 100.0%
        let pct = calculate_cpu_percent(1_500_000, 1_000_000, 12_000_000, 10_000_000, 4);
        assert!((pct - 100.0).abs() < 1e-6);

        // Zero system delta never produces NaN/Inf
        assert_eq!(calculate_cpu_percent(500, 100, 1000, 1000, 4), 0.0);
        // Underflow-safe saturating subtraction
        assert_eq!(calculate_cpu_percent(100, 500, 2000, 1000, 4), 0.0);
    }

    #[test]
    fn format_bytes_and_rate_units() {
        assert_eq!(format_bytes_compact(0), "0B");
        assert_eq!(format_bytes_compact(512), "512B");
        assert_eq!(format_bytes_compact(1024), "1.0K");
        assert_eq!(format_bytes_compact(1536 * 1024), "1.5M");
        assert_eq!(format_bytes_compact(2 * 1024 * 1024 * 1024), "2.0G");
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.0 KiB");
        assert_eq!(format_bytes(1536 * 1024), "1.5 MiB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");

        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(-5.0), "0 B/s");
        assert_eq!(format_rate(f64::NAN), "0 B/s");
        assert_eq!(format_rate(2048.0), "2.0 KiB/s");
    }

    #[test]
    fn stats_model_caps_history_at_60_samples() {
        let mut model = ContainerStatsModel::new();
        for i in 0..85 {
            model.push_sample(ContainerStatsSnapshot {
                cpu_percent: i as f64,
                mem_percent: (i as f64) * 0.5,
                ..Default::default()
            });
        }
        assert_eq!(model.cpu_history.len(), MAX_STATS_HISTORY);
        assert_eq!(model.mem_history.len(), MAX_STATS_HISTORY);
        assert_eq!(*model.cpu_history.front().unwrap(), 25.0);
        assert_eq!(*model.cpu_history.back().unwrap(), 84.0);
        assert_eq!(model.current.cpu_percent, 84.0);
    }
}
