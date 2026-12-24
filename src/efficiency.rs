//! Efficiency mode: Windows runs an app on its slower, cooler cores and takes its memory first.
//!
//! RamIQ remembers every process it changed and what that process had before, so leaving
//! Efficiency mode puts back exactly that. Apps kept there by Auto-Pilot get their normal speed
//! back the moment you switch to them, when they leave the list, and when RamIQ quits.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use crate::apps::{self, Paths};
use crate::winapi::{self, KernelProcessMem, PriorQos};

/// Process id plus start time. Windows reuses ids, so the id alone could name a stranger later.
type ProcessId = (u32, i64);

struct Held {
    /// Lowercase program name.
    key: String,
    prior: PriorQos,
    /// Put there by the Auto-Pilot list and not by a click on the app itself.
    auto: bool,
}

static HELD: Mutex<Option<HashMap<ProcessId, Held>>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<HashMap<ProcessId, Held>>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Turns Efficiency mode on or off for every process of one program.
pub fn set_app(name: &str, title: &str, on: bool) -> Result<String, String> {
    let key = name.to_lowercase();
    let procs: Vec<KernelProcessMem> = winapi::query_all_processes()?
        .into_iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .collect();
    let Some(first) = procs.first() else {
        return Err(format!("{title} is no longer running."));
    };
    if Paths::new().off_limits(name, first.pid) {
        return Err(format!("{title} is part of Windows or a security tool, so RamIQ leaves it alone."));
    }

    let mut guard = held();
    let map = guard.get_or_insert_with(HashMap::new);
    let mut changed = 0;
    let mut problem = String::new();
    for p in &procs {
        let id = (p.pid, p.created);
        let result = if on {
            winapi::enter_efficiency_mode(p.pid).map(|prior| {
                // Already held: keep the older record, it knows the real original.
                map.entry(id).or_insert(Held { key: key.clone(), prior, auto: false });
            })
        } else {
            let prior = map.get(&id).map_or(PriorQos::WINDOWS_DEFAULT, |h| h.prior);
            winapi::leave_efficiency_mode(p.pid, prior).map(|()| {
                map.remove(&id);
            })
        };
        match result {
            Ok(()) => changed += 1,
            Err(e) => problem = e,
        }
    }
    if changed == 0 {
        return Err(format!("{title}: {problem}. Try Unlock at the top right."));
    }
    let part = if changed < procs.len() {
        format!(" ({changed} of {} processes; Windows protects the rest)", procs.len())
    } else {
        String::new()
    };
    Ok(if on {
        format!("{title} is in Efficiency mode until it restarts{part}.")
    } else {
        format!("{title} runs at normal speed again{part}.")
    })
}

/// What one check of the Auto-Pilot list decided.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    enter: Vec<ProcessId>,
    leave: Vec<ProcessId>,
    forget: Vec<ProcessId>,
}

/// Decides without touching anything, so the rules can be tested.
fn plan(
    procs: &[KernelProcessMem],
    targets: &[String],
    foreground: Option<&str>,
    held: &HashMap<ProcessId, Held>,
) -> Plan {
    let mut plan = Plan::default();
    let wanted = |key: &str| Some(key) != foreground && targets.iter().any(|t| matches_target(key, t));
    for p in procs {
        let id = (p.pid, p.created);
        if !held.contains_key(&id) && wanted(&p.name.to_lowercase()) {
            plan.enter.push(id);
        }
    }
    for (id, h) in held {
        if !procs.iter().any(|p| (p.pid, p.created) == *id) {
            plan.forget.push(*id);
        } else if h.auto && !wanted(&h.key) {
            plan.leave.push(*id);
        }
    }
    plan
}

/// True when a list entry means this program. People write "Teams", the program is `ms-teams.exe`.
pub fn matches_target(key: &str, target: &str) -> bool {
    let target = target.trim().to_lowercase();
    let target = target.strip_suffix(".exe").unwrap_or(&target);
    let stem = key.strip_suffix(".exe").unwrap_or(key);
    !target.is_empty() && (stem == target || stem.strip_prefix("ms-") == Some(target))
}

/// Brings running programs in line with the Auto-Pilot list. An empty list releases everything
/// Auto-Pilot holds.
pub fn sync_list(targets: &[String]) -> Result<(), String> {
    let mut guard = held();
    let map = guard.get_or_insert_with(HashMap::new);
    if targets.is_empty() && !map.values().any(|h| h.auto) {
        return Ok(());
    }
    let procs = winapi::query_all_processes()?;
    let foreground = winapi::foreground_process_id()
        .and_then(|pid| procs.iter().find(|p| p.pid == pid))
        .map(|p| p.name.to_lowercase());
    let plan = plan(&procs, targets, foreground.as_deref(), map);

    for id in &plan.forget {
        map.remove(id);
    }
    release(map, &plan.leave);
    let paths = Paths::new();
    for id in plan.enter {
        let Some(p) = procs.iter().find(|p| (p.pid, p.created) == id) else { continue };
        // Something else already put it there (Windows, the app itself): not ours to manage.
        if paths.off_limits(&p.name, p.pid) || winapi::is_process_efficiency_mode(p.pid) {
            continue;
        }
        // Processes come and go between the list and this call, so one refusal is not news.
        if let Ok(prior) = winapi::enter_efficiency_mode(p.pid) {
            map.insert(id, Held { key: p.name.to_lowercase(), prior, auto: true });
        }
    }
    Ok(())
}

