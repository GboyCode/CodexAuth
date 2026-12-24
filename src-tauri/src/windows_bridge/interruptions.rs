//! Windows task discovery. Only the live desktop can confirm a failure.
//! The read-only index finds background threads beyond the sidebar page;
//! never read prompts, commands, error bodies or message text from SQLite.
use super::*;
use rusqlite::OptionalExtension;
use std::{collections::HashMap, path::Path};

fn entries(list: &V) -> impl Iterator<Item = &V> {
    ["threads", "pinnedThreads"]
        .into_iter()
        .flat_map(|k| list[k].as_array().into_iter().flatten())
        .filter(|t| local(t))
}

pub(super) fn listed(list: &V, id: &str) -> bool {
    entries(list).any(|t| t["id"] == id)
}

const ROOTS: &str = "SELECT id FROM threads WHERE archived=0 AND source='vscode'
    AND originator='Codex Desktop' AND updated_at>=?1";

pub(super) fn desktop_thread(home: &Path, id: &str, cutoff: i64) -> Result<bool> {
    let db = data::readonly(&data::database(home, "state")?)?;
    Ok(db.query_row(
        &format!("SELECT EXISTS({ROOTS} AND id=?2)"),
        rusqlite::params![cutoff / 1000, id],
        |row| row.get(0),
    )?)
}

struct IndexEntry {
    failed: bool,
    completed: i64,
}

// Consult only the final turn of each recently changed desktop root. An old
// failure followed by a completed, stopped or running turn is never replayed.
fn index(home: &Path, cutoff: i64) -> Result<HashMap<String, IndexEntry>> {
    let state = data::readonly(&data::database(home, "state")?)?;
    let history = data::readonly(&data::database(home, "thread_history")?)?;
    let mut roots = state.prepare(ROOTS)?;
    let mut latest = history.prepare(
        "SELECT status,completed_at FROM thread_turns WHERE thread_id=?1
         ORDER BY rollout_ordinal DESC LIMIT 1",
    )?;
    let mut entries = HashMap::new();
    for row in roots.query_map([cutoff / 1000], |row| row.get::<_, String>(0))? {
        let id = row?;
        if let Some(entry) = latest
            .query_row([&id], |row| {
                Ok(IndexEntry {
                    failed: row.get::<_, String>(0)? == "failed",
                    completed: row.get::<_, Option<i64>>(1)?.unwrap_or_default(),
                })
            })
            .optional()?
        {
            entries.insert(id, entry);
        }
    }
    Ok(entries)
}

pub(super) fn discover(
    bridge: &Bridge<'_>,
    list: &V,
    anchor: &str,
    cutoff: i64,
    until: i64,
) -> Result<Vec<V>> {
    if !list["threads"].is_array() {
        return Err(BUSY.into());
    }
    let home = &bridge.core.store.home;
    let goals = jobs::goals(home)?;
    // Some older desktops do not have this projection. Recent and pinned
    // tasks can still be checked via the same read-only desktop API.
    let index = index(home, cutoff).unwrap_or_default();
    let first = first_recent(list);
    let mut order = vec![];
    let mut seen = HashSet::new();
    for t in entries(list) {
        let id = text(&t["id"]);
        if id.is_empty() || !seen.insert(id) || !idle(t) {
            continue;
        }
        let changed = t["updatedAt"].as_i64();
        let goal = goals.get(id).is_some_and(|g| g["status"] == "usageLimited");
        if !goal {
            if let Some(latest) = index.get(id) {
                if !latest.failed
                    && latest.completed > 0
                    && changed.is_some_and(|ts| ts <= latest.completed)
                {
                    continue;
                }
            }
            if !changed.map_or(Some(id) == first, |ts| ts >= cutoff / 1000)
                && !index
                    .get(id)
                    .is_some_and(|v| v.failed && v.completed >= cutoff / 1000)
            {
                continue;
            }
        }
        order.push(id);
    }
    for (id, entry) in &index {
        if !seen.contains(id.as_str())
            && ((entry.failed && entry.completed >= cutoff / 1000)
                || goals.get(id).is_some_and(|g| g["status"] == "usageLimited"))
        {
            order.push(id);
        }
    }
    let mut jobs = Vec::new();
    for id in order {
        let Ok(turn) = bridge.read(id, anchor, ReadMode::Turn) else {
            continue;
        };
        let goal = goals.get(id).unwrap_or(&V::Null);
        if let Some(job) = jobs::from_turn(id, &turn, goal, false, cutoff) {
            let at = if goal["status"] == "usageLimited" {
                goal["updatedAt"].as_i64().unwrap_or_default()
            } else {
                (turn["completedAt"].as_f64().unwrap_or_default() * 1000.) as i64
            };
            // Ignore failures from the next login. Codex turn timestamps
            // have second precision. Never replay an ambiguous boundary.
            if until == i64::MAX || at < until / 1000 * 1000 {
                jobs.push((at, job));
            }
        }
    }
    // Stable ordering preserves the sidebar order for simultaneous failures.
    jobs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    Ok(jobs.into_iter().map(|(_, job)| job).collect())
}

pub(super) fn check_queue(home: &Path) -> Result<()> {
    // An idle desktop can still have messages queued for its next turn.
    if !fs::read_dir(home)?.flatten().any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        name.starts_with("queue_") && name.ends_with(".sqlite")
    }) {
        return Ok(());
    }
    let db = data::readonly(&data::database(home, "queue")?)?;
    if db.query_row("SELECT EXISTS(SELECT 1 FROM queued_items)", [], |row| {
        row.get::<_, bool>(0)
    })? {
        return Err(crate::Fail::new(
            "RECOVERY_WAIT",
            "Codex 中仍有排队消息，队列清空后将重新检查中断任务。",
        ));
    }
    Ok(())
}
