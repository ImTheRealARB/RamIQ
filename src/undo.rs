//! Reversible change journal (`%LOCALAPPDATA%\ramiq\history.json`).
//!
//! Safety design:
//! Every system-modifying action (disabling a classic or Microsoft Store startup app,
//! switching a service or SysMain to Manual, editing pagefile/kernel flags, or capping WSL2)
//! goes through [`journaled`], which writes the exact prior state to disk FIRST and only then
//! makes the change. If the journal cannot be written, the change does not happen: there is
//! never a change without an Undo.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::{pagefile, services, startup, store};

/// One reversible action recorded by `ramiq`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoEntry {
    pub id: u64,
    pub timestamp_utc: String,
    pub description: String,
    pub action: UndoAction,
    pub reverted: bool,
}

/// Exact data required to undo each supported change type.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum UndoAction {
    StartupToggle {
        scope: String,      // "HKCU" or "HKLM"
        subkey: String,     // e.g. "StartupApproved\\Run"
        value_name: String, // registry value name
        previous_bytes: Option<Vec<u8>>,
    },
    UwpStartupToggle {
        subkey: String, // AppModel\SystemAppData\<Pkg>\<Task>
        previous_state: u32,
    },
    ServiceStartType {
        service_name: String,
        previous_start_type: u32,
        was_running: bool,
    },
    PagefileConfig {
        previous_paging_files: Vec<String>,
    },
    MemoryMgmtDword {
        value_name: String,
        previous_value: Option<u32>,
    },
    WslConfig {
        previous_content: Option<String>,
        /// What RamIQ wrote. Undo compares it with the file so a later hand edit is not lost.
        /// Missing in journals from v0.4 and earlier.
        #[serde(default)]
        written_content: Option<String>,
    },
}

impl UndoAction {
    /// Names the setting this action touches, so two changes to the same setting can be told
    /// apart from two unrelated ones.
    fn target(&self) -> String {
        match self {
            UndoAction::StartupToggle { scope, subkey, value_name, .. } => {
                format!("startup|{scope}|{subkey}|{value_name}").to_lowercase()
            }
            UndoAction::UwpStartupToggle { subkey, .. } => format!("store|{subkey}").to_lowercase(),
            UndoAction::ServiceStartType { service_name, .. } => {
                format!("service|{service_name}").to_lowercase()
            }
            UndoAction::PagefileConfig { .. } => "pagefile".to_string(),
            UndoAction::MemoryMgmtDword { value_name, .. } => {
                format!("flag|{value_name}").to_lowercase()
            }
            UndoAction::WslConfig { .. } => "wsl".to_string(),
        }
    }

    /// Puts the recorded state back.
    fn restore(&self) -> Result<(), String> {
        match self {
            UndoAction::StartupToggle { scope, subkey, value_name, previous_bytes } => {
                startup::restore_approved_value(scope, subkey, value_name, previous_bytes.as_deref())
            }
            UndoAction::UwpStartupToggle { subkey, previous_state } => {
                startup::restore_uwp_startup_state(subkey, *previous_state)
            }
            UndoAction::ServiceStartType { service_name, previous_start_type, was_running } => {
                services::restore_service_start_type(service_name, *previous_start_type, *was_running)
            }
            UndoAction::PagefileConfig { previous_paging_files } => {
                pagefile::restore_paging_files_registry(previous_paging_files)
            }
            UndoAction::MemoryMgmtDword { value_name, previous_value } => {
                pagefile::restore_memory_mgmt_dword(value_name, *previous_value)
            }
            UndoAction::WslConfig { previous_content, written_content } => {
                pagefile::restore_wslconfig(previous_content.as_deref(), written_content.as_deref())
            }
        }
    }
}

/// Only one thread may read, change and write the journal at a time.
static JOURNAL: Mutex<()> = Mutex::new(());

fn journal_lock() -> std::sync::MutexGuard<'static, ()> {
    // The lock guards a file, not data in memory, so a panic elsewhere cannot leave it "broken".
    JOURNAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Returns `%LOCALAPPDATA%\ramiq\history.json`, creating the directory if needed.
