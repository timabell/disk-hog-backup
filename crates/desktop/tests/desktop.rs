//! Backing up through the desktop frontend, without a window: updates are
//! applied to the window's model as the app does, and its components are
//! rendered to HTML.

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use dioxus::prelude::*;
use disk_hog_backup_core::backup::BackupOptions;
use disk_hog_backup_core::cancel::Cancel;
use disk_hog_backup_desktop::model::{Model, Phase};
use disk_hog_backup_desktop::run::{self, Ended, Progress, Update};
use disk_hog_backup_desktop::ui::{Outcome, ProgressView};
use tempfile::TempDir;

/// Run a backup as the window would, returning the model once it ends
fn back_up(source: &Path, destination: &Path, cancel: Cancel) -> Model {
	let (sender, updates) = mpsc::channel();
	let mut model = Model::default();
	model.start();
	run::start(
		source.display().to_string(),
		destination.display().to_string(),
		BackupOptions::default(),
		cancel,
		move |update| {
			let _ = sender.send(update);
		},
	);
	loop {
		let update = updates
			.recv_timeout(Duration::from_secs(30))
			.expect("the run should end with Update::Ended");
		let ended = matches!(update, Update::Ended(_));
		model.apply(update);
		if ended {
			assert!(updates.recv().is_err(), "nothing after Update::Ended");
			return model;
		}
	}
}

fn source_with_files() -> TempDir {
	let source = TempDir::new().unwrap();
	fs::write(source.path().join("a.txt"), "first").unwrap();
	fs::create_dir(source.path().join("sub")).unwrap();
	fs::write(source.path().join("sub/b.txt"), "second").unwrap();
	source
}

fn sets_in(destination: &Path) -> Vec<String> {
	let mut names: Vec<String> = fs::read_dir(destination)
		.unwrap()
		.map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
		.filter(|name| name.starts_with("dhb-set-") || name.starts_with("wip_"))
		.filter(|name| !name.contains('.'))
		.collect();
	names.sort();
	names
}

#[test]
fn backs_up_and_shows_the_log_progress_and_where_it_went() {
	let source = source_with_files();
	let destination = TempDir::new().unwrap();

	let model = back_up(source.path(), destination.path(), Cancel::new());

	let Phase::Ended(Ended::Done {
		set_path, summary, ..
	}) = &model.phase
	else {
		panic!("expected Done, got {:?}", model.phase);
	};
	assert!(set_path.join("sub/b.txt").is_file());
	assert_eq!(sets_in(destination.path()).len(), 1);
	assert!(!summary.is_empty());

	let log: Vec<&str> = model.log.iter().map(String::as_str).collect();
	assert!(
		log.iter().any(|l| l.starts_with("backing up folder")),
		"{log:#?}"
	);
	assert!(log.iter().any(|l| l.contains("a.txt")), "{log:#?}");
	assert!(log.iter().any(|l| l.contains("b.txt")), "{log:#?}");

	let progress = model.progress.as_ref().expect("progress shown");
	assert_eq!(progress.total, 11);
	assert_eq!(progress.processed, 11);
	assert_eq!(progress.percent(), Some(100.0));

	let html = dioxus_ssr::render_element(rsx! {
		Outcome { ended: Ended::Done { set_path: set_path.clone(), summary: summary.clone(), vanished: vec![], inaccessible: vec![] } }
	});
	assert!(
		html.contains(&format!("Backed up to {}", set_path.display())),
		"{html}"
	);
}

#[test]
fn stopping_leaves_the_wip_set() {
	let source = source_with_files();
	let destination = TempDir::new().unwrap();
	let cancel = Cancel::new();
	// Stopped before the first file, so the run can't finish first
	cancel.cancel();

	let model = back_up(source.path(), destination.path(), cancel);

	assert_eq!(model.phase, Phase::Ended(Ended::Cancelled));
	let sets = sets_in(destination.path());
	assert_eq!(sets.len(), 1, "{sets:?}");
	assert!(sets[0].starts_with("wip_"), "{sets:?}");
}

#[test]
fn a_failed_run_says_why() {
	let source = source_with_files();
	let destination = TempDir::new().unwrap();
	fs::create_dir(destination.path().join("dhb-set-not-a-date")).unwrap();

	let model = back_up(source.path(), destination.path(), Cancel::new());

	let Phase::Ended(Ended::Failed(message)) = &model.phase else {
		panic!("expected Failed, got {:?}", model.phase);
	};
	assert!(message.contains("dhb-set-not-a-date"), "{message}");

	let html = dioxus_ssr::render_element(rsx! {
		Outcome { ended: Ended::Failed(message.clone()) }
	});
	assert!(html.contains("Backup failed"), "{html}");
	assert!(html.contains("dhb-set-not-a-date"), "{html}");
}

#[test]
fn progress_bar_is_indeterminate_while_running_without_a_size_check() {
	let measured = Progress {
		processed: 250,
		total: 1000,
		line: "Progress: 25%".to_string(),
		current: Some("photos/cat.jpg".into()),
	};
	let html =
		dioxus_ssr::render_element(rsx! { ProgressView { progress: measured, running: true } });
	assert!(html.contains(r#"value="25.0""#), "{html}");
	assert!(html.contains("Progress: 25%"), "{html}");
	assert!(html.contains("photos/cat.jpg"), "{html}");

	let unmeasured = Progress {
		processed: 250,
		total: 0,
		..Progress::default()
	};
	let html = dioxus_ssr::render_element(
		rsx! { ProgressView { progress: unmeasured.clone(), running: true } },
	);
	assert!(html.contains("<progress"), "{html}");
	assert!(!html.contains("value="), "{html}");

	// Nothing left to wait for once it's over
	let html =
		dioxus_ssr::render_element(rsx! { ProgressView { progress: unmeasured, running: false } });
	assert!(!html.contains("<progress"), "{html}");
}
