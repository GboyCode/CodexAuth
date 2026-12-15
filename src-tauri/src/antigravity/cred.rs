//! Native credential store (Windows Credential Manager `gemini:antigravity` /
//! macOS Keychain `service="gemini", account="antigravity"`) and file-store adapter
//! for Google Antigravity logins, modeled after Orca's native credential backend.
use crate::{data::limited, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::DateTime;
use serde_json::Value as V;
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::ptr::null_mut;
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_NOT_FOUND},
    Security::Credentials::{
        CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    },
};
use zeroize::Zeroizing;

#[cfg(windows)]
pub const NATIVE_TARGET: &str = "gemini:antigravity";
#[cfg(windows)]
const NATIVE_USERNAME: &str = "antigravity";
#[cfg(windows)]
const MAX_CRED_BYTES: usize = 2560;
#[cfg(target_os = "macos")]
const MACOS_KEYCHAIN_SERVICE: &str = "gemini";
#[cfg(target_os = "macos")]
const MACOS_KEYCHAIN_ACCOUNT: &str = "antigravity";
#[cfg(any(target_os = "macos", test))]
const GO_KEYRING_B64_PREFIX: &str = "go-keyring-base64:";
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_EMAIL_LEN: usize = 320;
const USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";
pub const CREDENTIAL_CONFLICT: &str = "本机 Antigravity 登录在切换期间发生变化，请刷新后重试。";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoogleIdentity {
    pub subject: String,
    pub email: Option<String>,
}

#[derive(Clone, Debug)]
pub struct NativeCredential {
    pub contents: Zeroizing<String>,
    pub auth_method: String,
    pub identity: Option<GoogleIdentity>,
    pub display_email: Option<String>,
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub expires_at: Option<i64>,
    pub tier: Option<String>,
    pub digest: String,
    pub content_hash: String,
}

impl NativeCredential {
    pub fn best_email(&self) -> Option<&str> {
        self.identity
            .as_ref()
            .and_then(|id| id.email.as_deref())
            .or(self.display_email.as_deref())
    }

    pub fn subject(&self) -> Option<&str> {
        self.identity.as_ref().map(|id| id.subject.as_str())
    }
}

pub fn same_account(a: &NativeCredential, b: &NativeCredential) -> bool {
    (a.subject().is_some() && a.subject() == b.subject())
        || (a.best_email().is_some()
            && b.best_email().is_some()
            && a.best_email()
                .unwrap()
                .eq_ignore_ascii_case(b.best_email().unwrap())
            && (a.subject().is_none() || b.subject().is_none()))
        || a.digest == b.digest
}

#[cfg(windows)]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_display_email(email: &str) -> bool {
    if email.is_empty()
        || email.len() > MAX_EMAIL_LEN
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && !domain.contains('@')
}

fn read_expiry(value: &V) -> Option<i64> {
    let raw = value.as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = DateTime::parse_from_rfc3339(raw).ok()?;
    let ms = parsed.timestamp_millis();
    (ms > 0).then_some(ms)
}

pub fn read_google_identity_claims(claims: &V) -> Option<GoogleIdentity> {
    let obj = claims.as_object()?;
    let sub = obj.get("sub")?.as_str()?.trim();
    if sub.is_empty() {
        return None;
    }
    let email = (obj.get("email_verified").and_then(V::as_bool) == Some(true))
        .then(|| obj.get("email").and_then(V::as_str).map(str::trim))
        .flatten()
        .filter(|e| is_display_email(e))
        .map(str::to_owned);
    Some(GoogleIdentity {
        subject: sub.to_owned(),
        email,
    })
}

fn decode_id_token_identity(id_token: &str) -> Option<GoogleIdentity> {
    let mut parts = id_token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _sig = parts.next()?;
    if parts.next().is_some()
        || payload.is_empty()
        || !payload
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: V = serde_json::from_slice(&bytes).ok()?;
    let iss = claims.get("iss").and_then(V::as_str)?;
    if !matches!(iss, "accounts.google.com" | "https://accounts.google.com") {
        return None;
    }
    read_google_identity_claims(&claims)
}