pub fn history_path() -> Result<PathBuf, String> {
    Ok(store::data_dir()?.join("history.json"))
}

/// Loads all history entries from disk (returns empty Vec if no history exists yet).
pub fn load_history() -> Result<Vec<UndoEntry>, String> {
    load_from(&history_path()?)
}

fn load_from(path: &Path) -> Result<Vec<UndoEntry>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("The undo history at {} is damaged: {e}", path.display()))
}

fn save_to(path: &Path, entries: &[UndoEntry]) -> Result<(), String> {
    let json = serde_json::to_string_pretty(entries)
        .map_err(|e| format!("Failed to serialize undo history: {e}"))?;
    store::write_atomic(path, &json)
}

/// Records the prior state, then runs `change`. Returns the history id and whatever the change
/// returned. A change that fails is taken back out of the journal, because nothing happened.
pub fn journaled<T>(
    description: String,
    action: UndoAction,
    change: impl FnOnce() -> Result<T, String>,
) -> Result<(u64, T), String> {
    journaled_at(&history_path()?, description, action, change)
}

fn journaled_at<T>(
    path: &Path,
    description: String,
    action: UndoAction,
    change: impl FnOnce() -> Result<T, String>,
) -> Result<(u64, T), String> {
    let _guard = journal_lock();
    let mut entries = load_from(path)?;
    let id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
    entries.push(UndoEntry {
        id,
        timestamp_utc: Utc::now().to_rfc3339(),
        description,
        action,
        reverted: false,
    });
    save_to(path, &entries).map_err(|e| format!("Nothing was changed, because the undo history could not be saved. {e}"))?;

    match change() {
        Ok(value) => Ok((id, value)),
        Err(change_err) => {
            entries.pop();
            match save_to(path, &entries) {
                Ok(()) => Err(change_err),
                // Rare double failure: say so, or History would show a change that never was.
                Err(e) => Err(format!("{change_err} (History still lists it as #{id}: {e})")),
            }
        }
    }
}

/// Reverts a single entry by ID, `"last"`, or `"all"` and returns a GUI status message.
pub fn revert(target: &str) -> Result<String, String> {
    revert_at(&history_path()?, target, |action| action.restore())
}

