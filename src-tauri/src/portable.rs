use crate::{
    auth::*,
    crypto,
    data::{limited, string},
    engine::Core,
    store::{atomic, read},
    Result,
};
use serde_json::{json, Value as V};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    path::Path,
};
pub struct Selection {
    pub id: String,
    files: Vec<String>,
}
fn password(p: &str) -> Result<()> {
    if !(10..=1024).contains(&p.encode_utf16().count()) {
        return Err("迁移密码须为 10～1024 个字符。".into());
    }
    Ok(())
}
fn encode(a: &Auth, name: &str, p: &str) -> Result<String> {
    if a.raw.len() > 256 * 1024 {
        return Err("迁移文件中的账号数据过大。".into());
    }
    let label: String = name.chars().take(100).collect();
    Ok(string(&crypto::portable(
        true,
        &json!({"auth":a.raw,"displayName":label}),
        p,
    )?)?
    .to_string())
}
impl Core {
    pub fn export(&mut self, p: &str, all: bool) -> Result<V> {
        password(p)?;
        let date = chrono::Utc::now().date_naive();
        let pick = if all {
            json!([
                "directory",
                self.tr("导出全部账号凭证", "Export all credentials")
            ])
        } else {
            json!([
                "save",
                self.tr("导出当前账号凭证", "Export current credentials"),
                format!("Coding Auth-account-{date}.codingauth")
            ])
        };
        let choice = self.dialog("pick", pick)?;
        if choice["canceled"] == true {
            return Ok(json!({"canceled":true}));
        }
        let live = read(&self.store.home.join("auth.json"))?
            .map(Auth::parse)
            .transpose()?;
        if !all {
            let a = live.ok_or("未检测到当前登录。")?;
            let mut path = string(&choice["filePath"])?.to_string();
            if !path.to_lowercase().ends_with(".codingauth") {
                path.push_str(".codingauth")
            }
            let name = self
                .store
                .find(&a.key())
                .map(|i| self.store.rows()[i]["displayName"].clone())
                .unwrap_or_else(|| a.label(""));
            atomic(Path::new(&path), &encode(&a, text(&name), p)?)?;
            return Ok(json!({"canceled":false}));
        }
        let mut seen = HashSet::new();
        let mut files = vec![];
        for row in self.store.rows().to_vec() {
            let k = key(&row["identity"]);
            if !seen.insert(k.clone()) {
                continue;
            }
            let stored;
            let auth = if let Some(a) = live.as_ref().filter(|a| a.key() == k) {
                a
            } else {
                stored = self.store.saved(text(&row["id"]))?;
                &stored
            };
            let name = text(&row["displayName"]);
            files.push((name.to_owned(), encode(auth, name, p)?))
        }
        if let Some(a) = live.filter(|a| !seen.contains(&a.key())) {
            files.push(("account".to_owned(), encode(&a, text(&a.label("")), p)?))
        }
        if files.is_empty() {
            return Err("暂无可导出的账号。".into());
        }
        let dir = tempfile::Builder::new()
            .prefix(&format!("Coding Auth-accounts-{date}-"))
            .tempdir_in(string(&choice["filePaths"][0])?)?;
        for (i, (label, s)) in files.iter().enumerate() {
            let safe = label
                .chars()
                .take(60)
                .map(|c| {
                    if c.is_control() || "<>:\"/\\|?*".contains(c) {
                        '_'
                    } else {
                        c
                    }
                })
                .collect::<String>();
            atomic(
                &dir.path().join(format!("{:03}-{safe}.codingauth", i + 1)),
                s,
            )?
        }
        let _ = dir.keep();
        Ok(json!({"canceled":false,"count":files.len()}))
    }
    pub fn select_files(&mut self) -> Result<V> {
        self.selection = None;
        let pick = self.dialog(
            "pick",
            json!([
                "files",
                self.tr("导入加密凭证", "Import encrypted credentials")
            ]),
        )?;
        if pick["canceled"] == true {
            return Ok(json!({"canceled":true}));
        }
        let paths = pick["filePaths"].as_array().ok_or("未选择文件。")?;
        if paths.is_empty() || paths.len() > 100 {
            return Err("一次最多选择 100 个凭证文件。".into());
        }
        let mut files = vec![];
        let mut names = vec![];
        for path in paths {
            let p = Path::new(string(path)?);
            let f = File::open(p)?;
            if !f.metadata()?.is_file() {
                return Err("请选择有效文件。".into());
            }
            files.push(
                String::from_utf8(limited(f, 1024 * 1024)?).map_err(|_| "迁移文件格式无效。")?,
            );
            names.push(p.file_name().and_then(|s| s.to_str()).unwrap_or(""))
        }
        let id = uuid();
        let result = json!({"canceled":false,"selectionId":id,"count":names.len(),"names":names});
        self.selection = Some(Selection { id, files });
        Ok(result)
    }
    pub fn import_files(&mut self, p: &str, id: &str) -> Result<V> {
        password(p)?;
        let files = &self
            .selection
            .as_ref()
            .filter(|s| s.id == id)
            .ok_or("请先选择要导入的凭证文件。")?
            .files;
        let mut unique = HashMap::new();
        let mut items = vec![];
        for s in files {
            let data = crypto::portable(false, &json!(s), p)?;
            let name = string(&data["displayName"])?;
            let raw = string(&data["auth"])?;
            if raw.len() > 256 * 1024 || name.encode_utf16().count() > 200 {
                return Err("迁移文件中的账号数据无效。".into());
            }
            let a = Auth::parse(raw.to_owned())?;
            if let Some(v) = unique.insert(a.key(), hash(raw)) {
                if v != hash(raw) {
                    return Err("同一账号包含不同凭证，请仅选择一份。".into());
                }
                continue;
            }
            items.push((a, name.to_owned()))
        }
        let path = self.store.home.join("auth.json");
        let original = read(&path)?;
        let current = original
            .clone()
            .map(Auth::parse)
            .transpose()?
            .map(|a| a.key());
        let mut batch = vec![];
        let mut skipped = 0;
        let mut updates = 0;
        let mut risks = 0;
        for (a, name) in items {
            let mut risk = false;
            if let Some(i) = self.store.find(&a.key()) {
                if current.as_ref() == Some(&a.key()) {
                    skipped += 1;
                    continue;
                }
                let id = self.store.rows()[i]["id"].clone();
                let prev = self.store.saved(text(&id))?;
                let before = time(&prev.parsed["last_refresh"]);
                let after = time(&a.parsed["last_refresh"]);
                risk =
                    prev.parsed["tokens"] != a.parsed["tokens"] && (before == 0 || after <= before);
                risks += usize::from(risk);
                updates += 1;
            }
            batch.push((a, name, false, risk))
        }
        if updates > 0
            && !self.confirm(
                self.tr("更新已保存的账号", "Update saved accounts"),
                &format!(
                    "{} {updates}\n{} {risks}",
                    self.tr("覆盖凭证", "Replace credentials"),
                    self.tr(
                        "较旧或无法确认新旧，需重新登录",
                        "Old or uncertain credentials requiring sign-in"
                    )
                ),
                self.tr("继续导入", "Continue import"),
            )?
        {
            return Ok(json!({"canceled":true}));
        }
        if read(&path)? != original {
            return Err("当前登录已改变，请重新导入。".into());
        }
        let n = batch.len();
        if n > 0 {
            self.store.save_batch(batch, false)?
        }
        self.selection = None;
        self.changed();
        Ok(
            json!({"canceled":false,"importedCount":n,"skippedCount":skipped,"alreadyActive":n==0&&skipped>0,"snapshot":self.state(false)}),
        )
    }
}
