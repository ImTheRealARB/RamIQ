//! Starting RamIQ in the tray when you sign in.
//!
//! Two ways, chosen by where the program is installed:
//! - **Standard rights**: a value under the user's own `Run` key. This is what every normal app
//!   uses, and it shows up in Task Manager like any other.
//! - **Admin rights**: a scheduled task with highest privileges, so there is no UAC prompt at
//!   every sign-in. Only offered when the exe is in Program Files. Anywhere else a program
//!   without admin rights could replace the exe, and Windows would then run that replacement as
//!   admin at the next sign-in. That is a real privilege hole, not a theoretical one.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output};

use crate::{startup, winapi};

const TASK_NAME: &str = "RamIQWatchdog";
const RUN_VALUE: &str = "RamIQ";
/// Stops `schtasks.exe` from flashing a black window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Autostart {
    #[default]
    Off,
    Standard,
    Admin,
    /// A task from an older RamIQ that runs with admin rights from a folder anyone can write to.
    UnsafeAdmin,
}

/// Reads the current state. Takes a moment (it runs `schtasks.exe`), so call it off the UI thread.
pub fn state() -> Autostart {
    if let Ok(out) = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"]) {
        if out.status.success() {
            return classify_task(&String::from_utf8_lossy(&out.stdout));
        }
    }
    if startup::own_run_value_enabled(RUN_VALUE) { Autostart::Standard } else { Autostart::Off }
}

fn classify_task(xml: &str) -> Autostart {
    let tag = |name: &str| -> Option<&str> {
        let (_, rest) = xml.split_once(&format!("<{name}>"))?;
        rest.split_once(&format!("</{name}>")).map(|(value, _)| value.trim())
    };
    if tag("Enabled") == Some("false") {
        return Autostart::Off;
    }
    let highest = tag("RunLevel") == Some("HighestAvailable");
    let command = tag("Command").unwrap_or_default().trim_matches('"');
    match (highest, is_admin_only_folder(Path::new(command))) {
        (false, _) => Autostart::Standard,
        (true, true) => Autostart::Admin,
        (true, false) => Autostart::UnsafeAdmin,
    }
}

/// True when only an administrator can change files at this path.
fn is_admin_only_folder(exe: &Path) -> bool {
    // From the machine registry and not from an environment variable, which a program could fake.
    let Some(program_files) = startup::program_files_dir() else { return false };
    let exe = exe.to_string_lossy().to_lowercase();
    exe.starts_with(&format!("{}\\", program_files.trim_end_matches('\\').to_lowercase()))
}

/// Turns starting with Windows on, in the best way this install allows.
pub fn enable() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Could not find the RamIQ program file: {e}"))?;
    if winapi::is_admin() && is_admin_only_folder(&exe) {
        install_task(&exe)?;
        startup::set_own_run_value(RUN_VALUE, None)?;
        return Ok("RamIQ will start in the tray with admin rights when you sign in.".to_string());
    }
    // An old task would start a second copy, with rights this one should not have.
    remove_task()?;
    startup::set_own_run_value(RUN_VALUE, Some(&format!("\"{}\" --tray", exe.display())))?;
    Ok("RamIQ will start in the tray when you sign in.".to_string())
}

pub fn disable() -> Result<String, String> {
    remove_task()?;
    startup::set_own_run_value(RUN_VALUE, None)?;
    Ok("RamIQ no longer starts when you sign in.".to_string())
}

fn remove_task() -> Result<(), String> {
    if !schtasks(&["/Query", "/TN", TASK_NAME])?.status.success() {
        return Ok(());
    }
    let out = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"])?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!("Windows did not remove the old start task. Click Unlock at the top right and try again. {}", message(&out)))
}

fn install_task(exe: &Path) -> Result<(), String> {
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(domain), Ok(name)) => format!("{domain}\\{name}"),
        _ => return Err("Windows did not say who is signed in".to_string()),
    };
    // The XML sits next to the exe, in Program Files, so nothing without admin rights can change
    // it between writing and reading.
    let file = exe.with_file_name("ramiq-task.xml");
    let xml = task_xml(&exe.to_string_lossy(), &user);
    // schtasks wants UTF-16 with a byte order mark.
    let bytes: Vec<u8> =
        std::iter::once(0xFEFF).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    fs::write(&file, bytes).map_err(|e| format!("Could not write {}: {e}", file.display()))?;
    let result = schtasks(&["/Create", "/F", "/TN", TASK_NAME, "/XML", &file.to_string_lossy()]);
    let cleanup = fs::remove_file(&file);
    let out = result?;
    if !out.status.success() {
        return Err(format!("Windows did not accept the start task. {}", message(&out)));
    }
    cleanup.map_err(|e| format!("The start task works, but {} could not be deleted: {e}", file.display()))
}

/// The task as XML, because the command-line options cannot turn off two defaults that would
/// break RamIQ: "only on AC power" and "stop after 72 hours".
fn task_xml(exe: &str, user: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (esc(exe), esc(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts RamIQ in the tray.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author">
    <UserId>{user}</UserId>
    <LogonType>InteractiveToken</LogonType>
    <RunLevel>HighestAvailable</RunLevel>
  </Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  </Settings>
  <Actions Context="Author"><Exec>
    <Command>{exe}</Command>
    <Arguments>--tray</Arguments>
  </Exec></Actions>
</Task>
"#
    )
}

fn schtasks(args: &[&str]) -> Result<Output, String> {
    // Full path: an admin process must not pick up a "schtasks.exe" lying next to it.
    Command::new(winapi::system_dir()?.join("schtasks.exe"))
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Could not run schtasks.exe: {e}"))
}

fn message(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_only_trusted_in_program_files() {
        let home = task_xml(r"C:\Users\me\AppData\Local\ramiq\bin\ramiq.exe", r"PC\me");
        assert_eq!(classify_task(&home), Autostart::UnsafeAdmin);
        let dir = startup::program_files_dir().expect("Program Files");
        let good = task_xml(&format!(r"{dir}\RamIQ\ramiq.exe"), r"PC\me");
        assert_eq!(classify_task(&good), Autostart::Admin);
        assert_eq!(classify_task(&good.replace("HighestAvailable", "LeastPrivilege")), Autostart::Standard);
        assert!(!is_admin_only_folder(Path::new(r"C:\Program Files Fake\ramiq.exe")));
    }

    #[test]
    fn names_with_special_characters_stay_valid_xml() {
        let xml = task_xml(r"C:\Tom & Co\ramiq.exe", r"PC\a<b");
        assert!(xml.contains("Tom &amp; Co") && xml.contains("a&lt;b"));
    }
}
