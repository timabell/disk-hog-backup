//! One line of an MD5 list, in `md5sum`'s format: the hash in hex, two
//! spaces, and the path. A path with a backslash, newline or carriage
//! return has them escaped, and the line starts with a backslash, as GNU
//! `md5sum` does.

use std::fmt::Write;
use std::path::{Path, PathBuf};

/// The line for `path`, without its newline
pub(super) fn format(path: &Path, hash: &[u8; 16]) -> String {
	let path_str = path.to_string_lossy();
	let hash_hex = hash.iter().fold(String::with_capacity(32), |mut acc, &b| {
		write!(acc, "{:02x}", b).unwrap();
		acc
	});

	// Backslashes first, so the escapes added after aren't escaped again
	let escaped_path = path_str
		.replace('\\', "\\\\")
		.replace('\n', "\\n")
		.replace('\r', "\\r");

	if escaped_path.len() != path_str.len() {
		format!("\\{}  {}", hash_hex, escaped_path)
	} else {
		format!("{}  {}", hash_hex, escaped_path)
	}
}

/// The hash and path in a line, or `None` if it isn't one
pub(super) fn parse(line: &str) -> Option<([u8; 16], PathBuf)> {
	// Check if the line starts with a backslash (indicating special characters)
	let line = if let Some(stripped) = line.strip_prefix('\\') {
		stripped // Remove the leading backslash
	} else {
		line
	};

	let parts: Vec<&str> = line.splitn(2, "  ").collect();
	if parts.len() != 2 {
		return None;
	}

	let hex_hash = parts[0];
	let escaped_path = parts[1];

	if hex_hash.len() != 32 {
		return None;
	}

	// Parse the hash
	let mut hash = [0u8; 16];
	for i in 0..16 {
		let byte_str = &hex_hash[i * 2..i * 2 + 2];
		match u8::from_str_radix(byte_str, 16) {
			Ok(byte) => hash[i] = byte,
			Err(_) => return None,
		}
	}

	// Unescape the path
	let unescaped_path = unescape_path(escaped_path);

	Some((hash, PathBuf::from(unescaped_path)))
}

fn unescape_path(escaped_path: &str) -> String {
	let mut unescaped_path = String::new();
	let mut i = 0;
	let chars: Vec<char> = escaped_path.chars().collect();

	while i < chars.len() {
		let c = chars[i];
		if c == '\\' && i + 1 < chars.len() {
			// Check for escaped characters
			let next_char = chars[i + 1];
			match next_char {
				'n' => {
					unescaped_path.push('\n');
					i += 2;
				}
				'r' => {
					unescaped_path.push('\r');
					i += 2;
				}
				'\\' => {
					unescaped_path.push('\\');
					i += 2;
				}
				_ => {
					// Not a special escape sequence, just a backslash
					unescaped_path.push('\\');
					i += 1;
				}
			}
		} else {
			unescaped_path.push(c);
			i += 1;
		}
	}

	unescaped_path
}
