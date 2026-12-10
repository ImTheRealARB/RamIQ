<h1 align="center">RamIQ</h1>

<p align="center">
  A small native Windows app that finds out why your idle RAM is high, fixes the causes, and cleans up only when memory is actually low.
</p>

<p align="center">
  <a href="https://github.com/ImTheRealARB/RamIQ/actions/workflows/ci.yml"><img src="https://github.com/ImTheRealARB/RamIQ/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2011-0078D6" alt="Windows 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-B7410E?logo=rust" alt="Built with Rust">
</p>

<p align="center">
  <img src="docs/screenshots/ramiq-overview.png" alt="RamIQ overview: available memory, a breakdown bar, a two-minute usage chart and root-cause findings" width="820">
</p>

Most "RAM cleaners" squeeze every app's memory, which faults straight back in. RamIQ shows where the memory goes (startup apps, third-party services, ghost services, overlapping drivers, a bloated cache), lets you change the real causes with one-click undo, and keeps a watchdog in the tray that acts only below your threshold. It is Rust with `egui` and direct Win32 calls: no Electron, about 2 MB of RAM in the tray.

## Installation

Download `ramiq-<version>-windows-x64.zip` from the [releases page](https://github.com/ImTheRealARB/RamIQ/releases/latest), unzip it, then install for your user (no admin needed):

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

This copies `ramiq.exe` to `%LOCALAPPDATA%\ramiq\bin`, adds a Start Menu shortcut and launches it. You can also just run `ramiq.exe` from the folder.

<details>
<summary><b>Build from source</b></summary>

Needs [Rust](https://rustup.rs) stable (MSVC) and Visual Studio Build Tools with "Desktop development with C++".

```powershell
git clone https://github.com/ImTheRealARB/RamIQ.git
cd RamIQ
cargo build --release
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

</details>

> [!NOTE]
> Windows only. RamIQ is built on Windows memory-management APIs (standby lists, page file, services, Efficiency Mode) that have no macOS or Linux equivalent.

## Usage

| Page | What you do there |
|---|---|
| **Overview** | Live memory breakdown, findings, top apps. Quick Clean, per-app Trim, Efficiency Mode. |
| **Startup apps** | Toggle classic and Microsoft Store startup apps (the same flags Task Manager uses). |
| **Services** | Set third-party services to Manual. Windows and antivirus services are protected. |
| **Auto-Pilot** | Watchdog thresholds, Standby Guard, Efficiency Mode watchlist, start at sign-in. |
| **Tuning** | Page file, SysMain, kernel paging flags, `.wslconfig` limit, third-party drivers. |
| **History** | Undo any change, the last one, or all of them. |

`F5` rescans, `Ctrl+Shift+C` runs Quick Clean, `Ctrl+1` to `Ctrl+6` switch pages. `ramiq.exe --tray` starts hidden in the tray. Scanning needs no admin rights; system-wide changes (services, page file, kernel flags, deep cleaning) do.

<details>
<summary><b>What RamIQ changes, and how to undo it</b></summary>

- **Startup apps:** the Task Manager enabled/disabled flags (`StartupApproved`). `Run` entries are never deleted.
- **Services:** start type of third-party services and SysMain, set to Manual, never Disabled.
- **Page file:** `PagingFiles` under `HKLM\...\Memory Management`. Refuses a maximum below 4096 MB and checks free space. Needs a restart.
- **Kernel paging flags:** only resets `DisablePagingExecutive` and `ClearPageFileAtShutdown` to their defaults. Needs a restart.
- **`.wslconfig`:** sets `memory=` and `autoMemoryReclaim=gradual`, keeping your other settings.
- **Start at sign-in:** a scheduled task named `RamIQWatchdog`.
- **Memory cleaning** changes nothing on disk and is not journaled.

Every persistent change is journaled in `%LOCALAPPDATA%\ramiq\history.json` with its previous state; undo it from the History page. To uninstall, undo your changes, then delete `%LOCALAPPDATA%\ramiq` and the Start Menu shortcut. Create a restore point before changing the page file.

</details>

## Contributing

Issues and pull requests are welcome. Run `cargo test` before opening a PR (it includes a headless render of every page in both themes), and keep `unsafe` code inside `src/winapi/`.

## License

[MIT](LICENSE)