fn str_field<'a>(obj: &'a serde_json::Map<String, V>, key: &str) -> Option<&'a str> {
    obj.get(key)
        .or_else(|| {
            obj.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
        })
        .and_then(V::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn value_field<'a>(obj: &'a serde_json::Map<String, V>, key: &str) -> Option<&'a V> {
    obj.get(key).or_else(|| {
        obj.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

fn digest_token(refresh: Option<&str>, access: &str) -> String {
    let mut hasher = Sha256::new();
    if let Some(rt) = refresh {
        hasher.update(b"rt:");
        hasher.update(rt.as_bytes());
    } else {
        hasher.update(b"at:");
        hasher.update(access.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

pub fn parse_native_credential(contents: &str) -> Result<NativeCredential> {
    if contents.len() > MAX_FILE_BYTES {
        return Err("Antigravity 登录凭证体积超出限制。".into());
    }
    let root: V = serde_json::from_str(contents).map_err(|_| "无法解析 Antigravity 登录凭证。")?;
    let obj = root.as_object().ok_or("无法解析 Antigravity 登录凭证。")?;

    let legacy = value_field(obj, "token").is_none() && value_field(obj, "auth_method").is_none();
    let token_obj = if legacy {
        obj
    } else {
        value_field(obj, "token")
            .and_then(V::as_object)
            .ok_or("无法解析 Antigravity 登录凭证。")?
    };

    let access = str_field(token_obj, "access_token")
        .ok_or("Antigravity 登录凭证缺少访问令牌。")?
        .to_owned();
    let refresh = str_field(token_obj, "refresh_token").map(|s| Zeroizing::new(s.to_owned()));
    let auth_method = str_field(obj, "auth_method").unwrap_or_default().to_owned();
    let id_token = str_field(obj, "id_token").or_else(|| str_field(token_obj, "id_token"));
    let identity = id_token.and_then(decode_id_token_identity);
    let display_email = str_field(obj, "id_token_email")
        .or_else(|| str_field(token_obj, "id_token_email"))
        .filter(|e| is_display_email(e))
        .map(str::to_owned);
    let tier = str_field(obj, "tier_display_name")
        .or_else(|| str_field(obj, "user_tier"))
        .map(str::to_owned);
    let expires_at = value_field(token_obj, "expiry").and_then(read_expiry);
    let digest = digest_token(refresh.as_deref().map(String::as_str), &access);
    let content_hash = format!("{:x}", Sha256::digest(contents.as_bytes()));

    Ok(NativeCredential {
        contents: Zeroizing::new(contents.to_owned()),
        auth_method,
        identity,
        display_email,
        access_token: Zeroizing::new(access),
        refresh_token: refresh,
        expires_at,
        tier,
        digest,
        content_hash,
    })
}

pub fn fetch_google_identity(access_token: &str) -> Result<GoogleIdentity> {
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .https_only(true)
        .timeout(Duration::from_secs(6))
        .build()
        .map_err(|_| "无法连接 Google 账号校验服务。")?;
    let res = client
        .get(USERINFO_URL)
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .map_err(|_| "无法连接 Google 账号校验服务，请检查网络。")?;
    let status = res.status().as_u16();
    if status == 401 {
        return Err("Google 拒绝了当前 Antigravity 凭证，请重新登录。".into());
    }
    if !(200..300).contains(&status) {
        return Err("Google 未能确认当前登录账号，未保存。".into());
    }
    let bytes = limited(res, 16 * 1024)?;
    let claims: V =
        serde_json::from_slice(&bytes).map_err(|_| "Google 返回的账号信息格式异常。")?;
    read_google_identity_claims(&claims)
        .ok_or_else(|| "Google 未能确认当前登录账号，未保存。".into())
}

pub fn forces_file_store() -> bool {
    env::var("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .is_some_and(|v| !v.is_empty() && v != "0" && v != "false")
}

fn file_token_path(home: &Path) -> PathBuf {
    home.join(".gemini")
        .join("antigravity-cli")
        .join("antigravity-oauth-token")
}

#[cfg(windows)]
fn read_windows_cred(target: &str) -> Result<Option<(Zeroizing<Vec<u8>>, u32)>> {
    let wide_target = wide(target);
    let mut ptr: *mut CREDENTIALW = null_mut();
    unsafe {
        let ok = CredReadW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr);
        if ok == 0 {
            let err = GetLastError();
            if err == ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err("无法读取 Windows 凭据管理器中的 Antigravity 登录。".into());
        }
        if ptr.is_null() {
            return Err("无法读取 Windows 凭据管理器中的 Antigravity 登录。".into());
        }
        let cred = &*ptr;
        let len = cred.CredentialBlobSize as usize;
        let persist = cred.Persist;
        if len > MAX_CRED_BYTES || (len > 0 && cred.CredentialBlob.is_null()) {
            CredFree(ptr.cast());
            return Err("Windows 凭据管理器中的 Antigravity 登录格式异常。".into());
        }
        let slice = if len == 0 {
            &[]
        } else {
            std::slice::from_raw_parts(cred.CredentialBlob, len)
        };
        let bytes = Zeroizing::new(slice.to_vec());
        CredFree(ptr.cast());
        Ok(Some((bytes, persist)))
    }
}

#[cfg(windows)]
fn write_windows_cred(target: &str, bytes: &[u8], persist: u32) -> Result<()> {
    if bytes.len() > MAX_CRED_BYTES {
        return Err("Antigravity 凭证体积超出 Windows 凭据管理器限制。".into());
    }
    let mut wide_target = wide(target);
    let mut wide_user = wide(NATIVE_USERNAME);
    let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = wide_target.as_mut_ptr();
    cred.CredentialBlobSize = bytes.len() as u32;
    cred.CredentialBlob = bytes.as_ptr().cast_mut();
    cred.Persist = if persist == 0 {
        CRED_PERSIST_LOCAL_MACHINE
    } else {
        persist
    };
    cred.UserName = wide_user.as_mut_ptr();
    unsafe {
        if CredWriteW(&cred, 0) == 0 {
            return Err("无法写入 Windows 凭据管理器中的 Antigravity 登录。".into());
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn decode_macos_keychain_secret(bytes: &[u8]) -> Result<(Zeroizing<String>, bool)> {
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| "macOS 钥匙串中的 Antigravity 登录无法解码。")?;
    if let Some(encoded) = text.strip_prefix(GO_KEYRING_B64_PREFIX) {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|_| "macOS 钥匙串中的 Antigravity 登录无法解码。")?;
        if decoded.len() > MAX_FILE_BYTES {
            return Err("Antigravity 登录凭证体积超出限制。".into());
        }
        let plain = String::from_utf8(decoded)
            .map_err(|_| "macOS 钥匙串中的 Antigravity 登录无法解码。")?;
        return Ok((Zeroizing::new(plain), true));
    }
    if text.len() > MAX_FILE_BYTES {
        return Err("Antigravity 登录凭证体积超出限制。".into());
    }
    Ok((Zeroizing::new(text), false))
}

#[cfg(any(target_os = "macos", test))]
fn encode_macos_keychain_secret(contents: &str, prefer_base64: bool) -> Zeroizing<Vec<u8>> {
    let needs_b64 = prefer_base64
        || contents.len() > 128
        || contents.bytes().any(|b| !(0x20..=0x7e).contains(&b));
    if needs_b64 {
        let encoded = format!(
            "{GO_KEYRING_B64_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(contents.as_bytes())
        );
        Zeroizing::new(encoded.into_bytes())
    } else {
        Zeroizing::new(contents.as_bytes().to_vec())
    }
}

#[cfg(target_os = "macos")]
fn read_macos_keychain() -> Result<Option<Zeroizing<Vec<u8>>>> {
    use security_framework::passwords::get_generic_password;
    match get_generic_password(MACOS_KEYCHAIN_SERVICE, MACOS_KEYCHAIN_ACCOUNT) {
        Ok(bytes) => {
            if bytes.len() > MAX_FILE_BYTES * 2 {
                return Err("macOS 钥匙串中的 Antigravity 登录格式异常。".into());
            }
            Ok(Some(Zeroizing::new(bytes)))
        }
        Err(e) if e.code() == -25300 => Ok(None),
        Err(e) if matches!(e.code(), -128 | -25293) => {
            Err("已取消 macOS 钥匙串授权，无法读取 Antigravity 登录。".into())
        }
        Err(_) => Err("无法读取 macOS 钥匙串中的 Antigravity 登录。".into()),
    }
}

#[cfg(target_os = "macos")]
fn write_macos_keychain(bytes: &[u8]) -> Result<()> {
    use security_framework::passwords::set_generic_password;
    if bytes.len() > MAX_FILE_BYTES * 2 {
        return Err("Antigravity 登录凭证体积超出限制。".into());
    }
    set_generic_password(MACOS_KEYCHAIN_SERVICE, MACOS_KEYCHAIN_ACCOUNT, bytes).map_err(|e| {
        if matches!(e.code(), -128 | -25293) {
            "已取消 macOS 钥匙串授权，无法写入 Antigravity 登录。".into()
        } else {
            "无法写入 macOS 钥匙串中的 Antigravity 登录。".into()
        }
    })
}

pub(super) fn isolated_login(home: &Path) -> Result<NativeCredential> {
    let raw = read_file_cred(&file_token_path(home))?
        .ok_or("未检测到新的 Antigravity 登录凭证，请重试。")?;
    parse_native_credential(&raw)
}

fn read_file_cred(path: &Path) -> Result<Option<Zeroizing<String>>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() as usize > MAX_FILE_BYTES {
        return Err("Antigravity 本地凭据文件异常。".into());
    }
    let raw = fs::read_to_string(path)?;
    Ok(Some(Zeroizing::new(raw)))
}

fn write_file_cred(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        crate::data::mkdir(parent)?;
    }
    crate::store::atomic(path, contents)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeBackendKind {
    #[cfg(windows)]
    WindowsCredentialManager,
    #[cfg(target_os = "macos")]
    MacosKeychain,
    FileStore,
}

pub fn read_native_raw(home: &Path) -> Result<Option<(Zeroizing<String>, NativeBackendKind)>> {
    let file_path = file_token_path(home);
    if forces_file_store() {
        return Ok(read_file_cred(&file_path)?.map(|raw| (raw, NativeBackendKind::FileStore)));
    }
    #[cfg(windows)]
    if let Some((bytes, _)) = read_windows_cred(NATIVE_TARGET)? {
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| "Windows 凭据管理器中的 Antigravity 登录无法解码。")?;
        return Ok(Some((
            Zeroizing::new(text),
            NativeBackendKind::WindowsCredentialManager,
        )));
    }
    #[cfg(target_os = "macos")]
    if let Some(bytes) = read_macos_keychain()? {
        let (text, _) = decode_macos_keychain_secret(&bytes)?;
        return Ok(Some((text, NativeBackendKind::MacosKeychain)));
    }
    Ok(read_file_cred(&file_path)?.map(|raw| (raw, NativeBackendKind::FileStore)))
}

pub fn read_native_credential(home: &Path) -> Result<Option<NativeCredential>> {
    let Some((raw, _)) = read_native_raw(home)? else {
        return Ok(None);
    };
    Ok(Some(parse_native_credential(&raw)?))
}

pub fn compare_and_write_native(
    home: &Path,
    contents: &str,
    expected: Option<&str>,
) -> Result<NativeBackendKind> {
    parse_native_credential(contents)?;
    let file_path = file_token_path(home);
    let current = read_native_raw(home)?;
    let current_text = current.as_ref().map(|(raw, _)| raw.as_str());
    if current_text != expected {
        return Err(CREDENTIAL_CONFLICT.into());
    }
    let kind = if forces_file_store() {
        NativeBackendKind::FileStore
    } else if let Some((_, existing_kind)) = current {
        existing_kind
    } else {
        #[cfg(windows)]
        {
            NativeBackendKind::WindowsCredentialManager
        }
        #[cfg(target_os = "macos")]
        {
            NativeBackendKind::MacosKeychain
        }
    };

    match kind {
        NativeBackendKind::FileStore => {
            write_file_cred(&file_path, contents)?;
            let verified = read_file_cred(&file_path)?;
            if verified.as_deref().map(String::as_str) != Some(contents) {
                return Err("Antigravity 凭据写入校验失败。".into());
            }
        }
        #[cfg(windows)]
        NativeBackendKind::WindowsCredentialManager => {
            let persist = read_windows_cred(NATIVE_TARGET)?
                .map(|(_, p)| p)
                .unwrap_or(CRED_PERSIST_LOCAL_MACHINE);
            write_windows_cred(NATIVE_TARGET, contents.as_bytes(), persist)?;
            let verified = read_windows_cred(NATIVE_TARGET)?;
            if verified.as_ref().map(|(b, _)| b.as_slice()) != Some(contents.as_bytes()) {
                return Err("Antigravity 凭据写入校验失败。".into());
            }
        }
        #[cfg(target_os = "macos")]
        NativeBackendKind::MacosKeychain => {
            let encoded = encode_macos_keychain_secret(contents, true);
            write_macos_keychain(&encoded)?;
            let verified = read_macos_keychain()?
                .map(|b| decode_macos_keychain_secret(&b))
                .transpose()?;
            if verified.as_ref().map(|(s, _)| s.as_str()) != Some(contents) {
                return Err("Antigravity 凭据写入校验失败。".into());
            }
        }
    }
    Ok(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_jwt(payload_json: &str) -> String {
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256"}"#);
        let payload = URL_SAFE_NO_PAD.encode(payload_json);
        format!("{header}.{payload}.sig")
    }

    #[test]
    fn parses_modern_and_legacy_credentials() {
        let jwt = fake_jwt(
            r#"{"iss":"https://accounts.google.com","sub":"10998877","email":"alice@example.com","email_verified":true}"#,
        );
        let modern = serde_json::json!({
            "auth_method": "oauth-personal",
            "id_token": jwt,
            "id_token_email": "fallback@example.com",
            "tier_display_name": "Google AI Pro",
            "token": {
                "access_token": "ya29.test-access",
                "refresh_token": "1//test-refresh",
                "expiry": "2026-12-20T00:00:00Z"
            }
        })
        .to_string();

        let parsed = parse_native_credential(&modern).unwrap();
        assert_eq!(parsed.auth_method, "oauth-personal");
        assert_eq!(parsed.subject(), Some("10998877"));
        assert_eq!(parsed.best_email(), Some("alice@example.com"));
        assert_eq!(parsed.tier.as_deref(), Some("Google AI Pro"));
        assert!(parsed.expires_at.is_some());

        let legacy = serde_json::json!({
            "access_token": "ya29.legacy",
            "id_token_email": "bob@example.com",
            "expiry": "0001-01-01T00:00:00Z"
        })
        .to_string();
        let parsed_legacy = parse_native_credential(&legacy).unwrap();
        assert_eq!(parsed_legacy.subject(), None);
        assert_eq!(parsed_legacy.best_email(), Some("bob@example.com"));
        assert_eq!(parsed_legacy.expires_at, None);
    }

    #[test]
    fn rejects_invalid_credentials_and_untrusted_issuers() {
        assert!(parse_native_credential("{}").is_err());
        assert!(parse_native_credential("not-json").is_err());
        let bad_jwt = fake_jwt(
            r#"{"iss":"https://evil.example","sub":"1","email":"x@example.com","email_verified":true}"#,
        );
        let raw = serde_json::json!({
            "id_token": bad_jwt,
            "token": { "access_token": "ya29.ok" }
        })
        .to_string();
        let parsed = parse_native_credential(&raw).unwrap();
        assert_eq!(parsed.identity, None);
        assert!(!is_display_email("bad email@example.com"));
        assert!(!is_display_email("no-at-sign"));
        assert!(is_display_email("valid@example.com"));

        let jwt1 = fake_jwt(
            r#"{"iss":"https://accounts.google.com","sub":"sub-a","email":"a@example.com","email_verified":true}"#,
        );
        let jwt2 = fake_jwt(
            r#"{"iss":"https://accounts.google.com","sub":"sub-b","email":"b@example.com","email_verified":true}"#,
        );
        let a1 = parse_native_credential(
            &serde_json::json!({"id_token": jwt1, "token": {"access_token": "at1", "refresh_token": "rt1"}}).to_string(),
        )
        .unwrap();
        let a2 = parse_native_credential(
            &serde_json::json!({"id_token": jwt1, "token": {"access_token": "at2", "refresh_token": "rt1"}}).to_string(),
        )
        .unwrap();
        let b1 = parse_native_credential(
            &serde_json::json!({"id_token": jwt2, "token": {"access_token": "at3", "refresh_token": "rt2"}}).to_string(),
        )
        .unwrap();
        assert!(same_account(&a1, &a2));
        assert_ne!(a1.content_hash, a2.content_hash);
        assert!(!same_account(&a1, &b1));
    }

    #[test]
    fn macos_keychain_decodes_go_keyring_base64_and_raw_payloads() {
        let json_payload = serde_json::json!({
            "auth_method": "google_oauth",
            "token": {
                "access_token": "ya29.macos-test",
                "refresh_token": "1//macos-refresh"
            }
        })
        .to_string();

        let encoded = encode_macos_keychain_secret(&json_payload, true);
        assert!(encoded.starts_with(GO_KEYRING_B64_PREFIX.as_bytes()));
        let (decoded, was_b64) = decode_macos_keychain_secret(&encoded).unwrap();
        assert!(was_b64);
        assert_eq!(decoded.as_str(), json_payload);
        assert_eq!(
            parse_native_credential(&decoded)
                .unwrap()
                .access_token
                .as_str(),
            "ya29.macos-test"
        );

        let (plain, was_b64_plain) = decode_macos_keychain_secret(json_payload.as_bytes()).unwrap();
        assert!(!was_b64_plain);
        assert_eq!(plain.as_str(), json_payload);

        assert!(decode_macos_keychain_secret(b"go-keyring-base64:!!!invalid!!!").is_err());
    }
}
