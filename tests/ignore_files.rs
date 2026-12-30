//! .dhbignore files

mod common;

use common::{create_test_file, create_tmp_folder, disk_hog_backup_cmd};
use disk_hog_backup::backup_sets::backup_set::backup_sets as get_backup_sets;
use std::io;

#[test]
fn test_dhbignore_functionality() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_ignore")?;
	let destination = create_tmp_folder("backups_ignore")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
# This comment should be ignored without error
# Format roughly based on https://git-scm.com/docs/gitignore

# wildcards
*.tmp
*temp*
bad*news
nope-*

# match exact file or folder at any depth
evil

# match only folders when trailing slash present, at any depth
build/
snowflake/
bing*bong/

# absolute paths - only match at root level
alpha/beta
alpha/delta/
/gamma
/root-file.txt
/nested/absolute/specific-file.txt

# negation: ignore log and then exclude one file from that
*.log
!important.log

"#,
	)?;

	let ignored_files = vec![
		"ignore-me.tmp",
		"nested/ignore-me.tmp",
		"nope-1234",
		"nope-456/bar.txt",
		"evil",
		"nested/foo/evil",
		"nested/folder/snowflake/ice.txt",
		"nested/evil/monkey.txt",
		"build/output.txt",
		"nested/build/output.txt",
		"nested/really/deeply/build/output.txt",
		"bing-bang-bong/something.txt",
		"alpha/beta/foo.txt",
		"alpha/delta/foo.txt",
		"gamma/foo.txt",
		"root-file.txt",
		"nested/absolute/specific-file.txt",
		"unimportant.log",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		"dont-ignore-me.txt",
		"nested/not-evil/monkey.txt",
		"nested/inner/build",
		"nested/alpha/beta/foo.txt",
		"nested/alpha/delta/foo.txt",
		"nested/gamma/foo.txt",
		"nested/really/deeply/foo.txt",
		"nested/file/snowflake",
		"nested/root-file.txt",
		"specific-file.txt",
		"nested/specific-file.txt",
		"not-root/nested/absolute/specific-file.txt",
		"important.log",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}

	// Act
	// Run backup command
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	// Find the backup set
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}

#[test]
fn test_dhbignore_character_classes() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_ignore_brackets")?;
	let destination = create_tmp_folder("backups_ignore_brackets")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
.local/share/[Tt]rash*
report[0-9].txt
[!a]x.dat
"#,
	)?;

	let ignored_files = vec![
		".local/share/Trash/files/deleted.txt",
		".local/share/trash-foo/deleted.txt",
		"report1.txt",
		"nested/report9.txt",
		"bx.dat",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		".local/share/Xrash/kept.txt",
		".local/share/keep.txt",
		"nested/.local/share/Trash/kept.txt",
		"reportA.txt",
		"ax.dat",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}

	// Act
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}

#[test]
fn test_nested_dhbignore_files() -> io::Result<()> {
	// Arrange
	let source = create_tmp_folder("source_nested_ignore")?;
	let destination = create_tmp_folder("backups_nested_ignore")?;

	create_test_file(
		&source,
		".dhbignore",
		r#"
*.root-ignored
*.log
"#,
	)?;
	create_test_file(
		&source,
		"sub/.dhbignore",
		r#"
# applies anywhere within sub/
*.sub-ignored
cache/
# relative to sub/, not the source root
/local-only.txt
deeper/specific.txt
# re-include something the root ignores
!keep.log
"#,
	)?;

	let ignored_files = vec![
		// root patterns still apply in subdirectories
		"a.root-ignored",
		"sub/a.root-ignored",
		"sub/deeper/a.root-ignored",
		"other/a.root-ignored",
		"unimportant.log",
		"sub/unimportant.log",
		// nested patterns apply within their subtree
		"sub/a.sub-ignored",
		"sub/deeper/a.sub-ignored",
		"sub/cache/thing.txt",
		"sub/deeper/cache/thing.txt",
		// anchored nested patterns are relative to their .dhbignore
		"sub/local-only.txt",
		"sub/deeper/specific.txt",
	];
	for path in &ignored_files {
		create_test_file(&source, path, "ignored file")?;
	}

	let kept_files = vec![
		// nested patterns don't apply to the parent or siblings
		"a.sub-ignored",
		"other/a.sub-ignored",
		"cache-not-dir/thing.txt",
		"other/cache/thing.txt",
		// anchored nested patterns don't apply elsewhere
		"local-only.txt",
		"sub/deeper/local-only.txt",
		"other/local-only.txt",
		"deeper/specific.txt",
		"sub/other/deeper/specific.txt",
		// nested negation overrides root pattern within its subtree only
		"sub/keep.log",
		"sub/deeper/keep.log",
	];
	for path in &kept_files {
		create_test_file(&source, path, "kept file")?;
	}
	create_test_file(&source, "keep.log", "ignored at root")?;

	// Act
	disk_hog_backup_cmd()
		.arg("--source")
		.arg(&source)
		.arg("--destination")
		.arg(&destination)
		.assert()
		.success();

	// Assert
	let backup_sets = get_backup_sets(&destination)?;
	let backup_set = backup_sets
		.first()
		.expect("Should have created a backup set");

	assert!(
		!backup_set.path().join("keep.log").exists(),
		"'keep.log' at the root should still be ignored by the root *.log"
	);
	assert!(
		backup_set.path().join("sub/.dhbignore").exists(),
		"the nested .dhbignore itself should be backed up"
	);
	for path in ignored_files {
		assert!(
			!backup_set.path().join(path).exists(),
			"'{}' should be ignored",
			path
		);
	}
	for path in kept_files {
		assert!(
			backup_set.path().join(path).exists(),
			"'{}' should be kept",
			path
		);
	}

	Ok(())
}
