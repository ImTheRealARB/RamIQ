<div align="center">

# RamIQ

**A small native Windows app that finds out why your idle RAM is high, tunes virtual memory, and cleans up only when memory is actually low.**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform](https://img.shields.io/badge/platform-Windows-0078D6)
![Built with](https://img.shields.io/badge/built%20with-Rust-B7410E)

[Features](#features) · [Install](#install) · [Usage](#usage) · [Safety](#safety) · [How it works](#how-it-works) · [FAQ](#faq)

</div>


<p align="center">
  <img src="docs/screenshots/ramiq-overview.png" alt="RamIQ overview: available memory, a breakdown bar, a two-minute usage chart and root-cause findings" width="820">
</p>

## Why

Windows PCs often sit at 60 to 80 percent RAM use with nothing open. The cause is usually startup apps, third-party services, driver memory or a cache that looks full. Most "RAM cleaners" hide the problem by squeezing every app's memory, which then faults straight back in. RamIQ shows you where the memory goes, lets you change the real causes, records every change so you can undo it, and keeps a light watchdog in the tray.

## Features

- **Honest Quick Clean.** Merges identical memory pages, writes out modified pages and drops only low-priority standby cache. It does not trim your apps by default. On the author's 16 GB PC, trimming a browser freed 1.65 GB that was back within 2 minutes after 1.2 million page faults. Per-app Trim is still there when you want it.
- **Root-cause audit.** Lists classic and Microsoft Store startup apps (the same toggles Task Manager uses), third-party services that start with Windows, leftover "ghost" services, SysMain (Superfetch), and overlapping VPN or antivirus kernel drivers.
- **Auto-Pilot.** A watchdog that acts only when available RAM drops below your threshold, or when standby cache crowds out free memory (Standby Guard). Three profiles: Gentle, Balanced and 8 GB PCs.
- **Efficiency Mode watchlist.** Puts chosen background apps (Discord, Spotify, browser helpers) into Windows Efficiency Mode, which lowers their CPU and memory priority.
- **Virtual memory tuning.** Page file: let Windows manage it, a capped preset, or a custom size with a 4096 MB floor and a free-space check. Also SysMain, kernel paging flags, a `.wslconfig` memory limit for WSL 2 and Docker, and a memory compression readout.
- **Tray resident.** Closing the window closes it for real, so the tray costs almost nothing. The author measured about 0.16% of one CPU core and 2 MB of RAM.
- **Undo for every change.** Each change to startup apps, services, SysMain, page file, kernel flags and `.wslconfig` is journaled with its previous state. Undo one, the last, or all.
- **Native and small.** Rust with `egui` and direct Win32 calls. No Electron, no runtime to install. Dark and light themes.

## Install

There are no prebuilt releases yet, so you build from source.

Prerequisites:

- Windows 11 (developed and tested there; not tested on Windows 10)
- [Rust](https://rustup.rs/) stable with the MSVC toolchain (built with 1.100)
- Visual Studio Build Tools with the "Desktop development with C++" workload

```powershell
git clone https://github.com/ImTheRealARB/RamIQ.git
cd RamIQ
cargo build --release
```

Run it directly:

```powershell
.\target\release\ramiq.exe
```

Or install it for your user account with `install.ps1`:

```powershell
powershell -ExecutionPolicy Bypass -File .\install.ps1
```

`install.ps1` needs no administrator rights. It does four things:

1. Looks for `ramiq.exe` next to the script, then in `target\release\`. It stops with an error if neither exists.
2. Stops any running `ramiq` process. If that process is elevated, it asks you to quit it from the tray icon (or rerun the script as administrator) and exits.
3. Copies the exe to `%LOCALAPPDATA%\ramiq\bin\ramiq.exe` and creates a `RamIQ` shortcut in your Start Menu.
4. Launches RamIQ.

`-ExecutionPolicy Bypass` applies to that one command only.

## Usage

The sidebar has six pages.

| Page | What you do there |
| --- | --- |
| Overview | See available memory, a composition bar (In use, Compressed, Modified, Standby, Free), findings, and the apps using the most memory. Run Quick Clean, Trim an app, or put it in Efficiency Mode. |
| Startup apps | Turn classic and Microsoft Store startup apps on or off. |
| Services | Set third-party services to Manual. Windows, Defender and third-party antivirus services are protected. |
| Auto-Pilot | Pick a profile or set your own thresholds, enable Standby Guard, edit the Efficiency Mode watchlist, start at sign-in. |
| Tuning | Page file, SysMain, kernel paging flags, clear caches, `.wslconfig` limit, third-party drivers. |
| History | Undo any change, undo the last one, or undo all. |

Keyboard shortcuts:

| Keys | Action |
| --- | --- |
| `F5` or `Ctrl+R` | Rescan |
| `Ctrl+Shift+C` | Quick Clean |
| `Ctrl+T` | Toggle dark and light theme |
| `Ctrl+B` | Collapse or expand the sidebar |
| `Ctrl+1` to `Ctrl+6` | Switch page |

Auto-Pilot defaults (stored in `%LOCALAPPDATA%\ramiq\config.json`):

| Setting | Default | What it does |
| --- | --- | --- |
| Free RAM threshold | 2.5 GB | Auto-Pilot acts when available RAM falls below this. |
| Check interval | 30 s | How often the watchdog evaluates. |
| Cooldown | 120 s | Minimum time between automatic cleans. |
| Trim background apps | off | Opt-in, because trimmed memory faults back in. |
| Standby Guard | off | Clears standby cache when it is at least 2048 MB and free memory is under 1024 MB. |

The tray menu offers Open RamIQ, Quick Clean, Toggle Auto-Pilot and Quit RamIQ. Launching `ramiq.exe` a second time wakes the running instance instead of starting another. `ramiq.exe --tray` starts hidden in the tray.

## Safety

RamIQ changes Windows settings, so read this first.

**What it changes**

- **Startup apps:** the Task Manager "enabled or disabled" flags (`StartupApproved` in the registry, and the Store app startup state under your user). It never deletes `Run` entries.
- **Services:** the start type of third-party services and SysMain, set to Manual and never Disabled.
- **Page file:** the `PagingFiles` value under `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management`. It refuses a maximum below 4096 MB or an initial size below 1024 MB, and checks the drive has the space plus 2 GB free. Takes effect after a restart.
- **Kernel paging flags:** it only offers to reset `DisablePagingExecutive` and `ClearPageFileAtShutdown` to 0, their defaults. Takes effect after a restart.
- **`.wslconfig`:** sets `memory=` and `autoMemoryReclaim=gradual` under `[wsl2]` in `.wslconfig` in your user profile folder and keeps your other settings.
- **Startup task:** "start at sign-in" registers a scheduled task named `RamIQWatchdog` that runs `ramiq.exe --tray`.
- **Memory cleaning** (Quick Clean, Clear caches, Trim, Standby Guard) changes nothing on disk. Windows refills the caches as you work. These actions are not in the undo history.

**Does it need admin?** No. RamIQ starts as a normal user and can scan, audit and change per-user startup apps. Anything system-wide needs administrator rights: machine-wide startup entries, services, page file, kernel flags, and the kernel stages of Quick Clean and Standby Guard. The "Unlock Full Control" button in the sidebar relaunches RamIQ through the standard Windows UAC prompt. If a step lacks rights, RamIQ shows an error instead of guessing.

**How to undo**

- Use the History page: Undo on a single entry, Undo last, or Undo all. The journal is `%LOCALAPPDATA%\ramiq\history.json`. Undoing page file or kernel flag changes needs admin and a restart.
- Remove start at sign-in: switch it off on the Auto-Pilot page, or run `schtasks /Delete /TN RamIQWatchdog /F`.
- Efficiency Mode is not in the journal. Toggle it off on the same Overview row, or restart the affected app.
- Remove RamIQ: undo your changes first, then delete `%LOCALAPPDATA%\ramiq` and the Start Menu shortcut.

This software is provided as is, under the MIT license. Create a restore point before changing the page file.

## How it works

```mermaid
flowchart LR
    Main["main.rs"] --> Tray["Tray thread"]
    Main --> Watch["Watchdog thread"]
    Main --> UI["egui window"]
    Tray -->|"Quick Clean"| Trim["trim.rs"]
    Watch -->|"low RAM or standby crowding"| Trim
    UI -->|"user actions"| Changes["startup, services, pagefile"]
    Changes --> Undo["history.json"]
    Trim --> Win["Win32 and NTDLL"]
    Changes --> Win
```

The tray and the watchdog run for as long as RamIQ runs. The window exists only while it is open, so the tray footprint stays small. The watchdog reads memory counters every 5 seconds and evaluates your thresholds at the check interval. Every system change goes through `undo.rs`, which stores the exact previous state. All `unsafe` Win32 code is isolated in `src/winapi/`.

## Project structure

```
src/
  main.rs        entry point, single-instance, window lifecycle
  tray.rs        tray icon and menu on its own message-loop thread
  watch.rs       watchdog, Standby Guard, sign-in scheduled task
  trim.rs        cleaning stages, per-app trim, Efficiency Mode
  memory.rs      live memory stats and per-app aggregation
  startup.rs     classic and Microsoft Store startup apps
  services.rs    services, SysMain, kernel drivers
  pagefile.rs    page file, kernel flags, .wslconfig
  audit.rs       root-cause findings
  undo.rs        reversible change journal
  config.rs      saved settings
  winapi/        unsafe Win32, NTDLL and PDH wrappers
  ui/            egui theme, widgets, window shell, six views
install.ps1      per-user installer
```

## Limitations

- Windows only, built and tested on Windows 11.
- No prebuilt release or signed binary yet. Build from source.
- Quick Clean, Standby Guard and page file changes need administrator rights.
## FAQ

**Will it make my PC faster?** Not by itself. Cleaning gives back RAM that Windows refills as you work. The lasting gains come from the audit: fewer startup apps and services, and a sensible page file.

**Why does Quick Clean not shrink my apps?** Shrunk apps page their memory back in on the next click, which makes them slower. Use per-app Trim if you really want it.

**Is it safe to leave in the tray?** Yes. The watchdog does nothing while available RAM is above your threshold.

**Should I disable the page file?** No. Leave it on. RamIQ refuses caps below 4096 MB for that reason.

**Where does it store data?** In `%LOCALAPPDATA%\ramiq\`: `config.json`, `history.json`, `watch.log` and the installed exe.

## Contributing

Issues and pull requests are welcome. Run `cargo test` before opening a PR; it covers unit tests and a headless render of every page in both themes. Keep `unsafe` code inside `src/winapi/`.

## License

MIT. See [LICENSE](LICENSE).
