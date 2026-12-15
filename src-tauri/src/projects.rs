use crate::{
    auth::{hash, select, text},
    Result,
};
use serde_json::{json, Map, Value as V};
const STATE: &str = "electron-account-renderer-state-v1";
const ATOMS: &str = "electron-persisted-atom-state";
const BAD: &str = "无法读取 Codex 项目状态，已取消切换以保护项目列表。";
const UNKNOWN: &str = "无法确认 Codex 项目状态所属账号，已取消切换。";
fn owner(i: &V) -> Result<String> {
    if text(&i["chatgptUserId"]).is_empty() || text(&i["userId"]).is_empty() {
        return Err(UNKNOWN.into());
    }
    Ok(hash(&json!([i["chatgptUserId"], i["userId"]]).to_string()))
}
fn map<'a>(obj: &'a V, k: &str) -> Result<&'a Map<String, V>> {
    static EMPTY: std::sync::LazyLock<Map<String, V>> = std::sync::LazyLock::new(Map::new);
    match obj.get(k) {
        None => Ok(&EMPTY),
        Some(x) => Ok(x.as_object().ok_or(BAD)?),
    }
}
fn list<'a>(obj: &'a V, k: &str) -> Result<&'a [V]> {
    match obj.get(k) {
        None => Ok(&[]),
        Some(x) => Ok(x.as_array().ok_or(BAD)?),
    }
}
fn merge(target: &mut V, k: &str, mut add: Vec<V>) -> Result<()> {
    if !add.is_empty() {
        for item in list(target, k)? {
            if !add.contains(item) {
                add.push(item.clone())
            }
        }
        target[k] = V::Array(add)
    }
    Ok(())
}
fn local(p: &V, id: &str) -> bool {
    p["id"] == id
        && p["name"].is_string()
        && p["rootPaths"].as_array().is_some_and(|paths| {
            !paths.is_empty()
                && paths.iter().all(|v| {
                    let s = text(v);
                    s.starts_with(['/', '\\'])
                        || s.as_bytes().get(1) == Some(&b':')
                            && s.get(2..).is_some_and(|r| r.starts_with(['/', '\\']))
                })
        })
        && (p["hostId"].is_null() || p["hostId"] == "local")
        && p["connectionId"].is_null()
        && p["remoteConnectionId"].is_null()
}
// Without a client restart the desktop owner still refers to the last
// session it opened. Trust the inactive slot only when both the complete
// state and the source match our previous committed switch.
pub fn receipt(raw: &str, target: &V) -> V {
    match owner(target) {
        Ok(key) => json!(hash(&format!("{key}:{raw}"))),
        Err(_) => V::Null,
    }
}

// Only local project metadata crosses workspace boundaries.
pub fn change(raw: &str, source: &V, target: &V, prior: &V) -> Result<Option<String>> {
    let mut state: V = serde_json::from_str(raw)?;
    let root = state.as_object().ok_or(BAD)?;
    let Some(scoped) = root.get(STATE) else {
        if root
            .keys()
            .any(|k| k.starts_with("electron-account-renderer-state-"))
        {
            return Err(BAD.into());
        }
        return Ok(None);
    };
    let inactive = scoped["inactive"].as_object().ok_or(BAD)?;
    if source.is_null() {
        return Ok(None);
    }
    let from = owner(source)?;
    let to = owner(target)?;
    if from == to {
        return Ok(None);
    }
    let unchanged = prior.is_string() && *prior == receipt(raw, source);
    if unchanged && scoped["owner"] == to {
        return Ok(None);
    }
    let empty = json!({});
    let (g, a) = if scoped["owner"] == from {
        (&state, state.get(ATOMS).unwrap_or(&empty))
    } else if scoped.get("owner") == Some(&V::Null) || unchanged {
        let Some(src) = inactive.get(&from) else {
            return Ok(None);
        };
        (&src["globals"], &src["atoms"])
    } else {
        return Err(UNKNOWN.into());
    };
    if !g.is_object() || !a.is_object() {
        return Err(BAD.into());
    }
    let mut next = inactive
        .get(&to)
        .cloned()
        .unwrap_or_else(|| json!({"globals":{},"atoms":{}}));
    if !next["globals"].is_object() || !next["atoms"].is_object() {
        return Err(BAD.into());
    }
    let dst = &mut next["globals"];
    let mut ids = std::collections::HashSet::new();
    for (id, p) in map(g, "local-projects")? {
        if local(p, id) {
            map(dst, "local-projects")?;
            ids.insert(id.as_str());
            dst["local-projects"][id] =
                select(p, &["id", "name", "rootPaths", "createdAt", "updatedAt"])
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    let hosts = map(g, "thread-project-membership-host-ids")?;
    let mut assigned = std::collections::HashSet::new();
    for (id, p) in map(g, "thread-project-assignments")? {
        if p["projectKind"] == "local"
            && ids.contains(text(&p["projectId"]))
            && hosts.get(id).is_none_or(|h| h.is_null() || h == "local")
        {
            map(dst, "thread-project-assignments")?;
            map(dst, "thread-project-membership-host-ids")?;
            dst["thread-project-assignments"][id] = p.clone();
            dst["thread-project-membership-host-ids"][id] = json!("local");
            assigned.insert(id.as_str());
        }
    }
    let mut free = list(dst, "projectless-thread-ids")?.to_vec();
    free.retain(|id| !assigned.contains(text(id)));
    for id in list(g, "projectless-thread-ids")? {
        let key = text(id);
        if hosts.get(key).is_some_and(|h| h == "local") || assigned.contains(key) {
            if !free.contains(id) {
                free.push(id.clone())
            }
            if dst["thread-project-assignments"][key]["projectKind"] == "local" {
                dst["thread-project-assignments"]
                    .as_object_mut()
                    .ok_or(BAD)?
                    .remove(key);
            }
        }
    }
    dst["projectless-thread-ids"] = V::Array(free);
    for k in [
        "project-appearances",
        "sidebar-project-thread-orders",
        "app-server-project-id-by-legacy-project-id-by-host",
        "app-server-projects-migration-by-host",
    ] {
        for (id, val) in map(g, k)? {
            if if k.starts_with("app-server") {
                id.starts_with("local:")
            } else {
                ids.contains(id.as_str())
            } {
                map(dst, k)?;
                dst[k][id] = val.clone()
            }
        }
    }
    for k in ["project-order", "pinned-project-ids"] {
        merge(
            dst,
            k,
            list(g, k)?
                .iter()
                .filter(|v| ids.contains(text(v)))
                .cloned()
                .collect(),
        )?
    }
    let atoms = &mut next["atoms"];
    for (k, v) in a.as_object().ok_or(BAD)? {
        if v.is_boolean()
            && k.strip_prefix("sidebar-project-expanded-v1-codex:")
                .is_some_and(|id| ids.contains(id))
        {
            atoms[k] = v.clone()
        }
    }
    for k in [
        "unified-sidebar-project-order-v1",
        "unified-sidebar-pinned-order-v1",
    ] {
        merge(
            atoms,
            k,
            list(a, k)?
                .iter()
                .filter(|v| {
                    text(v)
                        .strip_prefix("codex:project:")
                        .is_some_and(|id| ids.contains(id))
                })
                .cloned()
                .collect(),
        )?
    }
    if inactive.get(&to) == Some(&next) {
        return Ok(None);
    }
    state[STATE]["inactive"][to] = next;
    Ok(Some(state.to_string()))
}
