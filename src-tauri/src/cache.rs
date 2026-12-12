// Read only indexed Chromium block-cache entries for the account-bound usage URL.
use crate::{auth::*, data::limited, quota, services::QUOTA};
use serde_json::Value as V;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::Path,
};
const MAX: usize = 1024 * 1024;
struct Cache<'a> {
    root: &'a Path,
    blocks: HashMap<String, Vec<u8>>,
}
fn word(b: &[u8], pos: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(pos..pos + 4)?.try_into().ok()?) as usize)
}
fn file(p: &Path) -> Option<Vec<u8>> {
    let stat = p.symlink_metadata().ok()?;
    if !stat.is_file() || stat.len() > 32 * MAX as u64 {
        return None;
    }
    limited(File::open(p).ok()?, 32 * MAX).ok()
}
impl Cache<'_> {
    fn stream(&mut self, a: usize, size: usize) -> Option<Vec<u8>> {
        if a >> 31 != 1 || size > MAX {
            return None;
        }
        let kind = (a >> 28) & 7;
        if kind == 0 {
            return file(&self.root.join(format!("f_{:06x}", a & 0xfffffff)))?
                .get(..size)
                .map(Vec::from);
        }
        let bytes = match kind {
            2 => 256,
            3 => 1024,
            4 => 4096,
            _ => return None,
        };
        if size > bytes * (((a >> 24) & 3) + 1) {
            return None;
        }
        let start = 8192 + (a & 65535) * bytes;
        let name = format!("data_{}", (a >> 16) & 255);
        if !self.blocks.contains_key(&name) {
            if self.blocks.len() >= 8 {
                return None;
            }
            self.blocks
                .insert(name.clone(), file(&self.root.join(&name))?);
        }
        self.blocks[&name].get(start..start + size).map(Vec::from)
    }
    fn entry(&mut self, e: &[u8], i: &V) -> Option<V> {
        let n = word(e, 32)?;
        if word(e, 20)? != 0 || word(e, 36)? != 0 || !(QUOTA.len()..=160).contains(&n) {
            return None;
        }
        let key = std::str::from_utf8(e.get(96..96 + n)?).ok()?;
        if key != QUOTA && !key.ends_with(&format!(" {QUOTA}")) {
            return None;
        }
        let h = self.stream(word(e, 56)?, word(e, 40)?)?;
        let b = self.stream(word(e, 60)?, word(e, 44)?)?;
        decoded(&h, &b, i)
    }
    fn latest(&mut self, i: &V) -> Option<V> {
        let table = file(&self.root.join("index"))?;
        let n = word(&table, 28)?;
        if word(&table, 0)? != 0xc103cac3
            || word(&table, 4)? != 0x30000
            || n > MAX
            || table.len() < 368 + n * 4
        {
            return None;
        }
        let mut visited = HashSet::new();
        let mut latest = V::Null;
        for slot in 0..n {
            let mut a = word(&table, 368 + slot * 4)?;
            while a != 0 && visited.len() < 10000 && visited.insert(a) {
                let Some(e) = self.stream(a, 256) else { break };
                a = word(&e, 4)?;
                if let Some(r) = self.entry(&e, i) {
                    if time(&r["checkedAt"]) > time(&latest["checkedAt"]) {
                        latest = r
                    }
                }
            }
        }
        Some(latest)
    }
}
fn decoded(headers: &[u8], b: &[u8], i: &V) -> Option<V> {
    let h = String::from_utf8_lossy(headers).to_ascii_lowercase();
    if !["http/1.0", "http/1.1", "http/2", "http/2.0", "http/3"]
        .iter()
        .any(|p| h.contains(&format!("{p} 200 ")) || h.contains(&format!("{p} 200\0")))
    {
        return None;
    }
    let header = |k: &str| h.split('\0').find_map(|s| s.strip_prefix(k)).map(str::trim);
    let stamp = chrono::DateTime::parse_from_rfc2822(header("date:")?)
        .ok()?
        .timestamp_millis();
    if stamp > ms() + 60000 {
        return None;
    }
    let reader: Box<dyn Read + '_> = match header("content-encoding:").unwrap_or("") {
        "br" => Box::new(brotli::Decompressor::new(b, 4096)),
        "gzip" => Box::new(flate2::read::GzDecoder::new(b)),
        "deflate" => Box::new(flate2::read::ZlibDecoder::new(b)),
        "" | "identity" => Box::new(b),
        _ => return None,
    };
    let d: V = serde_json::from_slice(&limited(reader, MAX).ok()?).ok()?;
    if text(&i["userId"]).is_empty()
        || text(&i["chatgptUserId"]).is_empty()
        || d["account_id"] != i["userId"]
        || d["user_id"] != i["chatgptUserId"]
    {
        return None;
    }
    Some(quota::reset(
        &d["rate_limit_reset_credits"],
        stamp,
        "local-browser-cache",
    ))
}
pub fn credits(app_data: &Path, i: &V) -> V {
    let mut roots = vec![app_data.to_owned()];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if let Ok(entries) = fs::read_dir(Path::new(&local).join("Packages")) {
            roots.extend(
                entries
                    .flatten()
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .to_lowercase()
                            .starts_with("openai.codex_")
                    })
                    .take(8)
                    .map(|e| e.path().join("LocalCache/Roaming")),
            )
        }
    }
    roots
        .into_iter()
        .flat_map(|r| {
            [
                "",
                "Partitions/codex-browser-app",
                "web/Codex/Default",
                "web/Codex/codex-browser-app",
                "web/Codex/Default/Partitions/codex-browser-app",
            ]
            .map(|d| r.join("Codex").join(d).join("Cache/Cache_Data"))
        })
        .filter_map(|p| {
            Cache {
                root: &p,
                blocks: HashMap::new(),
            }
            .latest(i)
        })
        .max_by_key(|r| time(&r["checkedAt"]))
        .unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn account_bound_browser_snapshot() {
        let headers = b"HTTP/1.1 200 OK\0date: Wed, 01 Jan 2025 00:00:00 GMT\0";
        let d =
            br#"{"account_id":"a","user_id":"u","rate_limit_reset_credits":{"available_count":2}}"#;
        let i = json!({"userId":"a","chatgptUserId":"u"});
        assert_eq!(decoded(headers, d, &i).unwrap()["availableCount"], 2);
        assert!(decoded(
            headers,
            d,
            &json!({"userId":"a","chatgptUserId":"someone-else"})
        )
        .is_none());
        assert!(decoded(b"HTTP/1.1 500 OK", d, &i).is_none());
        let dir = tempfile::tempdir().unwrap();
        assert!(credits(dir.path(), &V::Null).is_null());
    }
}
