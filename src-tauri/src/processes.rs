#[cfg(target_os = "macos")]
use crate::services;
use crate::{engine::Core, Result};
use serde_json::{json, Value as V};
use std::time::Duration;
#[cfg(target_os = "macos")]
fn running(name: &str) -> Result<bool> {
    match services::run(&json!([
        "/usr/bin/pgrep",
        ["-u", unsafe { libc::getuid() }.to_string(), "-x", name],
        5000
    ])) {
        Ok(_) => Ok(true),
        Err(e) if e.exit_code == Some(1) => Ok(false),
        Err(e) => Err(e),
    }
}
impl Core {
    #[cfg(windows)]
    pub fn check_recovery_restart(&self) -> Result<()> {
        #[cfg(test)]
        if let Some(desktop) = &self.recovery.desktop {
            return if desktop.conflict.get() {
                Err(crate::Fail::new(
                    "RECOVERY_WAIT",
                    crate::win_client::EXTERNAL,
                ))
            } else {
                Ok(())
            };
        }
        crate::win_client::check_restart()
    }
    pub fn stopped(&self) -> Result<()> {
        #[cfg(all(test, windows))]
        if let Some(desktop) = &self.recovery.desktop {
            return if desktop.running.get() {
                Err("client running".into())
            } else {
                Ok(())
            };
        }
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
        let busy = crate::win_client::busy()?;
        if busy {
            return Err(
                "仍有 Codex 客户端运行，请关闭 Codex App 和 CLI 后重试，凭证尚未切换。".into(),
            );
        }
        Ok(())
    }
    pub fn stop_client(&mut self, _interactive: bool) -> Result<bool> {
        #[cfg(all(test, windows))]
        if let Some(desktop) = &self.recovery.desktop {
            if desktop.blocked_stop.get() {
                return Err(crate::Fail::new(
                    "RECOVERY_WAIT",
                    crate::win_client::EXTERNAL,
                ));
            }
            desktop.events.borrow_mut().push("close".to_owned());
            desktop.running.set(false);
            return Ok(true);
        }
        if self.login.busy() || self.store.profile.isolated {
            return Err("请先完成或取消面板中的账号登录，再切换或重启 Codex。".into());
        }
        #[cfg(target_os = "macos")]
        {
            self.client = None;
            for app in ["Codex", "ChatGPT"] {
                if running(app)? {
                    self.client.get_or_insert(app.into());
                    services::run(&json!([
                        "/usr/bin/pkill",
                        [
                            "-TERM",
                            "-u",
                            unsafe { libc::getuid() }.to_string(),
                            "-x",
                            app
                        ],
                        5000
                    ]))?;
                }
            }
        }
        #[cfg(windows)]
        if !crate::win_client::stop_client(self, _interactive)? {
            return Ok(false);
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
        #[cfg(all(test, windows))]
        if let Some(desktop) = &self.recovery.desktop {
            desktop.events.borrow_mut().push("start".to_owned());
            if desktop.failed_start.get() {
                return Err("simulated launch failure".into());
            }
            desktop.running.set(true);
            return Ok(json!({"ok":true}));
        }
        if self.store.profile.isolated {
            return Err("隔离环境禁止启动 Codex。".into());
        }
        #[cfg(target_os = "macos")]
        {
            let first = self.client.as_deref().unwrap_or("Codex");
            for name in [first, if first == "Codex" { "ChatGPT" } else { "Codex" }] {
                if services::run(&json!(["/usr/bin/open", ["-a", name], 10000])).is_ok() {
                    return Ok(json!({"ok":true}));
                }
            }
            Err("无法启动 Codex App。".into())
        }
        #[cfg(windows)]
        {
            crate::win_client::start()?;
            Ok(json!({"ok":true}))
        }
    }
}
