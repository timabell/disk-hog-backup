//! The window: choose a source and a backup disk, start, watch, stop.
//!
//! [`App`] holds the state and starts runs; the other components only
//! draw what they're given, so they can be rendered to HTML in tests.

use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use disk_hog_backup_core::backup::BackupOptions;
use disk_hog_backup_core::cancel::Cancel;
use futures_util::StreamExt;

use crate::dialog::{self, Picked};
use crate::model::{Model, Phase};
use crate::run::{self, Ended, Progress};

const STYLE: &str = include_str!("style.css");

#[component]
pub fn App() -> Element {
	let mut source = use_signal(String::new);
	let mut destination = use_signal(String::new);
	let mut auto_delete = use_signal(|| false);
	let mut no_size_check = use_signal(|| false);
	let mut full_hash = use_signal(|| false);
	let mut model = use_signal(Model::default);
	let mut cancel = use_signal(Cancel::new);

	let running = model.read().is_running();
	// A relative path would be relative to wherever the app was started from
	let can_start = !running
		&& Path::new(&*source.read()).is_absolute()
		&& Path::new(&*destination.read()).is_absolute();

	let start = move |_| {
		let options = BackupOptions {
			auto_delete: auto_delete(),
			skip_size_check: no_size_check(),
			full_hash: full_hash(),
			..BackupOptions::default()
		};
		let run_cancel = Cancel::new();
		cancel.set(run_cancel.clone());
		model.write().start();
		let (sender, mut updates) = futures_channel::mpsc::unbounded();
		run::start(
			source(),
			destination(),
			options,
			run_cancel,
			move |update| {
				// Only fails if the window has closed
				let _ = sender.unbounded_send(update);
			},
		);
		spawn(async move {
			while let Some(update) = updates.next().await {
				model.write().apply(update);
			}
		});
	};

	let stop = move |_| {
		cancel.read().cancel();
		model.write().stopping();
	};

	let model = model.read();
	rsx! {
		style { {STYLE} }
		main {
			header {
				h1 { "disk-hog-backup" }
				span { class: "version", "v{env!(\"CARGO_PKG_VERSION\")}" }
			}
			section { class: "setup",
				FolderPicker {
					label: "Back up",
					value: source(),
					disabled: running,
					on_change: move |path| source.set(path),
				}
				FolderPicker {
					label: "Onto",
					value: destination(),
					disabled: running,
					on_change: move |path| destination.set(path),
				}
				div { class: "options",
					Toggle {
						label: "Delete old sets to make room",
						checked: auto_delete(),
						disabled: running,
						on_change: move |on| auto_delete.set(on),
					}
					Toggle {
						label: "Skip adding up the source (no percentage or ETA)",
						checked: no_size_check(),
						disabled: running,
						on_change: move |on| no_size_check.set(on),
					}
					Toggle {
						label: "Hash every file, even if size and date match",
						checked: full_hash(),
						disabled: running,
						on_change: move |on| full_hash.set(on),
					}
				}
				div { class: "actions",
					if running {
						button {
							class: "stop",
							disabled: model.phase == Phase::Stopping,
							onclick: stop,
							if model.phase == Phase::Stopping { "Stopping after this file…" } else { "Stop" }
						}
					} else {
						button { class: "start", disabled: !can_start, onclick: start, "Back up" }
					}
				}
			}
			if let Some(progress) = model.progress.clone() {
				ProgressView { progress, running }
			}
			if let Phase::Ended(ended) = &model.phase {
				Outcome { ended: ended.clone() }
			}
			if !model.log.is_empty() {
				Log { lines: model.log.iter().cloned().collect::<Vec<_>>() }
			}
		}
	}
}

