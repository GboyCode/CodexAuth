use crate::{Fail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rusqlite::{
    types::{Value as Column, ValueRef},
    Connection, OpenFlags,
};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;
pub fn string(v: &V) -> Result<&str> {
    v.as_str().ok_or_else(|| "参数格式错误。".into())
}
pub fn number(v: &V) -> Result<u64> {
    v.as_u64().ok_or_else(|| "参数格式错误。".into())
}
pub fn mkdir(p: &Path) -> Result<()> {
    let mut d = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        d.mode(0o700);
    }
    d.recursive(true).create(p)?;
    Ok(())
}
pub fn write(p: &Path, bytes: &[u8], new: bool) -> Result<()> {
    let mut o = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = o
        .create(true)
        .create_new(new)
        .truncate(true)
        .write(true)
        .open(p)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
pub fn backup(root: &Path) -> Result<()> {
    let dest = root.join("before-tauri-v1");
    if dest.join("complete").is_file() {
        return Ok(());
    }
    if dest.exists() {
        return Err("上次备份未完成，已保留原始文件。".into());
    }
    let copy = tempfile::Builder::new()
        .prefix("migration-")
        .tempdir_in(root)?;
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name();
        if item.file_type()?.is_file()
            && matches!(
                name.to_str(),
                Some("accounts.json" | "switch.pending" | "auto-recovery.json")
            )
        {
            write(&copy.path().join(&name), &fs::read(item.path())?, true)?;
        }
    }
    let blobs = copy.path().join("accounts");
    mkdir(&blobs)?;
    for item in fs::read_dir(root.join("accounts"))? {
        let item = item?;
        if item.file_type()?.is_file()
            && matches!(
                item.path().extension().and_then(|v| v.to_str()),
                Some("keychain" | "dpapi")
            )
        {
            let data = fs::read(item.path())?;
            let target = blobs.join(item.file_name());
            write(&target, &data, true)?;
            if data != fs::read(target)? {
                return Err("备份校验失败。".into());
            }
        }
    }
    write(&copy.path().join("complete"), b"1", true)?;
    fs::rename(copy.path(), dest)?;
    Ok(())
}
pub fn limited(reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut data = vec![];
    reader.take(limit as u64 + 1).read_to_end(&mut data)?;
    if data.len() > limit {
        return Err("文件过大。".into());
    }
    Ok(data)
}
pub fn inflate(kind: &str, bytes: &str) -> Result<V> {
    let b = B64.decode(bytes).map_err(|_| Fail::from("缓存损坏。"))?;
    let r: Box<dyn Read> = match kind {
        "br" => Box::new(brotli::Decompressor::new(&b[..], 4096)),
        "gzip" => Box::new(flate2::read::GzDecoder::new(&b[..])),
        _ => Box::new(flate2::read::ZlibDecoder::new(&b[..])),
    };
    Ok(json!(B64.encode(limited(r, 1024 * 1024)?)))
}
pub fn rollout(p: &Path) -> Result<V> {
    let f = File::open(p)?;
    let r: Box<dyn Read> = match p.extension().and_then(|s| s.to_str()) {
        Some("gz") => Box::new(flate2::read::MultiGzDecoder::new(f)),
        Some("zst") => Box::new(zstd::Decoder::new(f)?),
        Some("jsonl") => Box::new(f),
        _ => return Err("会话文件格式不支持。".into()),
    };
    let mut rows = Vec::new();
    let mut reader = BufReader::new(r);
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader
            .by_ref()
            .take(16 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if !line.ends_with(b"\n") {
            if line.len() >= 16 * 1024 * 1024 {
                reader.skip_until(b'\n')?;
            }
            continue;
        }
        if !line.windows(11).any(|s| s == b"token_count") {
            continue;
        }
        let Ok(mut v) = serde_json::from_slice::<V>(&line) else {
            continue;
        };
        if v["type"] != "event_msg" || v["payload"]["type"] != "token_count" {
            continue;
        }
        let mut payload = json!({});
        for k in [
            "rate_limits",
            "rateLimits",
            "rateLimitsByLimitId",
            "rate_limits_by_limit_id",
            "rateLimitResetCredits",
            "rate_limit_reset_credits",
        ] {
            if !v["payload"][k].is_null() {
                payload[k] = v["payload"][k].take()
            }
        }
        if payload != json!({}) {
            rows.push(json!({"timestamp":v["timestamp"],"payload":payload}));
        }
    }
    Ok(V::Array(rows))
}
#[derive(Default)]
pub struct Data {
    db: HashMap<u64, Connection>,
    serial: u64,
    folders: Vec<PathBuf>,
}
impl Data {
    pub fn call(&mut self, op: &str, a: &V) -> Result<V> {
        let path = || string(&a[0]).map(Path::new);
        let second = || string(&a[1]).map(Path::new);
        Ok(match op {
            "uuid" => json!(Uuid::new_v4().to_string()),
            "sha256" => json!(format!("{:x}", Sha256::digest(string(&a[0])?.as_bytes()))),
            "join" => {
                let mut p = PathBuf::new();
                for v in a[0].as_array().ok_or("路径无效")? {
                    p.push(string(v)?)
                }
                json!(p)
            }
            "parent" => json!(path()?.parent()),
            "name" => {
                let n = path()?
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("无法解析路径")?;
                json!(n.strip_suffix(a[1].as_str().unwrap_or("")).unwrap_or(n))
            }
            "resolve" => json!(std::path::absolute(path()?)?),
            "url" => {
                let u = tauri::Url::parse(string(&a[0])?).map_err(|_| Fail::from("无效地址。"))?;
                json!({"protocol":format!("{}:",u.scheme()),"username":u.username(),"password":u.password(),"hostname":u.host_str(),"port":u.port().map(|x|x.to_string()),"pathname":u.path(),"pairs":u.query_pairs().collect::<Vec<_>>(),"href":u.as_str()})
            }
            "form" => {
                let mut u = tauri::Url::parse("https://localhost/").unwrap();
                for (k, v) in a[0].as_object().ok_or("参数错误")? {
                    u.query_pairs_mut().append_pair(k, string(v)?);
                }
                json!(u.query())
            }
            "fileUrl" => {
                let mut u =
                    tauri::Url::from_file_path(path()?).map_err(|_| Fail::from("路径错误"))?;
                u.set_query(Some("mode=ro"));
                json!(u.as_str())
            }
            "stat" => {
                let m = fs::symlink_metadata(path()?)?;
                #[cfg(unix)]
                let ino = {
                    use std::os::unix::fs::MetadataExt;
                    m.ino()
                };
                #[cfg(windows)]
                let ino = 0;
                json!({"size":m.len(),"file":m.is_file(),"dir":m.is_dir(),"ino":ino,"mtimeMs":m.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()*1000.})
            }
            "list" => {
                let mut rows = vec![];
                for file in fs::read_dir(path()?)? {
                    let file = file?;
                    let ty = file.file_type()?;
                    rows.push(json!({"name":file.file_name().to_string_lossy(),"dir":ty.is_dir(),"file":ty.is_file()}))
                }
                V::Array(rows)
            }
            "read" => json!(fs::read_to_string(path()?)?),
            "bytes" => json!(B64.encode(limited(File::open(path()?)?, 32 * 1024 * 1024)?)),
            "range" => {
                let mut f = File::open(path()?)?;
                f.seek(SeekFrom::Start(number(&a[1])?))?;
                let mut bytes = vec![];
                f.take(number(&a[2])?.min(1048577))
                    .read_to_end(&mut bytes)?;
                json!(B64.encode(bytes))
            }
            "mkdir" => {
                mkdir(path()?)?;
                V::Null
            }
            "temp" => {
                let p = path()?;
                let dir = tempfile::Builder::new()
                    .prefix(p.file_name().ok_or("临时目录无效")?)
                    .tempdir_in(p.parent().ok_or("临时目录无效")?)?
                    .keep();
                self.folders.push(dir.clone());
                json!(dir)
            }
            "write" => {
                write(path()?, string(&a[1])?.as_bytes(), a[2] == true)?;
                V::Null
            }
            "copy" => {
                write(second()?, &fs::read(path()?)?, true)?;
                V::Null
            }
            "rename" => {
                fs::rename(path()?, second()?)?;
                V::Null
            }
            "remove" => {
                let p = path()?;
                let result = if a[1] == true {
                    if !self.folders.contains(&p.to_owned())
                        && !(p
                            .parent()
                            .and_then(|p| p.file_name())
                            .is_some_and(|n| n == "login-sessions")
                            && p.file_name()
                                .is_some_and(|n| n.to_string_lossy().starts_with("login-")))
                    {
                        return Err("不允许清理该目录。".into());
                    }
                    fs::remove_dir_all(p)
                } else {
                    fs::remove_file(p)
                };
                if let Err(e) = result {
                    if a[2] != true || e.kind() != std::io::ErrorKind::NotFound {
                        return Err(e.into());
                    }
                }
                V::Null
            }
            "inflate" => inflate(string(&a[0])?, string(&a[1])?)?,
            "dbOpen" => {
                let db = Connection::open_with_flags(
                    path()?,
                    OpenFlags::SQLITE_OPEN_READ_ONLY
                        | OpenFlags::SQLITE_OPEN_URI
                        | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                db.busy_timeout(std::time::Duration::from_millis(1000))?;
                db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA query_only=ON")?;
                self.serial += 1;
                self.db.insert(self.serial, db);
                json!(self.serial)
            }
            "dbClose" => {
                self.db.remove(&number(&a[0])?);
                V::Null
            }
            "dbExec" | "dbQuery" => {
                let db = self.db.get(&number(&a[0])?).ok_or("数据库已关闭")?;
                let sql = string(&a[1])?;
                if op == "dbExec" {
                    db.execute_batch(sql)?;
                    return Ok(V::Null);
                }
                let mut stmt = db.prepare(sql)?;
                let columns: Vec<String> =
                    stmt.column_names().into_iter().map(str::to_owned).collect();
                let params = a[2].as_array().ok_or("参数错误")?.iter().map(|v| match v {
                    V::String(s) => Column::Text(s.clone()),
                    V::Number(n) => n
                        .as_i64()
                        .map(Column::Integer)
                        .unwrap_or_else(|| Column::Real(n.as_f64().unwrap_or_default())),
                    _ => Column::Null,
                });
                let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
                let mut all = Vec::new();
                while let Some(row) = rows.next()? {
                    let mut obj = json!({});
                    for (i, name) in columns.iter().enumerate() {
                        obj[name] = match row.get_ref(i)? {
                            ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                            ValueRef::Integer(n) => json!(n),
                            ValueRef::Real(n) => json!(n),
                            _ => V::Null,
                        };
                    }
                    all.push(obj);
                }
                V::Array(all)
            }
            _ => return Err("未支持的本地操作。".into()),
        })
    }
}
