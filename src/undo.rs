//! Reversible change journal (`%LOCALAPPDATA%\ramiq\history.json`).
//!
//! Safety design:
//! Every system-modifying action (disabling a classic or Microsoft Store startup app,
//! switching a service or SysMain to Manual, editing pagefile/kernel flags, or capping WSL2)
//! is recorded here with its exact prior state so clicking **Undo** restores it cleanly.

use std::fs;
use std::path::PathBuf;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::{pagefile, services, startup};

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
    },
}

/// Returns `%LOCALAPPDATA%\ramiq\history.json`, creating the directory if needed.
pub fn history_path() -> Result<PathBuf, String> {
    let base = std::env::var("LOCALAPPDATA")
        .map_err(|_| "LOCALAPPDATA environment variable is missing".to_string())?;
    let dir = PathBuf::from(base).join("ramiq");
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    Ok(dir.join("history.json"))
}

/// Loads all history entries from disk (returns empty Vec if no history exists yet).
pub fn load_history() -> Result<Vec<UndoEntry>, String> {
    let path = history_path()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("Corrupted undo history at {}: {e}", path.display()))
}

/// Saves the full history list.
fn save_history(entries: &[UndoEntry]) -> Result<(), String> {
    let path = history_path()?;
    let json = serde_json::to_string_pretty(entries)
        .map_err(|e| format!("Failed to serialize undo history: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Appends a new reversible entry and returns its assigned numeric ID.
pub fn record(description: String, action: UndoAction) -> Result<u64, String> {
    let mut entries = load_history()?;
    let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
    entries.push(UndoEntry {
        id: next_id,
        timestamp_utc: Utc::now().to_rfc3339(),
        description,
        action,
        reverted: false,
    });
    save_history(&entries)?;
    Ok(next_id)
}

/// Reverts a single entry by ID, `"last"`, or `"all"` and returns a GUI status message.
/// Saves progress even if a multi-item revert hits a permission error partway through.
pub fn revert(target: &str) -> Result<String, String> {
    let mut entries = load_history()?;
    let indices: Vec<usize> = match target {
        "last" => {
            if let Some(pos) = entries.iter().rposition(|e| !e.reverted) {
                vec![pos]
            } else {
                return Ok(
                    "Nothing to undo: all recorded changes have already been reverted.".to_string(),
                );
            }
        }
        "all" => entries
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, e)| !e.reverted)
            .map(|(i, _)| i)
            .collect(),
        id_str => {
            let id: u64 = id_str
                .parse()
                .map_err(|_| format!("Invalid undo target `{id_str}`."))?;
            let pos = entries
                .iter()
                .position(|e| e.id == id)
                .ok_or_else(|| format!("No history entry with ID {id}."))?;
            if entries[pos].reverted {
                return Ok(format!("Entry #{id} was already reverted."));
            }
            vec![pos]
        }
    };

    if indices.is_empty() {
        return Ok("Nothing to undo.".to_string());
    }

    let mut reverted_count = 0usize;
    let mut last_desc = String::new();
    let mut failure: Option<String> = None;

    for idx in indices {
        let entry = &entries[idx];
        let step_res = match &entry.action {
            UndoAction::StartupToggle {
                scope,
                subkey,
                value_name,
                previous_bytes,
            } => {
                startup::restore_approved_value(scope, subkey, value_name, previous_bytes.as_deref())
            }
            UndoAction::UwpStartupToggle {
                subkey,
                previous_state,
            } => startup::restore_uwp_startup_state(subkey, *previous_state),
            UndoAction::ServiceStartType {
                service_name,
                previous_start_type,
                was_running,
            } => services::restore_service_start_type(
                service_name,
                *previous_start_type,
                *was_running,
            ),
            UndoAction::PagefileConfig {
                previous_paging_files,
            } => pagefile::restore_paging_files_registry(previous_paging_files),
            UndoAction::MemoryMgmtDword {
                value_name,
                previous_value,
            } => pagefile::restore_memory_mgmt_dword(value_name, *previous_value),
            UndoAction::WslConfig { previous_content } => {
                pagefile::restore_wslconfig(previous_content.as_deref())
            }
        };

        match step_res {
            Ok(()) => {
                last_desc = entry.description.clone();
                entries[idx].reverted = true;
                reverted_count += 1;
            }
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }

    // Persist whatever entries were already reverted so history never goes out of sync
    if reverted_count > 0 {
        save_history(&entries)?;
    }

    if let Some(err) = failure {
        if reverted_count > 0 {
            return Err(format!(
                "Reverted {reverted_count} item(s), then stopped: {err}"
            ));
        }
        return Err(err);
    }

    if reverted_count == 1 {
        Ok(format!("Reverted: {last_desc}"))
    } else {
        Ok(format!("Reverted {reverted_count} changes cleanly."))
    }
}