/// A folder, typed or chosen with the system's folder dialog
#[component]
pub fn FolderPicker(
	label: &'static str,
	value: String,
	disabled: bool,
	on_change: EventHandler<String>,
) -> Element {
	// The input keeps its own text while typing: setting it back from
	// `value` on every keystroke loses keys typed between renders. A folder
	// chosen from the dialog is put in by remounting it.
	let mut chosen = use_signal(|| 0u32);
	let mut failed = use_signal(|| false);
	let browse = move |_| {
		spawn(async move {
			match dialog::pick_folder().await {
				Picked::Folder(folder) => {
					failed.set(false);
					on_change.call(folder.display().to_string());
					chosen += 1;
				}
				Picked::Cancelled => failed.set(false),
				Picked::Failed => failed.set(true),
			}
		});
	};
	rsx! {
		label { class: "folder",
			span { class: "label", "{label}" }
			input {
				key: "{chosen}",
				r#type: "text",
				initial_value: "{value}",
				placeholder: "/path/to/folder",
				disabled,
				oninput: move |event| on_change.call(event.value()),
			}
			button { disabled, onclick: browse, "Choose…" }
		}
		if failed() {
			DialogFailed {}
		}
	}
}

/// Shown under a folder when its dialog couldn't be opened
#[component]
pub fn DialogFailed() -> Element {
	rsx! {
		p { class: "dialog-failed",
			"Couldn't open the folder chooser, so type the folder's path instead. "
			"On Linux it needs the desktop portal (xdg-desktop-portal) or zenity."
		}
	}
}

#[component]
pub fn Toggle(
	label: &'static str,
	checked: bool,
	disabled: bool,
	on_change: EventHandler<bool>,
) -> Element {
	rsx! {
		label { class: "toggle",
			input {
				r#type: "checkbox",
				checked,
				disabled,
				onchange: move |event| on_change.call(event.checked()),
			}
			"{label}"
		}
	}
}

#[component]
pub fn ProgressView(progress: Progress, running: bool) -> Element {
	let current = progress.current.as_deref().map(Path::display);
	rsx! {
		section { class: "progress",
			match progress.percent() {
				Some(percent) => rsx! {
					progress { max: "100", value: "{percent:.1}" }
				},
				// Size not added up: an indeterminate bar while it runs
				None if running => rsx! { progress {} },
				None => rsx! {},
			}
			p { class: "line", "{progress.line}" }
			if let Some(current) = current {
				p { class: "current", "{current}" }
			}
		}
	}
}

#[component]
pub fn Outcome(ended: Ended) -> Element {
	match ended {
		Ended::Done {
			set_path,
			summary,
			vanished,
			inaccessible,
		} => rsx! {
			section { class: "outcome done",
				h2 { "Backed up to {set_path.display()}" }
				PathList { title: "These vanished while being backed up:", paths: vanished }
				PathList {
					title: "These couldn't be read (permission denied), and weren't backed up:",
					paths: inaccessible,
				}
				details {
					summary { "Summary and design report" }
					pre { {summary.join("\n")} }
				}
			}
		},
		Ended::Cancelled => rsx! {
			section { class: "outcome cancelled",
				h2 { "Stopped" }
				p { "The unfinished set's wip_ folder is left on the backup disk." }
			}
		},
		Ended::Failed(message) => rsx! {
			section { class: "outcome failed",
				h2 { "Backup failed" }
				p { "{message}" }
			}
		},
	}
}

#[component]
fn PathList(title: &'static str, paths: Vec<PathBuf>) -> Element {
	if paths.is_empty() {
		return rsx! {};
	}
	rsx! {
		div { class: "warning",
			p { "{title}" }
			ul {
				for path in paths {
					li { "{path.display()}" }
				}
			}
		}
	}
}

/// The log, newest at the bottom and kept in view
#[component]
pub fn Log(lines: Vec<String>) -> Element {
	rsx! {
		section { class: "log",
			// column-reverse keeps the view scrolled to the end as lines
			// arrive, unless the user has scrolled up
			div { class: "scroll",
				pre { {lines.join("\n")} }
			}
		}
	}
}
