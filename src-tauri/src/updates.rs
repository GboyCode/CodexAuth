use crate::{
    auth::text,
    services::{http, RELEASES},
    state::VERSION,
    Result,
};
use semver::Version;
use serde_json::{json, Value as V};
fn release(r: &V) -> Option<V> {
    if r["draft"] != false || r["prerelease"] != false {
        return None;
    }
    let tag = text(&r["tag_name"]);
    let number = if cfg!(windows) {
        tag.strip_prefix("capyswitch-v")
            .or_else(|| tag.strip_prefix('v'))
            .unwrap_or(tag)
    } else {
        tag.strip_prefix("macos-v")?
    };
    let version = Version::parse(number).ok()?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return None;
    }
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let file = if cfg!(windows) {
        format!("CapySwitch-Setup-{version}.exe")
    } else {
        format!("CapySwitch-{version}-{arch}.dmg")
    };
    let base = "https://github.com/GboyCode/CodexAuth/releases";
    let url = format!("{base}/download/{tag}/{file}");
    r["assets"].as_array()?.iter().find(|a| {
        a["name"] == file
            && a["browser_download_url"] == url
            && a["state"] == "uploaded"
            && a["size"].as_u64().is_some_and(|v| v > 0)
    })?;
    let cmp = version.cmp(&Version::parse(VERSION).ok()?) as i8;
    Some(
        json!({"ok":true,"latestVersion":number,"comparison":cmp,"release":format!("{base}/tag/{tag}"),"url":url}),
    )
}
pub fn check() -> Result<V> {
    for page in 1..=25 {
        let url = format!("{RELEASES}?per_page=10&page={page}");
        let res = http(
            &json!([url,"GET",{"User-Agent":"CapySwitch","Accept":"application/vnd.github+json"}]),
        )?;
        if res["status"] != 200 {
            return Err("GitHub 更新检查失败，请稍后重试。".into());
        }
        let data: V = serde_json::from_str(text(&res["text"]))?;
        let rows = data.as_array().ok_or("无效的更新信息。")?;
        if let Some(v) = rows.iter().find_map(release) {
            return Ok(v);
        }
        if rows.len() < 10 {
            break;
        }
    }
    Err("暂无适用于本机的安装包。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_exact_platform_release_and_asset() {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let (tag, file) = if cfg!(windows) {
            ("v3.4.5", "CapySwitch-Setup-3.4.5.exe".to_owned())
        } else {
            ("macos-v3.4.5", format!("CapySwitch-3.4.5-{arch}.dmg"))
        };
        let mut r = json!({"draft":false,"prerelease":false,"tag_name":tag,"assets":[{"state":"uploaded","size":12,"name":file,"browser_download_url":format!("https://github.com/GboyCode/CodexAuth/releases/download/{tag}/{file}")}]});
        assert_eq!(release(&r).unwrap()["latestVersion"], "3.4.5");
        if cfg!(windows) {
            let scoped = json!({"draft":false,"prerelease":false,"tag_name":"capyswitch-v3.4.5","assets":[{"state":"uploaded","size":12,"name":file,"browser_download_url":format!("https://github.com/GboyCode/CodexAuth/releases/download/capyswitch-v3.4.5/{file}")}]});
            assert_eq!(release(&scoped).unwrap()["latestVersion"], "3.4.5");
        }
        r["prerelease"] = json!(true);
        assert!(release(&r).is_none());
        r["prerelease"] = json!(false);
        r["assets"][0]["browser_download_url"] = json!("https://example.test/file");
        assert!(release(&r).is_none());
    }
}
