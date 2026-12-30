use glob::{MatchOptions, Pattern};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::report::counters::Counters;

use crate::report::op::Op;

/// Represents a single ignore pattern
#[derive(Clone)]
pub(crate) struct IgnorePattern {
	/// Glob to match, without any leading `!`, leading `/` or trailing `/`
	glob: Pattern,
	/// Only matches directories (pattern ends with /)
	is_directory: bool,
	/// Matched against the path from the source root rather than against any
	/// single component (pattern starts with / or has a / in the middle)
	is_anchored: bool,
	is_negated: bool,
	/// Folder of the .dhbignore file the pattern came from. Anchored patterns
	/// (`/foo`, `foo/bar`) are relative to this. None for built-in defaults,
	/// which are relative to the source root.
	base_dir: Option<PathBuf>,
}

impl IgnorePattern {
	fn new(pattern: &str, base_dir: Option<PathBuf>) -> Self {
		let (is_negated, pattern) = match pattern.strip_prefix('!') {
			Some(rest) => (true, rest),
			None => (false, pattern),
		};
		let (is_directory, pattern) = match pattern.strip_suffix('/') {
			Some(rest) => (true, rest),
			None => (false, pattern),
		};
		let (has_leading_slash, pattern) = match pattern.strip_prefix('/') {
			Some(rest) => (true, rest),
			None => (false, pattern),
		};

		Self {
			// A pattern that isn't a valid glob (e.g. an unclosed `[`) is
			// matched literally
			glob: Pattern::new(pattern)
				.or_else(|_| Pattern::new(&Pattern::escape(pattern)))
				.expect("escaped pattern is always valid"),
			is_directory,
			is_anchored: has_leading_slash || pattern.contains('/'),
			is_negated,
			base_dir,
		}
	}

	/// Check if a path matches this pattern. Anything inside a matching
	/// directory also matches. `source_root` is used for patterns that
	/// didn't come from a .dhbignore file.
	fn matches(&self, path: &Path, source_root: &Path) -> bool {
		let base_dir = self.base_dir.as_deref().unwrap_or(source_root);
		let rel_path = match path.strip_prefix(base_dir) {
			Ok(p) => p,
			Err(_) => return false,
		};
		let components: Vec<String> = rel_path
			.components()
			.map(|c| c.as_os_str().to_string_lossy().into_owned())
			.collect();
		let last = components.len().saturating_sub(1);

		// A match on the final component (the path itself) only counts for
		// directory patterns if the path is a directory. A match on an
		// earlier component means the path is inside a matching directory.
		let counts = |i: usize| i < last || !self.is_directory || path.is_dir();

		if self.is_anchored {
			// Try the pattern against each leading part of the path
			(0..components.len())
				.any(|i| glob_match(&self.glob, &components[..=i].join("/")) && counts(i))
		} else {
			components
				.iter()
				.enumerate()
				.any(|(i, component)| glob_match(&self.glob, component) && counts(i))
		}
	}
}

/// `*` must not cross `/`, so `a/*` doesn't match `a/b/c`
const MATCH_OPTIONS: MatchOptions = MatchOptions {
	case_sensitive: true,
	require_literal_separator: true,
	require_literal_leading_dot: false,
};

fn glob_match(pattern: &Pattern, s: &str) -> bool {
	pattern.matches_with(s, MATCH_OPTIONS)
}

/// Manager for ignore patterns
#[derive(Clone)]
pub(crate) struct IgnoreManager {
	pub(crate) patterns: Vec<IgnorePattern>,
}

impl IgnoreManager {
	pub(crate) fn new() -> Self {
		Self {
			patterns: Vec::new(),
		}
	}

