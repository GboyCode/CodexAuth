// Wire compatibility with the v1 vault. Never provision a replacement key for a
// store with existing snapshots. A failed OS authorization must be retryable.
use crate::{Fail, Result};
use aes_gcm::{
    aead::{rand_core::RngCore, AeadInPlace, OsRng},
    Aes256Gcm, KeyInit,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use zeroize::Zeroizing;

const BAD: &str = "无法解密凭证，请检查系统用户、钥匙串授权或迁移密码。";
fn decode(s: &str) -> Result<Vec<u8>> {
    B64.decode(s.trim()).map_err(|_| BAD.into())
}
fn field<const N: usize>(v: &Value) -> Result<[u8; N]> {
    decode(v.as_str().ok_or(BAD)?)?
        .try_into()
        .map_err(|_| BAD.into())
}
pub fn portable(encrypt: bool, value: &Value, password: &str) -> Result<Value> {
    if !(10..=1024).contains(&password.encode_utf16().count()) {
        return Err("迁移密码须为 10～1024 个字符。".into());
    }
    let mut salt = [0; 16];
    let mut iv = [0; 12];
    let envelope;
    let mut data = Zeroizing::new(if encrypt {
        OsRng.fill_bytes(&mut salt);
        OsRng.fill_bytes(&mut iv);
        envelope = Value::Null;
        serde_json::to_vec(value)?
    } else {
        let raw = value.as_str().ok_or(BAD)?;
        if raw.len() > 1024 * 1024 {
            return Err(BAD.into());
        }
        envelope = serde_json::from_str(raw).map_err(|_| Fail::from(BAD))?;
        if envelope["format"] != "codexauth-portable"
            || envelope["version"] != 1
            || envelope["cipher"] != "aes-256-gcm"
            || envelope["kdf"] != "scrypt"
        {
            return Err(BAD.into());
        }
        salt = field(&envelope["salt"])?;
        iv = field(&envelope["iv"])?;
        decode(envelope["ciphertext"].as_str().ok_or(BAD)?)?
    });
    let mut key = Zeroizing::new([0u8; 32]);
    let params = scrypt::Params::new(15, 8, 1, 32).map_err(|_| Fail::from(BAD))?;
    scrypt::scrypt(password.as_bytes(), &salt, &params, key.as_mut())
        .map_err(|_| Fail::from(BAD))?;
    let cipher = Aes256Gcm::new((&*key).into());
    let aad = b"CodexAuth portable credentials v1";
    if encrypt {
        let tag = cipher
            .encrypt_in_place_detached((&iv).into(), aad, &mut data)
            .map_err(|_| Fail::from(BAD))?;
        Ok(json!(json!({"format":"codexauth-portable","version":1,"cipher":"aes-256-gcm","kdf":"scrypt",
            "salt":B64.encode(salt),"iv":B64.encode(iv),"tag":B64.encode(tag),"ciphertext":B64.encode(&data)}).to_string()+"\n"))
    } else {
        let tag: [u8; 16] = field(&envelope["tag"])?;
        cipher
            .decrypt_in_place_detached((&iv).into(), aad, &mut data, (&tag).into())
            .map_err(|_| Fail::from(BAD))?;
        serde_json::from_slice(&data).map_err(|_| BAD.into())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
    use security_framework::passwords::{get_generic_password, set_generic_password};
    const SERVICE: &str = "Coding Auth Safe Storage";
    const ACCOUNT: &str = "coding-auth";
    #[derive(Clone)]
    pub struct Vault(Zeroizing<[u8; 16]>);
    impl Vault {
        pub fn open(existing: bool) -> Result<Self> {
            let lookup = get_generic_password(SERVICE, ACCOUNT);
            let secret = match lookup {
                Ok(s) => Zeroizing::new(s),
                Err(e) if e.code() == -25300 && !existing => {
                    let mut bytes = Zeroizing::new([0; 16]);
                    OsRng.fill_bytes(&mut *bytes);
                    let s = Zeroizing::new(B64.encode(bytes.as_slice()).into_bytes());
                    set_generic_password(SERVICE, ACCOUNT, &s).map_err(|_| Fail::from(BAD))?;
                    s
                }
                _ => return Err(BAD.into()),
            };
            Self::from_secret(&secret)
        }
        pub fn open_legacy_codexauth() -> Result<Self> {
            let lookup = get_generic_password("codexauth-switch Safe Storage", "codexauth-switch")
                .or_else(|e| {
                    if e.code() == -25300 {
                        get_generic_password("CodexAuth Switch Safe Storage", "CodexAuth Switch")
                    } else {
                        Err(e)
                    }
                });
            let secret = match lookup {
                Ok(s) => Zeroizing::new(s),
                Err(e) if e.code() == -25300 => {
                    return Err("未找到原版 CodexAuth 的钥匙串密钥，无法解密凭证。".into())
                }
                Err(e) if matches!(e.code(), -128 | -25293) => {
                    return Err("已取消 macOS 钥匙串授权，无法读取原版 CodexAuth 凭证。".into())
                }
                Err(_) => return Err(BAD.into()),
            };
            Self::from_secret(&secret)
        }
        pub fn from_secret(s: &[u8]) -> Result<Self> {
            if s.is_empty() {
                return Err(BAD.into());
            }
            let mut key = Zeroizing::new([0; 16]);
            pbkdf2::pbkdf2_hmac::<sha1::Sha1>(s, b"saltysalt", 1003, key.as_mut());
            Ok(Self(key))
        }
        pub fn protect(&self, s: &str) -> Result<String> {
            let mut enc = b"v10".to_vec();
            enc.extend(
                cbc::Encryptor::<aes::Aes128>::new((&*self.0).into(), (&[32; 16]).into())
                    .encrypt_padded_vec_mut::<Pkcs7>(s.as_bytes()),
            );
            Ok(B64.encode(enc))
        }
        pub fn unprotect(&self, s: &str) -> Result<String> {
            let data = decode(s)?;
            let bytes = cbc::Decryptor::<aes::Aes128>::new((&*self.0).into(), (&[32; 16]).into())
                .decrypt_padded_vec_mut::<Pkcs7>(data.strip_prefix(b"v10").ok_or(BAD)?)
                .map_err(|_| Fail::from(BAD))?;
            String::from_utf8(bytes).map_err(|_| BAD.into())
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    #[derive(Clone)]
    pub struct Vault;
    impl Vault {
        pub fn open(_: bool) -> Result<Self> {
            Ok(Self)
        }
        pub fn open_legacy_codexauth() -> Result<Self> {
            Self::open(true)
        }
        fn dpapi(data: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
            let input = CRYPT_INTEGER_BLOB {
                cbData: data.len().try_into().map_err(|_| Fail::from(BAD))?,
                pbData: data.as_ptr().cast_mut(),
            };
            let mut output = CRYPT_INTEGER_BLOB {
                cbData: 0,
                pbData: null_mut(),
            };
            // DPAPI returns a LocalAlloc-owned buffer. Copy it before releasing it.
            unsafe {
                let ok = if encrypt {
                    CryptProtectData(
                        &input,
                        null(),
                        null(),
                        null(),
                        null(),
                        CRYPTPROTECT_UI_FORBIDDEN,
                        &mut output,
                    )
                } else {
                    CryptUnprotectData(
                        &input,
                        null_mut(),
                        null(),
                        null(),
                        null(),
                        CRYPTPROTECT_UI_FORBIDDEN,
                        &mut output,
                    )
                };
                if ok == 0 || output.pbData.is_null() {
                    return Err(BAD.into());
                }
                let slice = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
                let bytes = Zeroizing::new(slice.to_vec());
                zeroize::Zeroize::zeroize(slice);
                LocalFree(output.pbData.cast());
                Ok(bytes)
            }
        }
        pub fn protect(&self, s: &str) -> Result<String> {
            Ok(B64.encode(&Self::dpapi(s.as_bytes(), true)?))
        }
        pub fn unprotect(&self, s: &str) -> Result<String> {
            String::from_utf8(Self::dpapi(&decode(s)?, false)?.to_vec()).map_err(|_| BAD.into())
        }
    }
}
pub use platform::Vault;
