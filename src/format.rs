//! Shared wording for sizes, counts and times, used by the window, the log and the tray.

use crate::memory::{GB, MB};

/// A size a person can compare at a glance: `4.1 GB`, `820 MB`, `12 MB`.
pub fn fmt_bytes(bytes: u64) -> String {
    // 1000 MB and up reads better as GB, so nothing ever shows as "1016 MB".
    if bytes >= 1000 * MB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB || bytes == 0 {
        format!("{} MB", (bytes as f64 / MB as f64).round())
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// The same, always with a sign: `+1.4 GB`, `-120 MB`.
pub fn fmt_signed_bytes(delta: i64) -> String {
    let sign = if delta < 0 { "-" } else { "+" };
    format!("{sign}{}", fmt_bytes(delta.unsigned_abs()))
}

/// `1 app`, `3 apps`, `2 processes`.
pub fn count(n: usize, noun: &str) -> String {
    match (n, noun.ends_with('s')) {
        (1, _) => format!("1 {noun}"),
        (_, true) => format!("{n} {noun}es"),
        (_, false) => format!("{n} {noun}s"),
    }
}

/// `A`, `A and B`, `A, B and C`.
pub fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Makes the first letter a capital.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A length of time in its largest unit: `45 seconds`, `20 minutes`, `3 hours`.
pub fn duration(seconds: i64) -> String {
    let (n, unit) = match seconds.max(0) {
        s if s < 90 => (s, "second"),
        s if s < 90 * 60 => ((s + 30) / 60, "minute"),
        s => ((s + 1800) / 3600, "hour"),
    };
    count(n as usize, unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(fmt_bytes(0), "0 MB");
        assert_eq!(fmt_bytes(512), "1 KB");
        assert_eq!(fmt_bytes(256 * MB), "256 MB");
        assert_eq!(fmt_bytes(1016 * MB), "1.0 GB");
        assert_eq!(fmt_bytes(2 * GB), "2.0 GB");
        assert_eq!(fmt_signed_bytes(1536 * MB as i64), "+1.5 GB");
        assert_eq!(fmt_signed_bytes(-(120 * MB as i64)), "-120 MB");
    }

    #[test]
    fn counts_and_times_use_the_right_plural() {
        assert_eq!(count(1, "process"), "1 process");
        assert_eq!(count(3, "process"), "3 processes");
        assert_eq!(count(0, "app"), "0 apps");
        assert_eq!(list(&["A".into(), "B".into(), "C".into()]), "A, B and C");
        assert_eq!(duration(40), "40 seconds");
        assert_eq!(duration(20 * 60), "20 minutes");
        assert_eq!(duration(3 * 3600), "3 hours");
    }
}
