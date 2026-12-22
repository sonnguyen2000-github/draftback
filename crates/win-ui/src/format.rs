//! Date grouping, size formatting, and diagnostics helpers for `draftback-ui`.

use draftback_win_ipc::{DaemonStatusDto, StorageStatsDto};

const MS_PER_DAY: u64 = 86_400_000;

/// Groups a millisecond UNIX timestamp into `"Today"`, `"Yesterday"`, or `"YYYY-MM-DD"` (UTC).
pub fn group_label_for_timestamp(ts_ms: u64, now_ms: u64) -> String {
    let ts_day = ts_ms / MS_PER_DAY;
    let now_day = now_ms / MS_PER_DAY;
    if ts_day >= now_day {
        "Today".to_string()
    } else if now_day - ts_day == 1 {
        "Yesterday".to_string()
    } else {
        let (y, m, d) = civil_from_days(ts_day as i64);
        format!("{y:04}-{m:02}-{d:02}")
    }
}

/// Formats `HH:MM` (UTC) from a millisecond UNIX timestamp.
pub fn format_time_hm(ts_ms: u64) -> String {
    let secs_in_day = (ts_ms / 1000) % 86_400;
    let hours = secs_in_day / 3_600;
    let mins = (secs_in_day % 3_600) / 60;
    format!("{hours:02}:{mins:02}")
}

/// Formats byte counts into human-readable `B` / `KB` / `MB` strings.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Builds a copy-ready diagnostics summary for bug reports.
pub fn build_diagnostics_text(
    version: &str,
    status: Option<&DaemonStatusDto>,
    stats: Option<&StorageStatsDto>,
) -> String {
    let mut lines = vec![
        format!("Draftback Windows v{version}"),
        format!("OS: {} ({})", std::env::consts::OS, std::env::consts::ARCH),
    ];
    if let Some(st) = status {
        lines.push(format!(
            "Permissions: UIA={}, Hook={}, Elevated={}",
            st.accessibility, st.input_monitoring, st.elevated
        ));
        lines.push(format!(
            "Store: ready={}, paused={}, error={:?}",
            st.store_ready, st.paused, st.store_error
        ));
    }
    if let Some(sp) = stats {
        lines.push(format!(
            "Storage: drafts={}, text={}, db={}",
            sp.draft_count,
            format_bytes(sp.total_text_bytes as u64),
            format_bytes(sp.db_file_bytes)
        ));
        lines.push(format!(
            "Settings: ttl={}h, max_disk={}MB, max_ram={}MB, elevated_task={}, auto_update={}",
            sp.settings.ttl_hours,
            sp.settings.max_disk_mb,
            sp.settings.max_ram_cache_mb,
            sp.settings.run_elevated,
            sp.settings.auto_update
        ));
    }
    lines.join("\n")
}

// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_today_yesterday_and_older_dates() {
        let now = 1_797_552_000_000; // exact day boundary
        assert_eq!(
            group_label_for_timestamp(now + 5_000, now + 10_000),
            "Today"
        );
        assert_eq!(
            group_label_for_timestamp(now - MS_PER_DAY + 1_000, now + 10_000),
            "Yesterday"
        );
        let older = group_label_for_timestamp(now - 3 * MS_PER_DAY, now + 10_000);
        assert!(older.len() == 10 && older.contains('-'));
    }

    #[test]
    fn formats_bytes_and_time_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_time_hm(3_660_000), "01:01");
    }
}
