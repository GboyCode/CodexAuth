//! OS-encrypted local vault (Windows DPAPI / macOS Keychain) for shared Antigravity accounts.
use super::cred::{parse_native_credential, NativeCredential};
use crate::{auth::ms, crypto::Vault, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as V};
use std::path::Path;
use uuid::Uuid;

mod storage;
#[cfg(any(windows, test))]
pub use storage::migrate;
pub use storage::{ensure_backup, load, save};
const VAULT_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageBucket {
    pub id: String,
    pub group: String,
    pub name: String,
    pub window: String,
    pub used_percent: f64,
    pub remaining_percent: f64,
    #[serde(default)]
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub checked_at: i64,
    pub buckets: Vec<UsageBucket>,
    #[serde(default)]
    pub summary: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageError {
    InvalidGrant,
    // Older "reauth" entries included generic CLI prompts. Let the
    // scheduler recheck those entries instead of suppressing them forever.
    #[serde(other)]
    Stale,
}

impl UsageError {
    pub fn status(self) -> &'static str {
        match self {
            Self::InvalidGrant => "reauth",
            Self::Stale => "stale",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultAccount {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub auth_method: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(default)]
    pub tier_checked_at: Option<i64>,
    pub digest: String,
    #[serde(default)]
    pub content_hash: Option<String>,
    // A quota probe may rotate tokens in its isolated profile. Remember the
    // original native snapshot so a later observation cannot roll it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_baseline: Option<String>,
    // Unlike content_hash, this stays stable across desktop access-token
    // refreshes using the same (now superseded) refresh token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_digest: Option<String>,
    pub credentials_enc: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub usage: Option<UsageSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_error: Option<UsageError>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountVault {
    pub version: u32,
    #[serde(default)]
    pub selected_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_selection: Option<String>,
    pub accounts: Vec<VaultAccount>,
}

impl Default for AccountVault {
    fn default() -> Self {
        Self {
            version: VAULT_VERSION,
            selected_account_id: None,
            pending_selection: None,
            accounts: Vec::new(),
        }
    }
}

pub fn find_matching(vault: &AccountVault, cred: &NativeCredential) -> Option<usize> {
    if let Some(sub) = cred.subject() {
        if let Some(idx) = vault
            .accounts
            .iter()
            .position(|a| a.subject.as_deref() == Some(sub))
        {
            return Some(idx);
        }
    }
    if let Some(email) = cred.best_email() {
        if let Some(idx) = vault.accounts.iter().position(|a| {
            a.email
                .as_deref()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(email))
                && (a.subject.is_none() || cred.subject().is_none())
        }) {
            return Some(idx);
        }
    }
    vault.accounts.iter().position(|a| {
        (a.digest == cred.digest || is_superseded(a, cred))
            && !matches!((a.subject.as_deref(), cred.subject()), (Some(x), Some(y)) if x != y)
            && !matches!((a.email.as_deref(), cred.best_email()), (Some(x), Some(y)) if !x.eq_ignore_ascii_case(y))
    })
}

fn is_superseded(account: &VaultAccount, cred: &NativeCredential) -> bool {
    account.native_baseline.as_ref() == Some(&cred.content_hash)
        || (account.native_digest.as_ref() == Some(&cred.digest) && account.digest != cred.digest)
}

pub fn validate_label(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 48 || trimmed.chars().any(char::is_control) {
        return Err("请输入 1 到 48 个字符的账号备注。".into());
    }
    Ok(trimmed.to_owned())
}

pub fn upsert_account(
    vault: &mut AccountVault,
    cipher: &Vault,
    cred: &NativeCredential,
    label: Option<&str>,
    target_id: Option<&str>,
    usage: Option<UsageSnapshot>,
    select: bool,
) -> Result<(String, bool)> {
    let encrypted = cipher.protect(&cred.contents)?;
    let now = ms();
    let clean_label = match label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(value) => Some(validate_label(value)?),
        None => None,
    };

    let matched = find_matching(vault, cred);
    if let Some(id) = target_id {
        let i = vault
            .accounts
            .iter()
            .position(|a| a.id == id)
            .ok_or("找不到该账号。")?;
        if matched != Some(i) {
            return Err("登录的 Google 账号与所选账号不一致，未覆盖任何账号。".into());
        }
    }
    let idx = matched;
    let id = if let Some(i) = idx {
        let account = &mut vault.accounts[i];
        if let Some(name) = clean_label {
            account.display_name = name;
        } else if account.display_name.trim().is_empty() {
            account.display_name = cred.best_email().unwrap_or("Google Antigravity").to_owned();
        }
        if let Some(email) = cred.best_email() {
            account.email = Some(email.to_owned());
        }
        if let Some(sub) = cred.subject() {
            account.subject = Some(sub.to_owned());
        }
        if !cred.auth_method.is_empty() {
            account.auth_method = cred.auth_method.clone();
        }
        if !is_superseded(account, cred) {
            if account.digest != cred.digest {
                account.tier_checked_at = None;
            }
            if account.tier_checked_at.is_none() && cred.tier.is_some() {
                account.tier.clone_from(&cred.tier);
            }
            account.native_baseline = None;
            account.native_digest = None;
            account.digest = cred.digest.clone();
            account.content_hash = Some(cred.content_hash.clone());
            account.credentials_enc = encrypted;
            account.usage_error = None;
        }
        account.updated_at = now;
        if let Some(u) = usage {
            account.usage = Some(u);
        }
        account.id.clone()
    } else {
        let id = Uuid::new_v4().to_string();
        let display_name = clean_label.unwrap_or_else(|| {
            cred.best_email()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Antigravity {}", vault.accounts.len() + 1))
        });
        vault.accounts.push(VaultAccount {
            id: id.clone(),
            display_name,
            email: cred.best_email().map(str::to_owned),
            subject: cred.subject().map(str::to_owned),
            auth_method: cred.auth_method.clone(),
            tier: cred.tier.clone(),
            tier_checked_at: None,
            digest: cred.digest.clone(),
            content_hash: Some(cred.content_hash.clone()),
            native_baseline: None,
            native_digest: None,
            credentials_enc: encrypted,
            created_at: now,
            updated_at: now,
            usage,
            usage_error: None,
        });
        id
    };

    if select {
        vault.selected_account_id = Some(id.clone());
    }
    Ok((id, false))
}

pub fn sync_credential(
    account: &mut VaultAccount,
    cipher: &Vault,
    cred: &NativeCredential,
) -> bool {
    if is_superseded(account, cred)
        || account.digest == cred.digest
            && account.content_hash.as_deref() == Some(cred.content_hash.as_str())
    {
        return false;
    }
    let Ok(enc) = cipher.protect(&cred.contents) else {
        return false;
    };
    account.native_baseline = None;
    account.native_digest = None;
    account.credentials_enc = enc;
    account.usage_error = None;
    account.digest = cred.digest.clone();
    account.content_hash = Some(cred.content_hash.clone());
    account.updated_at = ms();
    if let Some(email) = cred.best_email() {
        account.email = Some(email.to_owned());
    }
    if let Some(sub) = cred.subject() {
        account.subject = Some(sub.to_owned());
    }
    if !cred.auth_method.is_empty() {
        account.auth_method = cred.auth_method.clone();
    }
    if account.tier_checked_at.is_none() && cred.tier.is_some() {
        account.tier.clone_from(&cred.tier);
    }
    true
}

pub fn decrypt_credentials(account: &VaultAccount, cipher: &Vault) -> Result<NativeCredential> {
    let raw = cipher.unprotect(&account.credentials_enc)?;
    let parsed = parse_native_credential(&raw)?;
    if parsed.digest != account.digest
        || account
            .content_hash
            .as_ref()
            .is_some_and(|s| s != &parsed.content_hash)
        || matches!((account.subject.as_deref(),parsed.subject()),(Some(a),Some(b)) if a!=b)
    {
        return Err("凭据与索引身份不一致。".into());
    }
    Ok(parsed)
}

// The vault is durable before touching the shared login. If the process dies
// between writes, the native credential is authoritative on the next launch.
pub fn reconcile(vault: &mut AccountVault, current: Option<&NativeCredential>) {
    vault.selected_account_id = current
        .and_then(|c| find_matching(vault, c))
        .map(|i| vault.accounts[i].id.clone());
    vault.pending_selection = None;
}

pub fn activate(
    root: &Path,
    home: &Path,
    vault: &mut AccountVault,
    id: &str,
    target: &NativeCredential,
    previous: Option<&str>,
) -> Result<()> {
    vault.pending_selection = Some(id.to_owned());
    save(root, vault)?;
    let result =
        super::cred::compare_and_write_native(home, &target.contents, previous).and_then(|_| {
            if let Some(row) = vault.accounts.iter_mut().find(|a| a.id == id) {
                row.native_baseline = None;
                row.native_digest = None;
            }
            vault.selected_account_id = Some(id.to_owned());
            vault.pending_selection = None;
            save(root, vault)
        });
    if let Err(e) = result {
        // Never undo an external switch or a fresh token rotation.
        if e.message != super::cred::CREDENTIAL_CONFLICT {
            if let Some(before) = previous {
                if super::cred::read_native_raw(home)
                    .is_ok_and(|live| live.is_some_and(|(s, _)| *s == *target.contents))
                {
                    let _ =
                        super::cred::compare_and_write_native(home, before, Some(&target.contents));
                }
            }
        }
        // Leave the durable pending marker for startup reconciliation if
        // reading the live identity or writing the index fails.
        if let Ok(live) = super::cred::read_native_credential(home) {
            reconcile(vault, live.as_ref());
            let _ = save(root, vault);
        }
        return Err(e);
    }
    Ok(())
}

pub fn rename_account(vault: &mut AccountVault, id: &str, label: &str) -> Result<()> {
    let name = validate_label(label)?;
    let account = vault
        .accounts
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or("找不到该账号。")?;
    account.display_name = name;
    account.updated_at = ms();
    Ok(())
}

pub fn delete_account(vault: &mut AccountVault, id: &str) -> Result<()> {
    let pos = vault
        .accounts
        .iter()
        .position(|a| a.id == id)
        .ok_or("找不到该账号。")?;
    vault.accounts.remove(pos);
    if vault.selected_account_id.as_deref() == Some(id) {
        vault.selected_account_id = None;
    }
    Ok(())
}

pub fn account_view(account: &VaultAccount, active_id: Option<&str>) -> V {
    json!({
        "id": account.id,
        "displayName": account.display_name,
        "email": account.email,
        "subject": account.subject,
        "tier": account.tier,
        "isActive": active_id == Some(account.id.as_str()),
        "createdAt": account.created_at,
        "updatedAt": account.updated_at,
        "usage": account.usage,
        "usageError": account.usage_error.map(UsageError::status),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    fn sample_cred(sub: &str, email: &str, refresh: &str) -> NativeCredential {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(
            json!({"iss":"https://accounts.google.com","sub":sub,"email":email,"email_verified":true})
                .to_string(),
        );
        let raw = json!({
            "auth_method": "oauth-personal",
            "id_token": format!("{header}.{payload}.sig"),
            "tier_display_name": "Pro",
            "token": {
                "access_token": format!("ya29.{sub}"),
                "refresh_token": refresh
            }
        })
        .to_string();
        parse_native_credential(&raw).unwrap()
    }

    fn test_vault() -> Vault {
        #[cfg(target_os = "macos")]
        {
            Vault::from_secret(b"isolated-test-secret").unwrap()
        }
        #[cfg(windows)]
        {
            Vault::open(false).unwrap()
        }
    }

    #[test]
    fn migration_preserves_newer_accounts_and_never_reimports_deletions() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("local");
        let root = tmp.path().join("roaming/antigravity");
        let cipher = test_vault();
        let mut from = AccountVault::default();
        for (sub, email, token) in [
            ("one", "a@example.com", "old-token-a"),
            ("two", "b@example.com", "old-token-b"),
        ] {
            upsert_account(
                &mut from,
                &cipher,
                &sample_cred(sub, email, token),
                None,
                None,
                None,
                true,
            )
            .unwrap();
        }
        crate::data::mkdir(&old).unwrap();
        let path = old.join("vault.json");
        let bytes = serde_json::to_vec(&from).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(old.join("spaces.json"), "[]").unwrap();
        let fresh = tmp.path().join("initial");
        migrate(&fresh, &old).unwrap();
        let first = load(&fresh).unwrap();
        assert_eq!(first.selected_account_id, from.selected_account_id);
        assert_eq!(
            first.accounts[0].credentials_enc,
            from.accounts[0].credentials_enc
        );
        assert!(!fresh.join("spaces.json").exists());
        let mut new = AccountVault::default();
        upsert_account(
            &mut new,
            &cipher,
            &sample_cred("one", "a@example.com", "new-token-a"),
            None,
            None,
            None,
            true,
        )
        .unwrap();
        save(&root, &new).unwrap();
        migrate(&root, &old).unwrap();
        let mut merged = load(&root).unwrap();
        assert_eq!(merged.accounts.len(), 2);
        for (row, token) in merged.accounts.iter().zip(["new-token-a", "old-token-b"]) {
            assert_eq!(
                decrypt_credentials(row, &cipher)
                    .unwrap()
                    .refresh_token
                    .unwrap()
                    .as_str(),
                token
            );
        }
        delete_account(&mut merged, &from.accounts[1].id).unwrap();
        save(&root, &merged).unwrap();
        migrate(&root, &old).unwrap();
        assert_eq!(load(&root).unwrap().accounts.len(), 1);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        crate::data::mkdir(&old.join("backups")).unwrap();
        std::fs::write(old.join("backups/latest.json"), &bytes).unwrap();
        std::fs::write(&path, b"damaged").unwrap();
        let recovered = tmp.path().join("recovered");
        migrate(&recovered, &old).unwrap();
        assert_eq!(load(&recovered).unwrap().accounts.len(), 2);
        assert_eq!(std::fs::read(path).unwrap(), b"damaged");
    }

    #[test]
    fn recovery_uses_valid_encrypted_copies_and_refuses_newer_formats() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("vault.json");
        let cipher = test_vault();
        let mut v = AccountVault::default();
        for n in 0..5 {
            let cred = sample_cred("one", "a@example.com", &format!("rotation-{n}"));
            upsert_account(&mut v, &cipher, &cred, None, None, None, true).unwrap();
            save(root, &v).unwrap();
        }
        let dir = root.join("backups");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        for f in std::fs::read_dir(&dir).unwrap() {
            assert!(!std::fs::read_to_string(f.unwrap().path())
                .unwrap()
                .contains("rotation-"));
        }
        std::fs::write(&path, b"{").unwrap();
        let restored = load(root).unwrap();
        assert_eq!(
            restored.accounts[0].credentials_enc,
            v.accounts[0].credentials_enc
        );
        std::fs::write(&path, [0xff]).unwrap();
        std::fs::write(dir.join("latest.json"), "{}").unwrap();
        let previous = load(root).unwrap();
        assert_eq!(
            decrypt_credentials(&previous.accounts[0], &cipher)
                .unwrap()
                .refresh_token
                .unwrap()
                .as_str(),
            "rotation-3"
        );
        let future = r#"{"version":2,"accounts":[]}"#;
        std::fs::write(&path, future).unwrap();
        assert!(load(root).is_err());
        assert!(save(root, &v).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), future);
        let other = root.join("separate");
        assert!(migrate(&other, root).is_err());
        assert!(!other.join("vault.json").exists());
        assert!(!other.join("local-v1.imported").exists());
    }

    #[test]
    fn vault_saves_deduplicates_renames_and_deletes() {
        let tmp = tempfile::tempdir().unwrap();
        let cipher = test_vault();
        let mut vault = load(tmp.path()).unwrap();
        assert!(vault.accounts.is_empty());

        let c1 = sample_cred("sub-1", "one@example.com", "rt-1");
        let (id1, mismatch1) =
            upsert_account(&mut vault, &cipher, &c1, Some("主号"), None, None, true).unwrap();
        assert!(!mismatch1);
        assert_eq!(vault.accounts.len(), 1);
        assert_eq!(vault.selected_account_id.as_deref(), Some(id1.as_str()));

        // Re-saving same subject updates token in place without duplicating or wiping display_name.
        let c1_refreshed = sample_cred("sub-1", "one@example.com", "rt-1-new");
        let (id1_again, _) =
            upsert_account(&mut vault, &cipher, &c1_refreshed, None, None, None, false).unwrap();
        assert_eq!(id1, id1_again);
        assert_eq!(vault.accounts.len(), 1);
        assert_eq!(vault.accounts[0].display_name, "主号");

        // Second distinct account.
        let c2 = sample_cred("sub-2", "two@example.com", "rt-2");
        let (id2, _) = upsert_account(&mut vault, &cipher, &c2, None, None, None, false).unwrap();
        assert_ne!(id1, id2);
        assert_eq!(vault.accounts.len(), 2);
        assert_eq!(vault.accounts[1].display_name, "two@example.com");

        save(tmp.path(), &vault).unwrap();
        let reloaded = load(tmp.path()).unwrap();
        assert_eq!(reloaded.accounts.len(), 2);
        let decrypted = decrypt_credentials(&reloaded.accounts[0], &cipher).unwrap();
        assert_eq!(
            decrypted.refresh_token.as_deref().map(String::as_str),
            Some("rt-1-new")
        );

        let mut edited = reloaded;
        assert!(upsert_account(
            &mut edited,
            &cipher,
            &c2,
            Some("wrong"),
            Some(&id1),
            None,
            false
        )
        .is_err());
        assert_eq!(edited.accounts[1].display_name, "two@example.com");
        edited.pending_selection = Some(id2.clone());
        reconcile(&mut edited, Some(&c1));
        assert_eq!(edited.selected_account_id.as_deref(), Some(id1.as_str()));
        assert!(edited.pending_selection.is_none());
        rename_account(&mut edited, &id2, "工作号").unwrap();
        assert_eq!(edited.accounts[1].display_name, "工作号");
        delete_account(&mut edited, &id1).unwrap();
        assert_eq!(edited.accounts.len(), 1);
        assert_eq!(edited.selected_account_id, None);
    }

    #[test]
    fn sync_credential_updates_refreshed_access_token_with_same_refresh_token() {
        let cipher = test_vault();
        let mut vault = AccountVault::default();
        let c1 = sample_cred("sub-1", "one@example.com", "rt-same");
        upsert_account(&mut vault, &cipher, &c1, Some("主号"), None, None, true).unwrap();
        assert!(!sync_credential(&mut vault.accounts[0], &cipher, &c1));

        let refreshed_raw = c1
            .contents
            .replace("ya29.sub-1", "ya29.sub-1-fresh")
            .replace("\"Pro\"", "\"Ultra\"");
        let c1_fresh = parse_native_credential(&refreshed_raw).unwrap();
        assert_eq!(c1.digest, c1_fresh.digest);
        assert_ne!(c1.content_hash, c1_fresh.content_hash);
        assert!(sync_credential(&mut vault.accounts[0], &cipher, &c1_fresh));
        assert_eq!(vault.accounts[0].tier.as_deref(), Some("Ultra"));
        let decrypted = decrypt_credentials(&vault.accounts[0], &cipher).unwrap();
        assert_eq!(decrypted.access_token.as_str(), "ya29.sub-1-fresh");
        assert!(!sync_credential(&mut vault.accounts[0], &cipher, &c1_fresh));
    }
}