	pub(crate) fn load_patterns_from_file(&mut self, path: &Path) -> io::Result<()> {
		let file = match fs::File::open(path) {
			Ok(file) => file,
			Err(ref e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
			Err(e) => return Err(e),
		};

		let base_dir = path.parent().map(Path::to_path_buf);
		let reader = BufReader::new(file);
		for line in reader.lines() {
			let line = line?;
			let line = line.trim();
			if !line.is_empty() && !line.starts_with('#') {
				self.patterns
					.push(IgnorePattern::new(line, base_dir.clone()));
			}
		}

		Ok(())
	}

	pub(crate) fn should_ignore(&self, path: &Path, base_dir: &Path) -> bool {
		let mut should_ignore = false;

		for pattern in &self.patterns {
			if pattern.matches(path, base_dir) {
				// If it's a negated pattern, we explicitly include it
				if pattern.is_negated {
					return false;
				}
				// Otherwise, mark it for ignoring
				should_ignore = true;
			}
		}

		should_ignore
	}
}

/// `inherited` plus the patterns in the folder's own `.dhbignore`, if any
pub(crate) fn load_ignore_file(
	folder: &Path,
	inherited: IgnoreManager,
	counters: &Counters,
) -> io::Result<IgnoreManager> {
	let mut ignore_manager = inherited;
	let ignore_file = folder.join(".dhbignore");
	if counters.time(Op::SrcMeta, || ignore_file.exists()) {
		counters
			.time(Op::SrcMeta, || {
				ignore_manager.load_patterns_from_file(&ignore_file)
			})
			.map_err(crate::error::about(ignore_file.display()))?;
	}
	Ok(ignore_manager)
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::tempdir;

	fn glob_match(pattern: &str, s: &str) -> bool {
		IgnorePattern::new(pattern, None)
			.glob
			.matches_with(s, MATCH_OPTIONS)
	}

	#[test]
	fn glob_star() {
		assert!(glob_match("*.tmp", "a.tmp"));
		assert!(glob_match("*.tmp", ".tmp"));
		assert!(!glob_match("*.tmp", "a.tmp.txt"));
		assert!(glob_match("bad*news", "bad-old-news"));
		assert!(!glob_match("a*b", "a/b"), "* must not cross /");
	}

	#[test]
	fn glob_character_class() {
		assert!(glob_match("[Tt]rash*", "Trash"));
		assert!(glob_match("[Tt]rash*", "trash-foo"));
		assert!(!glob_match("[Tt]rash*", "Xrash"));
		assert!(glob_match("file[0-9].txt", "file7.txt"));
		assert!(!glob_match("file[0-9].txt", "fileA.txt"));
		assert!(glob_match("[!a]b", "cb"));
		assert!(!glob_match("[!a]b", "ab"));
	}

	#[test]
	fn invalid_glob_is_matched_literally() {
		assert!(glob_match("a[b", "a[b"));
		assert!(!glob_match("a[b", "ab"));
	}

	#[test]
	fn anchored_pattern_with_character_class() {
		let dir = tempdir().unwrap();
		let base = dir.path();
		fs::create_dir_all(base.join(".local/share/Trash/files")).unwrap();
		fs::create_dir_all(base.join(".local/share/trash-foo")).unwrap();
		fs::create_dir_all(base.join(".local/share/keep")).unwrap();
		fs::create_dir_all(base.join("nested/.local/share/Trash")).unwrap();

		let pattern = IgnorePattern::new(".local/share/[Tt]rash*", None);
		assert!(pattern.matches(&base.join(".local/share/Trash"), base));
		assert!(pattern.matches(&base.join(".local/share/Trash/files"), base));
		assert!(pattern.matches(&base.join(".local/share/trash-foo"), base));
		assert!(!pattern.matches(&base.join(".local/share/keep"), base));
		assert!(
			!pattern.matches(&base.join("nested/.local/share/Trash"), base),
			"pattern with a / in the middle is relative to the root"
		);
	}

	#[test]
	fn directory_pattern_with_character_class() {
		let dir = tempdir().unwrap();
		let base = dir.path();
		// In different folders, as Windows and macOS don't tell Build and
		// build apart
		fs::create_dir_all(base.join("a/Build")).unwrap();
		fs::create_dir_all(base.join("b")).unwrap();
		fs::write(base.join("b/build"), "file not dir").unwrap();

		let pattern = IgnorePattern::new("[Bb]uild/", None);
		assert!(pattern.matches(&base.join("a/Build"), base));
		assert!(
			!pattern.matches(&base.join("b/build"), base),
			"directory pattern must not match a file"
		);
	}
}