/// Called every few seconds: if you just switched to an app that Auto-Pilot slowed down, give it
/// its speed back now instead of at the next full check.
pub fn release_foreground() {
    let mut guard = held();
    let Some(map) = guard.as_mut().filter(|m| m.values().any(|h| h.auto)) else { return };
    let Some(pid) = winapi::foreground_process_id() else { return };
    let Some(key) = map.iter().find(|(id, h)| id.0 == pid && h.auto).map(|(_, h)| h.key.clone()) else {
        return;
    };
    let ids: Vec<ProcessId> =
        map.iter().filter(|(_, h)| h.auto && h.key == key).map(|(id, _)| *id).collect();
    release(map, &ids);
}

/// Gives back everything Auto-Pilot holds. Called when RamIQ quits, because nobody would be left
/// to do it later.
pub fn release_all() {
    let mut guard = held();
    if let Some(map) = guard.as_mut() {
        let ids: Vec<ProcessId> = map.iter().filter(|(_, h)| h.auto).map(|(id, _)| *id).collect();
        release(map, &ids);
    }
}

fn release(map: &mut HashMap<ProcessId, Held>, ids: &[ProcessId]) {
    for id in ids {
        if let Some(h) = map.remove(id) {
            // Fails only when the process has just ended, and then there is nothing to restore.
            let _ = winapi::leave_efficiency_mode(id.0, h.prior);
        }
    }
}

/// Whether a program runs in Efficiency mode: at least half of its processes do.
pub fn is_on(pids: &[u32]) -> bool {
    let on = pids.iter().filter(|&&pid| winapi::is_process_efficiency_mode(pid)).count();
    on > 0 && on * 2 >= pids.len()
}

/// Names on the list that RamIQ will never act on, to be shown next to it.
pub fn refused_targets(targets: &[String]) -> Vec<String> {
    targets.iter().filter(|t| apps::is_protected_name(t)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(name: &str, pid: u32) -> KernelProcessMem {
        KernelProcessMem {
            pid,
            name: name.into(),
            working_set_bytes: 0,
            private_working_set_bytes: 0,
            private_bytes: 0,
            created: 7,
        }
    }

    fn held_auto(key: &str) -> Held {
        Held { key: key.into(), prior: PriorQos::WINDOWS_DEFAULT, auto: true }
    }

    #[test]
    fn list_entries_match_the_way_people_write_them() {
        assert!(matches_target("discord.exe", "Discord"));
        assert!(matches_target("ms-teams.exe", "Teams"));
        assert!(matches_target("spotify.exe", " spotify.exe "));
        assert!(!matches_target("discordptb.exe", "Discord"));
        assert!(!matches_target("a.exe", ""));
    }

    #[test]
    fn an_app_enters_when_listed_and_leaves_when_you_use_it_or_unlist_it() {
        let procs = [proc("Discord.exe", 1), proc("Spotify.exe", 2)];
        let list = vec!["Discord".to_string()];
        let none = HashMap::new();
        assert_eq!(plan(&procs, &list, None, &none).enter, [(1, 7)]);
        assert!(plan(&procs, &list, Some("discord.exe"), &none).enter.is_empty(), "in front: left alone");

        let held = HashMap::from([((1, 7), held_auto("discord.exe"))]);
        assert_eq!(plan(&procs, &list, Some("discord.exe"), &held).leave, [(1, 7)]);
        assert_eq!(plan(&procs, &[], None, &held).leave, [(1, 7)]);
        assert_eq!(plan(&procs, &list, None, &held), Plan::default(), "nothing to do");
    }

    #[test]
    fn a_reused_process_id_is_a_different_process() {
        let mut reborn = proc("Other.exe", 1);
        reborn.created = 99;
        let held = HashMap::from([((1, 7), held_auto("discord.exe"))]);
        let p = plan(&[reborn], &["Discord".to_string()], None, &held);
        assert_eq!((p.leave.len(), p.forget), (0, vec![(1, 7)]), "never touch the newcomer");
    }

    #[test]
    fn a_click_on_the_app_outlasts_the_list() {
        let procs = [proc("Discord.exe", 1)];
        let mut manual = held_auto("discord.exe");
        manual.auto = false;
        assert!(plan(&procs, &[], None, &HashMap::from([((1, 7), manual)])).leave.is_empty());
    }
}
