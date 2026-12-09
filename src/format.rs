//! Shared human-readable formatting helpers for the GUI, logs, and tray tooltip.

/// Formats a byte count into a clean human-readable string (KB, MB, or GB).
pub fn fmt_bytes(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if bytes == 0 {
        "0 MB".to_string()
    } else {
        format!("{:.0} KB", (b / KB).max(1.0))
    }
}

/// Formats a signed byte difference with an explicit `+` or `-` prefix (e.g. `"+1.42 GB"`, `"-120 MB"`).
pub fn fmt_signed_bytes(delta: i64) -> String {
    if delta >= 0 {
        format!("+{}", fmt_bytes(delta as u64))
    } else {
        format!("-{}", fmt_bytes(delta.unsigned_abs()))
    }
}

/// Truncates a string safely at UTF-8 character boundaries.
pub fn truncate(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars <= 3 {
        s.chars().take(max_chars).collect()
    } else {
        let head: String = s.chars().take(max_chars - 3).collect();
        format!("{head}...")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_kb_mb_gb_and_signed_deltas() {
        assert_eq!(fmt_bytes(0), "0 MB");
        assert_eq!(fmt_bytes(512), "1 KB");
        assert_eq!(fmt_bytes(512 * 1024), "512 KB");
        assert_eq!(fmt_bytes(256 * 1024 * 1024), "256 MB");
        assert_eq!(fmt_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");

        assert_eq!(fmt_signed_bytes(1024 * 1024 * 1536), "+1.50 GB");
        assert_eq!(fmt_signed_bytes(-(120 * 1024 * 1024)), "-120 MB");
    }
}
