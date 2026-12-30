//! The environment a run happens in (ADR-006, Stats: Environment), so a
//! report can be placed among the setups in ADR-006's problem space. Holds
//! nothing that identifies a person: no host name, paths, serials or labels.

use std::fs;
use std::path::{Path, PathBuf};

use crate::disk::identity::get_disk_identity;

#[derive(Debug, Clone, Default)]
pub struct Environment {
	pub os: String,
	pub cpu: String,
	pub memory: Option<u64>,
	pub source_disk: String,
	pub backup_disk: String,
}

impl Environment {
	/// Look up the environment for backing up `source` to `backup_root`.
	/// Anything that can't be found is reported as unknown.
	pub fn detect(source: &Path, backup_root: &Path) -> Self {
		let system = sysinfo::System::new_with_specifics(
			sysinfo::RefreshKind::nothing()
				.with_cpu(sysinfo::CpuRefreshKind::nothing())
				.with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram()),
		)
		.ok();

		let os = format!(
			"{} (kernel {})",
			sysinfo::System::long_os_version().unwrap_or_else(|_| std::env::consts::OS.into()),
			sysinfo::System::kernel_version().unwrap_or_else(|_| "unknown".into())
		);
		let cpu = system
			.as_ref()
			.and_then(|s| s.cpus().first().map(|cpu| cpu.brand().trim().to_string()))
			.filter(|brand| !brand.is_empty())
			.unwrap_or_else(|| "unknown".into());
		let cores = sysinfo::System::physical_core_count()
			.map(|n| format!(", {} cores", n))
			.unwrap_or_default();
		let threads = system
			.as_ref()
			.map(|s| format!(", {} threads", s.cpus().len()))
			.unwrap_or_default();

		Environment {
			os,
			cpu: format!("{}{}{}", cpu, cores, threads),
			memory: system.as_ref().map(sysinfo::System::total_memory),
			source_disk: describe_storage(source),
			backup_disk: describe_storage(backup_root),
		}
	}
}

/// The storage stack under `path`, e.g. "ext4 on LUKS on sdb (USB, rotational)"
pub fn describe_storage(path: &Path) -> String {
	let Ok(identity) = get_disk_identity(path) else {
		return "unknown".into();
	};
	let layers = storage_layers(Path::new("/sys/class/block"), Path::new(&identity.device));
	if layers.is_empty() {
		identity.file_system
	} else {
		format!("{} on {}", identity.file_system, layers.join(" on "))
	}
}

/// The block devices under `device`, from the top down: encryption and
/// volume layers, then the physical disks with what they say about
/// themselves. Linux only: elsewhere `sys_block` doesn't exist and this is
/// empty.
fn storage_layers(sys_block: &Path, device: &Path) -> Vec<String> {
	let Some(name) = block_device_name(sys_block, device) else {
		return vec![];
	};
	let mut layers = vec![];
	describe_block_device(sys_block, &name, &mut layers, 0);
	layers
}

/// The kernel's name for a device such as /dev/sdb1 or /dev/mapper/backup
/// (dm-0), even where the device node itself can't be seen
fn block_device_name(sys_block: &Path, device: &Path) -> Option<String> {
	let file_name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string());
	if let Some(name) = device.canonicalize().ok().as_deref().and_then(file_name) {
		return Some(name);
	}
	let name = file_name(device)?;
	if sys_block.join(&name).exists() {
		return Some(name);
	}
	// A device mapper name, e.g. /dev/mapper/luks-1234
	fs::read_dir(sys_block)
		.ok()?
		.filter_map(Result::ok)
		.find(|entry| read_trimmed(&entry.path().join("dm/name")).as_deref() == Some(&name))
		.map(|entry| entry.file_name().to_string_lossy().to_string())
}

fn describe_block_device(sys_block: &Path, name: &str, layers: &mut Vec<String>, depth: usize) {
	let dev = sys_block.join(name);
	if depth > 8 || !dev.exists() {
		return;
	}

	// Device mapper: dm-crypt (LUKS), LVM and so on, sitting on other devices
	if let Some(uuid) = read_trimmed(&dev.join("dm/uuid")) {
		let kind = match uuid.split('-').next().unwrap_or("") {
			"CRYPT" if uuid.starts_with("CRYPT-LUKS") => "LUKS".to_string(),
			"CRYPT" => "dm-crypt".to_string(),
			"LVM" => "LVM".to_string(),
			other if !other.is_empty() => format!("device mapper ({})", other.to_lowercase()),
			_ => "device mapper".to_string(),
		};
		layers.push(kind);
		describe_lower_devices(sys_block, &dev, layers, depth);
		return;
	}

	// Software RAID
	if let Some(level) = read_trimmed(&dev.join("md/level")) {
		layers.push(format!("md {}", level));
		describe_lower_devices(sys_block, &dev, layers, depth);
		return;
	}

	// A partition: describe the disk it's on
	if dev.join("partition").exists() {
		if let Some(disk) = dev
			.canonicalize()
			.ok()
			.and_then(|p| p.parent().map(Path::to_path_buf))
			.and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
		{
			describe_block_device(sys_block, &disk, layers, depth + 1);
		}
		return;
	}

	layers.push(describe_physical_disk(name, &dev));
}