/// The logic behind [`revert`], with the file and the "put it back" step passed in so tests can
/// run it without touching the registry.
fn revert_at(
    path: &Path,
    target: &str,
    restore: impl Fn(&UndoAction) -> Result<(), String>,
) -> Result<String, String> {
    let _guard = journal_lock();
    let mut entries = load_from(path)?;
    // Newest first, so several changes to one setting unwind in the right order.
    let indices: Vec<usize> = match target {
        "last" => match entries.iter().rposition(|e| !e.reverted) {
            Some(pos) => vec![pos],
            None => return Ok("Nothing to undo.".to_string()),
        },
        "all" => (0..entries.len()).rev().filter(|&i| !entries[i].reverted).collect(),
        id_str => {
            let id: u64 = id_str.parse().map_err(|_| format!("Invalid undo target `{id_str}`."))?;
            let pos = entries
                .iter()
                .position(|e| e.id == id)
                .ok_or_else(|| format!("No history entry with ID {id}."))?;
            if entries[pos].reverted {
                return Ok(format!("#{id} was already undone."));
            }
            // Undoing an old change under a newer one would bring back a state that was never
            // meant to coexist with it, so the newer one has to go first.
            let key = entries[pos].action.target();
            if let Some(later) =
                entries[pos + 1..].iter().find(|e| !e.reverted && e.action.target() == key)
            {
                return Err(format!(
                    "The same setting was changed again later (#{}). Undo that one first.",
                    later.id
                ));
            }
            vec![pos]
        }
    };
    if indices.is_empty() {
        return Ok("Nothing to undo.".to_string());
    }

    let mut undone = 0usize;
    let mut last_desc = String::new();
    let mut failures: Vec<String> = Vec::new();
    // Settings whose newest change could not be undone: their older changes must wait as well.
    let mut blocked: HashSet<String> = HashSet::new();

    for idx in indices {
        let key = entries[idx].action.target();
        if blocked.contains(&key) {
            continue;
        }
        match restore(&entries[idx].action) {
            Ok(()) => {
                entries[idx].reverted = true;
                undone += 1;
                last_desc = entries[idx].description.replace('`', "");
                // Saved after every step, so a crash halfway never loses track of what was undone.
                save_to(path, &entries)?;
            }
            Err(e) => {
                failures.push(format!("#{}: {e}", entries[idx].id));
                blocked.insert(key);
            }
        }
    }

    if !failures.is_empty() {
        let done = if undone > 0 { format!("Undid {undone}. ") } else { String::new() };
        return Err(format!("{done}Could not undo {}", failures.join("; ")));
    }
    Ok(if undone == 1 { format!("Undone: {last_desc}") } else { format!("Undid {undone} changes.") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn service(name: &str, previous: u32) -> UndoAction {
        UndoAction::ServiceStartType {
            service_name: name.into(),
            previous_start_type: previous,
            was_running: false,
        }
    }

    fn fresh(name: &str) -> PathBuf {
        let path = store::test_dir(name).join("history.json");
        save_to(&path, &[]).unwrap();
        path
    }

    #[test]
    fn the_journal_is_on_disk_before_the_change_runs() {
        let path = fresh("before");
        let (id, seen) = journaled_at(&path, "Set A".into(), service("A", 2), || {
            Ok(load_from(&path).unwrap().len())
        })
        .unwrap();
        assert_eq!((id, seen), (1, 1), "the entry was already saved while the change ran");
    }

    #[test]
    fn a_failed_change_leaves_no_entry_and_a_damaged_journal_blocks_changes() {
        let path = fresh("failed");
        let res = journaled_at::<()>(&path, "Set A".into(), service("A", 2), || Err("denied".into()));
        assert_eq!(res.unwrap_err(), "denied");
        assert!(load_from(&path).unwrap().is_empty());

        fs::write(&path, "{ not json").unwrap();
        let ran = RefCell::new(false);
        let res = journaled_at(&path, "Set A".into(), service("A", 2), || {
            *ran.borrow_mut() = true;
            Ok(())
        });
        assert!(res.is_err() && !*ran.borrow(), "no journal, no change");
    }

    #[test]
    fn undo_all_keeps_going_and_blocks_older_changes_of_a_failed_setting() {
        let path = fresh("all");
        for (name, prev) in [("A", 2), ("B", 2), ("A", 3)] {
            journaled_at(&path, format!("Set {name}"), service(name, prev), || Ok(())).unwrap();
        }
        let res = revert_at(&path, "all", |a| {
            if a.target() == "service|a" { Err("needs admin".into()) } else { Ok(()) }
        });
        assert!(res.unwrap_err().contains("Undid 1"));
        let state: Vec<bool> = load_from(&path).unwrap().iter().map(|e| e.reverted).collect();
        assert_eq!(state, [false, true, false], "B undone; both changes to A still listed");
    }

    #[test]
    fn an_older_change_cannot_be_undone_under_a_newer_one() {
        let path = fresh("order");
        journaled_at(&path, "Set A".into(), service("A", 2), || Ok(())).unwrap();
        journaled_at(&path, "Set A again".into(), service("a", 3), || Ok(())).unwrap();
        let res = revert_at(&path, "1", |_| Ok(()));
        assert!(res.unwrap_err().contains("#2"));
        revert_at(&path, "2", |_| Ok(())).unwrap();
        revert_at(&path, "1", |_| Ok(())).unwrap();
    }

    #[test]
    fn journals_from_older_versions_still_load() {
        let raw = r#"[{"id":1,"timestamp_utc":"2026-12-07T18:41:07+00:00","description":"x",
            "action":{"kind":"WslConfig","previous_content":null},"reverted":false}]"#;
        let entries: Vec<UndoEntry> = serde_json::from_str(raw).unwrap();
        assert!(matches!(&entries[0].action, UndoAction::WslConfig { written_content: None, .. }));
    }
}
