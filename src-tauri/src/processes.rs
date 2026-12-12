use crate::{engine::Core, services, Result};
use serde_json::{json, Value as V};
use std::time::Duration;
#[cfg(target_os = "macos")]
fn running(name: &str) -> Result<bool> {
    match services::run(
        "run",
        &json!([
            "/usr/bin/pgrep",
            ["-u", unsafe { libc::getuid() }.to_string(), "-x", name],
            5000
        ]),
    ) {
        Ok(_) => Ok(true),
        Err(e) if e.exit_code == Some(1) => Ok(false),
        Err(e) => Err(e),
    }
}
#[cfg(windows)]
pub fn powershell(script: &str) -> Result<String> {
    Ok(crate::auth::text(&services::run("powershell", &json!([script]))?).to_owned())
}
#[cfg(windows)]
fn scan(script: &str) -> Result<Vec<V>> {
    let list: Vec<V> = serde_json::from_str(&powershell(script)?)?;
    if list.iter().any(|p| {
        p["id"].as_u64().unwrap_or(0) == 0
            || !matches!(
                crate::auth::text(&p["name"]).to_lowercase().as_str(),
                "codex.exe" | "chatgpt.exe"
            )
    }) {
        return Err("无法确认 Codex 进程。".into());
    }
    Ok(list)
}
impl Core {
    pub fn stopped(&self) -> Result<()> {
        if self.store.profile.isolated {
            return if cfg!(test) {
                Ok(())
            } else {
                Err("隔离环境禁止切换。".into())
            };
        }
        #[cfg(target_os = "macos")]
        let busy = running("Codex")? || running("ChatGPT")? || running("codex")?;
        #[cfg(windows)]
        let busy = !scan(concat!(
            include_str!("windows/writers.ps1"),
            include_str!("windows/conflicts.ps1")
        ))?
        .is_empty();
        if busy {
            return Err(
                "仍有 Codex 客户端运行，请关闭 Codex App 和 CLI 后重试，凭证尚未切换。".into(),
            );
        }
        Ok(())
    }
    pub fn stop_client(&mut self, _interactive: bool) -> Result<bool> {
        if self.login.busy() || self.store.profile.isolated {
            return Err("请先完成或取消面板中的账号登录，再切换或重启 Codex。".into());
        }
        #[cfg(target_os = "macos")]
        {
            self.client = None;
            for app in ["Codex", "ChatGPT"] {
                if running(app)? {
                    self.client.get_or_insert(app.into());
                    services::run(
                        "run",
                        &json!([
                            "/usr/bin/pkill",
                            [
                                "-TERM",
                                "-u",
                                unsafe { libc::getuid() }.to_string(),
                                "-x",
                                app
                            ],
                            5000
                        ]),
                    )?;
                }
            }
        }
        #[cfg(windows)]
        {
            use crate::auth::text;
            use base64::{engine::general_purpose::STANDARD as B64, Engine};
            let conflicts = scan(concat!(
                include_str!("windows/desktop.ps1"),
                include_str!("windows/conflicts.ps1")
            ))?;
            if !conflicts.is_empty() {
                if !_interactive
                    || !conflicts.iter().all(|r| {
                        text(&r["name"]).eq_ignore_ascii_case("codex.exe")
                            && std::path::Path::new(text(&r["path"])).is_absolute()
                            && text(&r["startedAt"]).parse::<u64>().is_ok()
                    })
                {
                    return Err("其他进程正在使用 Codex，请先关闭后重试。".into());
                }
                let detail = conflicts
                    .iter()
                    .map(|r| format!("PID {} · {}", r["id"], text(&r["path"])))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !self.confirm(
                    "结束这些进程会中断它们正在执行的任务。",
                    &detail,
                    "结束进程并切换",
                )? {
                    return Ok(false);
                }
                powershell(
                    &include_str!("windows/confirmed.ps1")
                        .replace("__APPROVED__", &B64.encode(serde_json::to_vec(&conflicts)?)),
                )?;
            }
            if !scan(concat!(
                include_str!("windows/desktop.ps1"),
                "if ($conflicts.Count -gt 0) { \n",
                include_str!("windows/conflicts.ps1"),
                "exit 0 }\n",
                include_str!("windows/stop.ps1")
            ))?
            .is_empty()
            {
                return Err("进程已变化，请重新确认。".into());
            }
        }
        self.wait_exit()?;
        Ok(true)
    }
    pub fn wait_exit(&self) -> Result<()> {
        for _ in 0..60 {
            if self.stopped().is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200))
        }
        self.stopped()
    }
    pub fn start_client(&self) -> Result<V> {
        if self.store.profile.isolated {
            return Err("隔离环境禁止启动 Codex。".into());
        }
        #[cfg(target_os = "macos")]
        {
            let first = self.client.as_deref().unwrap_or("Codex");
            for name in [first, if first == "Codex" { "ChatGPT" } else { "Codex" }] {
                if services::run("run", &json!(["/usr/bin/open", ["-a", name], 10000])).is_ok() {
                    return Ok(json!({"ok":true}));
                }
            }
            Err("无法启动 Codex App。".into())
        }
        #[cfg(windows)]
        {
            powershell(include_str!("windows/start.ps1"))?;
            Ok(json!({"ok":true}))
        }
    }
}
