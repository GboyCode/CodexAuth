//! Only the account index and OS-encrypted credential blobs belong here.
//! Never recursively copy the CLI scratch directory or the native login.
use super::{AccountVault, VAULT_VERSION};
use crate::{data, store, Result};
use std::{collections::HashSet, fs, path::Path};
use uuid::Uuid;

const FILE: &str = "vault.json";
const COPIES: [&str; 3] = ["latest.json", "previous.json", "older.json"];
const CORRUPT: &str = "Antigravity 账号库损坏，未找到可用备份。已保留原文件。";

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn parse(bytes: &[u8]) -> Result<AccountVault> {
    let raw: serde_json::Value = serde_json::from_slice(bytes)?;
    if raw.get("version").is_some_and(|v| v != VAULT_VERSION) {
        return Err(crate::Fail::new(
            "NEW_VAULT",
            "Antigravity 账号库版本不兼容，请更新 CapySwitch。",
        ));
    }
    let vault: AccountVault = serde_json::from_value(raw)?;
    let mut ids = HashSet::new();
    if vault.accounts.iter().any(|a| {
        a.id.is_empty()
            || !ids.insert(&a.id)
            || a.credentials_enc.trim().is_empty()
            || a.digest.is_empty()
    }) {
        return Err(CORRUPT.into());
    }
    Ok(vault)
}

pub fn load(root: &Path) -> Result<AccountVault> {
    let path = root.join(FILE);
    let primary = read(&path)?;
    if let Some(bytes) = &primary {
        match parse(bytes) {
            Ok(v) => return Ok(v),
            Err(e) if e.code == "NEW_VAULT" => return Err(e),
            Err(_) => {}
        }
    }
    // A read/permission error must never look like an empty account list.
    let backups = root.join("backups");
    let mut found = primary.is_some();
    for file in COPIES {
        let Some(bytes) = read(&backups.join(file))? else {
            continue;
        };
        found = true;
        let saved = match parse(&bytes) {
            Ok(v) => v,
            Err(e) if e.code == "NEW_VAULT" => return Err(e),
            Err(_) => continue,
        };
        if let Some(bad) = &primary {
            data::write(
                &backups.join(format!("damaged-{}.json", Uuid::new_v4())),
                bad,
                true,
            )?;
        }
        store::atomic(&path, std::str::from_utf8(&bytes).map_err(|_| CORRUPT)?)?;
        return Ok(saved);
    }
    if found {
        return Err(CORRUPT.into());
    }
    Ok(AccountVault::default())
}

pub fn ensure_backup(root: &Path) -> Result<()> {
    let backups = root.join("backups");
    let latest = backups.join(COPIES[0]);
    let current = fs::read_to_string(root.join(FILE))?;
    parse(current.as_bytes())?;
    if read(&latest)?.as_deref() != Some(current.as_bytes()) {
        data::mkdir(&backups)?;
        store::atomic(&latest, &current)?;
    }
    Ok(())
}

pub fn save(root: &Path, vault: &AccountVault) -> Result<()> {
    let path = root.join(FILE);
    let encoded = serde_json::to_string_pretty(vault)?;
    parse(encoded.as_bytes())?;
    let backups = root.join("backups");
    data::mkdir(&backups)?;
    let previous = read(&path)?;
    let old = previous.as_deref().map(parse).transpose()?;
    let ids: HashSet<_> = vault.accounts.iter().map(|a| &a.id).collect();
    let removed = old
        .as_ref()
        .is_some_and(|old| old.accounts.iter().any(|a| !ids.contains(&a.id)));
    // Do not churn credential history for every successful quota poll.
    let changed = old.as_ref().is_none_or(|old| {
        old.accounts.len() != vault.accounts.len()
            || old.accounts.iter().zip(&vault.accounts).any(|(a, b)| {
                a.id != b.id
                    || a.credentials_enc != b.credentials_enc
                    || a.display_name != b.display_name
                    || a.native_baseline != b.native_baseline
                    || a.native_digest != b.native_digest
            })
    });
    let latest = backups.join(COPIES[0]);
    if changed && !removed {
        if let Some(bytes) = previous {
            if let Some(earlier) = read(&backups.join(COPIES[1]))? {
                if parse(&earlier).is_ok() {
                    store::atomic(
                        &backups.join(COPIES[2]),
                        std::str::from_utf8(&earlier).map_err(|_| CORRUPT)?,
                    )?;
                }
            }
            store::atomic(
                &backups.join(COPIES[1]),
                std::str::from_utf8(&bytes).map_err(|_| CORRUPT)?,
            )?;
        }
    }
    if removed {
        // Prepare a recoverable copy without the deleted accounts before
        // pruning older generations. The previous primary is authoritative
        // until the final atomic replace, even if pruning fails.
        store::atomic(&latest, &encoded)?;
        for file in &COPIES[1..] {
            store::replace(&backups.join(file), None)?;
        }
    }
    store::atomic(&path, &encoded)?;
    // The primary is committed. Never report it as failed to the native
    // switch rollback code just because its redundant copy could not be made.
    if !removed && store::atomic(&latest, &encoded).is_err() {
        eprintln!("Could not update Antigravity recovery copy");
    }
    Ok(())
}

// First Windows launch after the layout change. The old directory may also
// contain CoGravity profiles. Read only its vault, never move or erase it.
#[cfg(any(windows, test))]
pub fn migrate(root: &Path, legacy: &Path) -> Result<()> {
    let marker = root.join("local-v1.imported");
    if marker.try_exists()? {
        return Ok(());
    }
    // Read-only fallback. Never repair, remove or overwrite the old layout.
    let mut source = None;
    let mut damaged = false;
    for path in
        std::iter::once(legacy.join(FILE)).chain(COPIES.map(|f| legacy.join("backups").join(f)))
    {
        let Some(bytes) = read(&path)? else { continue };
        match parse(&bytes) {
            Ok(vault) => {
                source = Some(vault);
                break;
            }
            Err(e) if e.code == "NEW_VAULT" => return Err(e),
            Err(_) => damaged = true,
        }
    }
    let Some(old) = source else {
        return if damaged { Err(CORRUPT.into()) } else { Ok(()) };
    };
    let mut merged = load(root)?;
    if merged.accounts.is_empty() {
        merged = old;
    } else {
        for mut row in old.accounts {
            let known = merged
                .accounts
                .iter()
                .any(|other| match (&row.subject, &other.subject) {
                    (Some(a), Some(b)) => a == b,
                    _ => {
                        row.digest == other.digest
                            || matches!((&row.email,&other.email),
                        (Some(a),Some(b)) if !a.is_empty() && a.eq_ignore_ascii_case(b))
                    }
                });
            if known {
                continue;
            }
            if merged.accounts.iter().any(|a| a.id == row.id) {
                row.id = Uuid::new_v4().to_string();
            }
            merged.accounts.push(row);
        }
    }
    save(root, &merged)?;
    let verified = parse(&fs::read(root.join(FILE))?)?;
    if serde_json::to_vec(&verified)? != serde_json::to_vec(&merged)? {
        return Err("迁移校验失败。".into());
    }
    // A failed write before this point is safe to retry. After this point,
    // deleting an account must not bring it back on the next launch.
    store::atomic(&marker, "1")
}
