//! Index of file hashes across every existing backup set, used to find
//! something to hardlink to. Any set can be the source of a hardlink, not
//! just the most recent, because backup disks are rotated and a set may be
//! partial or from a different source. Matching MD5 means identical content,
//! so it doesn't matter which set a copy comes from.

use super::backup_set::backup_sets;
use super::md5_store::Md5Store;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A file in an existing backup set
pub struct ExistingSetFile<'a> {
	/// Backup set folder containing the file
	pub set_path: &'a Path,
	/// Path relative to the backup set root
	pub rel_path: &'a Path,
	pub md5: [u8; 16],
}

impl ExistingSetFile<'_> {
	pub fn full_path(&self) -> PathBuf {
		self.set_path.join(self.rel_path)
	}

	pub fn set_name(&self) -> String {
		self.set_path
			.file_name()
			.map(|n| n.to_string_lossy().to_string())
			.unwrap_or_default()
	}
}

/// One version (content) of a path, and the sets that contain it
struct Version {
	hash: [u8; 16],
	/// Indexes into `ExistingSets::sets`
	sets: Vec<u16>,
}

pub struct ExistingSets {
	/// Backup set folders as found at load time, newest first
	sets: Vec<PathBuf>,
	/// Every distinct version of each path, with the sets holding it.
	/// Usually one version per path as most files don't change between sets.
	by_path: HashMap<Arc<Path>, Vec<Version>>,
	/// Paths that have had the given content in at least one set
	by_hash: HashMap<[u8; 16], Vec<Arc<Path>>>,
}

impl ExistingSets {
	/// Load the MD5 lists of all complete backup sets in `backup_root`.
	/// Fails if any set's MD5 list is missing or invalid.
	pub fn load(backup_root: &Path) -> io::Result<Self> {
		let mut sets: Vec<PathBuf> = backup_sets(&backup_root.to_string_lossy())?
			.into_iter()
			.map(|entry| entry.path())
			.collect();
		// Names are dhb-set-YYYYMMDD-HHMMSS so reverse name order is newest first
		sets.sort();
		sets.reverse();

		let mut index = ExistingSets {
			sets: Vec::new(),
			by_path: HashMap::new(),
			by_hash: HashMap::new(),
		};
		for (set_index, set_path) in sets.iter().enumerate() {
			let set_index = u16::try_from(set_index)
				.map_err(|_| io::Error::other("Too many backup sets (max 65536)"))?;
			let store = Md5Store::load_from_backup(set_path)?;
			for (rel_path, hash) in store.into_entries() {
				index.record_file_in_set(rel_path, hash, set_index);
			}
		}
		index.sets = sets;
		Ok(index)
	}

	/// Index one line of a set's MD5 list: set `set_index` holds `rel_path`
	/// with content `hash`. An unchanged file just gains another set on its
	/// existing version; new content becomes a new version, also findable by hash.
	fn record_file_in_set(&mut self, rel_path: PathBuf, hash: [u8; 16], set_index: u16) {
		// Both maps share one allocation of each path
		let path = match self.by_path.get_key_value(rel_path.as_path()) {
			Some((existing, _)) => Arc::clone(existing),
			None => Arc::from(rel_path),
		};

		let versions = self.by_path.entry(Arc::clone(&path)).or_default();
		if let Some(version) = versions.iter_mut().find(|v| v.hash == hash) {
			// Same content at this path as in another set
			version.sets.push(set_index);
		} else {
			versions.push(Version {
				hash,
				sets: vec![set_index],
			});
			self.by_hash.entry(hash).or_default().push(path);
		}
	}

	/// Forget a backup set (e.g. after auto-delete removed it) so nothing
	/// tries to hardlink to its files. Copies in other sets remain usable.
	pub fn remove_set(&mut self, set_path: &Path) {
		let Some(removed) = self
			.sets
			.iter()
			.position(|s| s.file_name() == set_path.file_name())
		else {
			return;
		};
		let removed = removed as u16;
		let by_hash = &mut self.by_hash;
		self.by_path.retain(|path, versions| {
			versions.retain_mut(|version| {
				version.sets.retain(|&s| s != removed);
				if !version.sets.is_empty() {
					return true;
				}
				// No set has this version any more
				if let Some(paths) = by_hash.get_mut(&version.hash) {
					paths.retain(|p| p != path);
					if paths.is_empty() {
						by_hash.remove(&version.hash);
					}
				}
				false
			});
			!versions.is_empty()
		});
	}

	/// Backup set folders as found at load time, newest first
	pub fn sets(&self) -> &[PathBuf] {
		&self.sets
	}

	pub fn most_recent(&self) -> Option<&Path> {
		self.sets.first().map(PathBuf::as_path)
	}

	pub fn is_empty(&self) -> bool {
		self.sets.is_empty()
	}

