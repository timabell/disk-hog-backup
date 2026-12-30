//! The dashboard's numbers as text: rates, counts, times and bars

use std::time::Duration;

pub(super) fn progress_bar(fraction: f64, width: usize) -> String {
	let filled = ((fraction.clamp(0.0, 1.0) * width as f64).round() as usize).min(width);
	format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

pub(super) fn rate(amount: u64, elapsed: Duration) -> Option<f64> {
	(!elapsed.is_zero()).then_some(amount as f64 / elapsed.as_secs_f64())
}

pub(super) fn mb(rate: Option<f64>) -> String {
	match rate {
		Some(rate) => format!("{:.0}", rate / 1_000_000.0),
		None => "-".to_string(),
	}
}

pub(super) fn mb_per_sec(rate: Option<f64>) -> String {
	match rate {
		Some(_) => format!("{} MB/s", mb(rate)),
		None => "-".to_string(),
	}
}

pub(super) fn thousands(n: u64) -> String {
	let digits = n.to_string();
	let mut out = String::new();
	for (i, c) in digits.chars().enumerate() {
		if i > 0 && (digits.len() - i) % 3 == 0 {
			out.push(',');
		}
		out.push(c);
	}
	out
}

pub(super) fn format_hms(duration: Duration) -> String {
	let secs = duration.as_secs();
	format!(
		"{:02}:{:02}:{:02}",
		secs / 3600,
		(secs % 3600) / 60,
		secs % 60
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn thousands_separators() {
		assert_eq!(thousands(0), "0");
		assert_eq!(thousands(999), "999");
		assert_eq!(thousands(1_000), "1,000");
		assert_eq!(thousands(1_234_567), "1,234,567");
	}
}