fn describe_lower_devices(sys_block: &Path, dev: &Path, layers: &mut Vec<String>, depth: usize) {
	let Ok(entries) = fs::read_dir(dev.join("slaves")) else {
		return;
	};
	let mut lower: Vec<String> = entries
		.filter_map(Result::ok)
		.map(|e| e.file_name().to_string_lossy().to_string())
		.collect();
	lower.sort();
	for name in lower {
		describe_block_device(sys_block, &name, layers, depth + 1);
	}
}

fn describe_physical_disk(name: &str, dev: &Path) -> String {
	let mut details = vec![];
	let real_path = dev.canonicalize().unwrap_or_else(|_| PathBuf::from(dev));
	if real_path.to_string_lossy().contains("/usb") {
		details.push("USB".to_string());
	}
	match read_trimmed(&dev.join("queue/rotational")).as_deref() {
		Some("1") => details.push("rotational".to_string()),
		Some("0") => details.push("non-rotational".to_string()),
		_ => {}
	}
	if let Some(model) = read_trimmed(&dev.join("device/model")).filter(|m| !m.is_empty()) {
		details.push(format!("model {}", model));
	}
	if details.is_empty() {
		name.to_string()
	} else {
		format!("{} ({})", name, details.join(", "))
	}
}

fn read_trimmed(path: &Path) -> Option<String> {
	fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
	use super::*;
	use tempfile::tempdir;

	fn write(path: &Path, contents: &str) {
		fs::create_dir_all(path.parent().unwrap()).unwrap();
		fs::write(path, contents).unwrap();
	}

	#[cfg(unix)]
	#[test]
	fn describes_luks_on_a_partition_of_a_usb_disk() {
		use std::os::unix::fs::symlink;

		// A fake /sys: devices live under "devices", /sys/class/block holds links
		let sys = tempdir().unwrap();
		let devices = sys.path().join("devices/usb1/host0/block");
		let disk = devices.join("sdb");
		write(&disk.join("queue/rotational"), "1\n");
		write(&disk.join("device/model"), "Example Disk   \n");
		write(&disk.join("sdb1/partition"), "1\n");
		let dm = sys.path().join("devices/virtual/block/dm-0");
		write(&dm.join("dm/uuid"), "CRYPT-LUKS2-abc-luks-abc\n");
		fs::create_dir_all(dm.join("slaves")).unwrap();

		let class = sys.path().join("class/block");
		fs::create_dir_all(&class).unwrap();
		symlink(&disk, class.join("sdb")).unwrap();
		symlink(disk.join("sdb1"), class.join("sdb1")).unwrap();
		symlink(&dm, class.join("dm-0")).unwrap();
		symlink(disk.join("sdb1"), dm.join("slaves/sdb1")).unwrap();

		// The device node the filesystem is mounted from
		let dev = sys.path().join("dev");
		fs::create_dir_all(&dev).unwrap();
		write(&dev.join("dm-0"), "");

		assert_eq!(
			storage_layers(&class, &dev.join("dm-0")),
			vec!["LUKS", "sdb (USB, rotational, model Example Disk)"]
		);
	}

	#[test]
	fn finds_devices_whose_node_cannot_be_seen() {
		let sys = tempdir().unwrap();
		write(&sys.path().join("vda/queue/rotational"), "0\n");
		write(&sys.path().join("dm-3/dm/name"), "luks-1234\n");

		assert_eq!(
			block_device_name(sys.path(), Path::new("/no/such/dev/vda")),
			Some("vda".to_string())
		);
		assert_eq!(
			block_device_name(sys.path(), Path::new("/no/such/dev/mapper/luks-1234")),
			Some("dm-3".to_string())
		);
	}

	#[test]
	fn unknown_device_has_no_layers() {
		let sys = tempdir().unwrap();
		assert!(storage_layers(sys.path(), Path::new("/no/such/device")).is_empty());
	}
}