	/// Each distinct version of the file at this relative path, one copy each
	pub fn find_by_path<'a>(
		&'a self,
		rel_path: &Path,
	) -> impl Iterator<Item = ExistingSetFile<'a>> + 'a {
		self.by_path
			.get_key_value(rel_path)
			.into_iter()
			.flat_map(|(path, versions)| {
				versions
					.iter()
					.map(|version| self.existing_file(path, version))
			})
	}

	/// A copy of a file with the given content, from any set
	pub fn find_by_hash(&self, hash: &[u8; 16]) -> Option<ExistingSetFile<'_>> {
		let path = self.by_hash.get(hash)?.first()?;
		let version = self.by_path.get(path)?.iter().find(|v| v.hash == *hash)?;
		Some(self.existing_file(path, version))
	}

	fn existing_file<'a>(&'a self, path: &'a Path, version: &Version) -> ExistingSetFile<'a> {
		ExistingSetFile {
			set_path: &self.sets[version.sets[0] as usize],
			rel_path: path,
			md5: version.hash,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::tempdir;

	const A: [u8; 16] = [1; 16];
	const B: [u8; 16] = [2; 16];
	const C: [u8; 16] = [3; 16];

	fn make_set(root: &Path, name: &str, entries: &[(&str, [u8; 16])]) {
		let set_path = root.join(name);
		std::fs::create_dir(&set_path).unwrap();
		let mut store = Md5Store::new(&set_path, name);
		for (path, hash) in entries {
			store.add_hash(Path::new(path), *hash);
		}
		store.save().unwrap();
	}

	fn hashes_at(sets: &ExistingSets, path: &str) -> Vec<[u8; 16]> {
		let mut hashes: Vec<_> = sets.find_by_path(Path::new(path)).map(|f| f.md5).collect();
		hashes.sort();
		hashes
	}

	#[test]
	fn finds_files_in_any_set() {
		let root = tempdir().unwrap();
		make_set(
			root.path(),
			"dhb-set-20260101-000000",
			&[("x", A), ("y", B)],
		);
		make_set(root.path(), "dhb-set-20260102-000000", &[("x", C)]);
		make_set(root.path(), "dhb-set-20260103-000000", &[]);

		let sets = ExistingSets::load(root.path()).unwrap();

		assert_eq!(
			sets.most_recent().unwrap().file_name().unwrap(),
			"dhb-set-20260103-000000"
		);

		// Every version of a path is offered, not just one set's
		assert_eq!(hashes_at(&sets, "x"), vec![A, C]);
		let y: Vec<_> = sets.find_by_path(Path::new("y")).collect();
		assert_eq!(y.len(), 1);
		assert_eq!(y[0].set_name(), "dhb-set-20260101-000000");

		let by_hash = sets.find_by_hash(&A).unwrap();
		assert_eq!(by_hash.set_name(), "dhb-set-20260101-000000");
		assert_eq!(by_hash.rel_path, Path::new("x"));

		assert_eq!(sets.find_by_path(Path::new("z")).count(), 0);
		assert!(sets.find_by_hash(&[9u8; 16]).is_none());
	}

	#[test]
	fn removing_a_set_keeps_copies_in_other_sets() {
		let root = tempdir().unwrap();
		make_set(
			root.path(),
			"dhb-set-20260101-000000",
			&[("x", A), ("y", B)],
		);
		make_set(
			root.path(),
			"dhb-set-20260102-000000",
			&[("x", A), ("z", C)],
		);
		make_set(root.path(), "dhb-set-20260103-000000", &[("x", A)]);
		let mut sets = ExistingSets::load(root.path()).unwrap();

		sets.remove_set(&root.path().join("dhb-set-20260103-000000"));
		sets.remove_set(&root.path().join("dhb-set-20260102-000000"));

		// x and A survive via the oldest set
		let x: Vec<_> = sets.find_by_path(Path::new("x")).collect();
		assert_eq!(x.len(), 1);
		assert_eq!(x[0].set_name(), "dhb-set-20260101-000000");
		assert_eq!(
			sets.find_by_hash(&A).unwrap().set_name(),
			"dhb-set-20260101-000000"
		);
		// z and C only existed in a removed set
		assert_eq!(sets.find_by_path(Path::new("z")).count(), 0);
		assert!(sets.find_by_hash(&C).is_none());
		// Untouched
		assert!(sets.find_by_hash(&B).is_some());
	}

	#[test]
	fn same_content_at_several_paths() {
		let root = tempdir().unwrap();
		make_set(root.path(), "dhb-set-20260101-000000", &[("x", A)]);
		make_set(root.path(), "dhb-set-20260102-000000", &[("moved/x", A)]);
		let mut sets = ExistingSets::load(root.path()).unwrap();

		sets.remove_set(&root.path().join("dhb-set-20260102-000000"));

		let found = sets.find_by_hash(&A).unwrap();
		assert_eq!(found.rel_path, Path::new("x"));
		assert_eq!(found.set_name(), "dhb-set-20260101-000000");
	}

	#[test]
	fn fails_if_any_set_has_no_md5_list() {
		let root = tempdir().unwrap();
		make_set(root.path(), "dhb-set-20260101-000000", &[]);
		std::fs::create_dir(root.path().join("dhb-set-20260102-000000")).unwrap();

		let err = ExistingSets::load(root.path())
			.err()
			.expect("Should fail when a set has no MD5 list");
		assert!(err.to_string().contains("dhb-set-20260102-000000"));
	}
}
