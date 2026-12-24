//! The app's data folder and safe file writes.
//!
//! Settings and the undo journal are the two files a user would miss, so both are written
//! "atomically": the new text goes to a temporary file first and is then renamed over the old
//! one. A crash or power cut leaves either the whole old file or the whole new file, never half.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// `%LOCALAPPDATA%\ramiq`, created on first use.
pub fn data_dir() -> Result<PathBuf, String> {
    let base = std::env::var("LOCALAPPDATA")
        .map_err(|_| "LOCALAPPDATA environment variable is missing".to_string())?;
    let dir = PathBuf::from(base).join("ramiq");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Replaces `path` with `text` in one step (write beside it, flush to disk, rename over it).
pub fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    // Same folder on purpose: a rename is only one step when both names are on one drive.
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(".tmp");
    let temp = PathBuf::from(temp_name);

    let write = || -> std::io::Result<()> {
        let mut file = File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        // Without this the rename could reach the disk before the contents do.
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    };
    write().map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ramiq-test-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).expect("test folder");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_file() {
        let path = test_dir("store").join("a.json");
        write_atomic(&path, "one").unwrap();
        write_atomic(&path, "two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert!(!path.with_file_name("a.json.tmp").exists());
    }
}
