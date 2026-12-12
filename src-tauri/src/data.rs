use crate::Result;

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value as V};

use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};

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
pub fn readonly(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(std::time::Duration::from_millis(1000))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    Ok(db)
}
pub fn database(home: &Path, prefix: &str) -> Result<PathBuf> {
    fs::read_dir(home)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let number = name
                .strip_prefix(prefix)?
                .strip_prefix('_')?
                .strip_suffix(".sqlite")?
                .parse::<u64>()
                .ok()?;
            Some((number, e.path()))
        })
        .max()
        .map(|x| x.1)
        .ok_or_else(|| "未找到本地数据库。".into())
}
