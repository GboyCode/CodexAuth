use crate::{auth::*, engine::Core, quota, store::config, Result};
use serde_json::{json, Value as V};
use std::fs;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const PLATFORM: &str = if cfg!(windows) { "win32" } else { "darwin" };
pub(crate) fn display_provider(settings: &V) -> &'static str {
    match settings["trayQuotaMode"].as_str() {
        Some("gravity") => "gravity",
        Some("codex") => "codex",
        _ if settings["lastProvider"] == "gravity" => "gravity",
        _ => "codex",
    }
}

impl Core {
    pub fn settings(&self) -> V {
        let mut s = self.store.index["settings"].clone();
        if !self.store.profile.isolated && !self.store.profile.verify {
            if let Ok(v) = self.ui("autostart", json!([])) {
                s["launchAtLogin"] =
                    json!(v["openAtLogin"] == true || v["status"] == "requires-approval");
                s["launchAtLoginStatus"] = v["status"].clone();
            }
        }
        s
    }
    pub fn update_settings(&mut self, mut patch: V) -> Result<()> {
        if let Some(enabled) = patch["launchAtLogin"].as_bool() {
            if self.store.profile.isolated {
                return Err("隔离模式不更改系统登录项。".into());
            }
            let result = self.ui("autostart", json!([enabled]))?;
            patch["launchAtLogin"] =
                json!(result["openAtLogin"] == true || result["status"] == "requires-approval")
        }
        if let Some(on) = patch["autoSwitchOnLimit"].as_bool() {
            if !on {
                patch["autoSwitchEnabledAt"] = V::Null
            } else if self.store.setting("autoSwitchOnLimit") != true {
                patch["autoSwitchEnabledAt"] = json!(ms())
            }
        }
        let invalidate = patch.get("autoResetOnWeeklyLimit").is_some()
            || patch.get("switchOnExhaustion").is_some()
            || patch["autoSwitchOnLimit"] == false;
        let gravity_cancel = patch["autoSwitchOnLimit"] == false;
        let gravity_re_enabled =
            patch["autoSwitchOnLimit"] == true && self.store.setting("autoSwitchOnLimit") != true;
        let gravity_refresh_now =
            patch["autoRefreshQuota"] == true && self.store.setting("autoRefreshQuota") == false;
        self.store.edit(|idx| {
            idx["settings"]
                .as_object_mut()
                .ok_or("无效设置")?
                .extend(patch.as_object().ok_or("无效设置")?.clone());
            Ok(())
        })?;
        if invalidate {
            self.invalidate()?
        }
        if gravity_cancel {
            let _ = self.cancel_gravity_countdown(false);
        }
        if gravity_re_enabled {
            self.gravity_auto.dismissed.clear();
            if self.store.setting("autoRefreshQuota") != false {
                self.gravity_auto.next_refresh = ms() + 1500;
            }
        }
        if gravity_refresh_now {
            self.gravity_auto.next_refresh = ms() + 1500;
        }
        Ok(())
    }
    fn public_row(&self, r: &V, k: &str) -> V {
        let mut v = select(
            r,
            &[
                "id",
                "displayName",
                "createdAt",
                "updatedAt",
                "lastRefresh",
                "accessTokenExpiresAt",
                "accessTokenExpired",
                "refreshTokenRotatedAt",
                "reauthReason",
                "reauthMarkedAt",
                "lastSyncedAt",
                "lastSwitchedAt",
                "quotaSnapshotUpdatedAt",
                "onlineQuotaStatus",
            ],
        );
        for f in [
            "email",
            "userId",
            "subject",
            "accountUserId",
            "chatgptUserId",
            "planType",
        ] {
            v[f] = r["identity"][f].clone()
        }
        v["isActive"] = json!(!k.is_empty() && key(&r["identity"]) == k);
        v["needsReauth"] = json!(r["needsReauth"] == true);
        let t = time(&r["accessTokenExpiresAt"]);
        if t > 0 {
            v["accessTokenExpired"] = json!(t <= ms())
        }
        v["quotaSnapshot"] = quota::public(r);
        v["nextQuotaCheck"] = self
            .schedule
            .next(r, self.store.setting("autoRefreshQuota") != false);
        v
    }
    pub fn state(&self, compact: bool) -> V {
        let s = &self.store;
        let path = s.home.join("auth.json");
        let live = s.current();
        let current = match &live {
            Ok(auth) => {
                let mut v = select(&auth.identity, &["email", "subject", "userId"]);
                v["exists"] = json!(true);
                v
            }
            Err(e) => json!({"exists":path.is_file(),"error":e.message}),
        };
        let k = key(&current);
        let accounts = s
            .rows()
            .iter()
            .map(|r| self.public_row(r, &k))
            .collect::<Vec<_>>();
        let settings = self.settings();
        let mut v = json!({"current":current,"accounts":accounts,"settings":settings});
        if compact {
            return v;
        }
        let raw = fs::read_to_string(s.home.join("config.toml")).unwrap_or_default();
        let synced = live.as_ref().is_ok_and(|a| {
            s.rows()
                .iter()
                .any(|r| r["authFingerprint"] == hash(&a.raw))
        });
        let recovery = self.recovery.status(s.setting("autoSwitchOnLimit") == true);
        let report = json!({"version":VERSION,"platform":PLATFORM,"accountCount":accounts.len(),"needsSignIn":accounts.iter().filter(|r|r["needsReauth"]==true).count(),
        "failedChecks":accounts.iter().filter(|r|r["onlineQuotaStatus"]["error"].is_string()).count(),"autoRefresh":settings["autoRefreshQuota"],"keepAlive":settings["tokenKeepAlive"],
        "lastKeepAliveCheck":self.schedule.keep_at,"recovery":recovery["state"],"lastScheduleSync":self.schedule.sync_at,"lastQuotaAttempt":self.schedule.attempt,"scheduleRetry":null,"rateLimitUntil":self.schedule.retry()});
        v["diagnostics"] = json!({"version":VERSION,"codexVersion":self.client_version,"fileCredentials":config(&raw).is_ok_and(|s|s==raw),
        "authRecognized":live.is_ok(),"authSynchronized":synced,"accountCount":accounts.len(),"recovery":s.index["recovery"],"mode":"quota-snapshots","report":report});
        v["platform"] = json!(PLATFORM);
        v["version"] = json!(VERSION);
        v["platformName"] = json!(if cfg!(windows) { "Windows" } else { "macOS" });
        v["credentialProtection"] = json!(if cfg!(windows) {
            "Windows DPAPI"
        } else {
            "macOS Keychain"
        });
        v["codexDir"] = json!(s.home);
        v["authPath"] = json!(path);
        v["storeRoot"] = json!(s.root);
        v["autoRecovery"] = recovery;
        v["accountLogin"] = self.login.status.clone();
        v["legacyCodexAuth"] = self.legacy_codexauth_info();
        v["showUpgrade"] =
            json!(!s.profile.isolated && s.index["codexAuthMigration"]["completed"] != true);
        v
    }
    pub fn dashboard(&self) -> V {
        let k = self.store.current().map(|a| a.key()).unwrap_or_default();
        let accounts = self
            .store
            .rows()
            .iter()
            .map(|r| {
                let mut v = self.public_row(r, &k);
                let mut row = select(
                    &v,
                    &[
                        "id",
                        "displayName",
                        "planType",
                        "isActive",
                        "lastSwitchedAt",
                        "onlineQuotaStatus",
                    ],
                );
                row["subscription"] = if r["subscription"]["activeUntil"].is_string() {
                    r["subscription"].clone()
                } else {
                    r["identity"]["subscription"].clone()
                };
                if v["quotaSnapshot"].is_object() {
                    v["quotaSnapshot"]["isCachedSnapshot"] = json!(v["isActive"] != true)
                }
                row["quotaSnapshot"] = v["quotaSnapshot"].take();
                row
            })
            .collect::<Vec<_>>();
        json!({"accounts":accounts,"checkedAt":now()})
    }
    pub(crate) fn tray_data(&self) -> V {
        let live = self.store.current().ok();
        let k = live.as_ref().map(Auth::key).unwrap_or_default();
        let current = self.store.find(&k).map(|i| &self.store.rows()[i]);
        let rows = self
            .store
            .rows()
            .iter()
            .map(|r| {
                json!({
                    "id": r["id"], "displayName": r["displayName"],
                    "isActive": !k.is_empty() && key(&r["identity"])==k
                })
            })
            .collect::<Vec<_>>();
        let settings = self.settings();
        let provider = display_provider(&settings);
        let mut gravity = self.gravity_menu().unwrap_or_default();
        let status = if provider == "gravity" {
            // Even if no Gemini snapshot is ready, never show Codex numbers
            // next to an Antigravity identity.
            json!({"name":gravity["name"], "quota":gravity["quota"], "issue":gravity["issue"]})
        } else {
            let name = current
                .map(|r| &r["displayName"])
                .or_else(|| live.as_ref().map(|a| &a.identity["email"]));
            let issue = current.and_then(|r| {
                if r["needsReauth"] == true {
                    Some("reauth")
                } else if r["onlineQuotaStatus"]["error"].is_string() {
                    Some("stale")
                } else {
                    None
                }
            });
            json!({"name":name, "quota":current.map(quota::public), "issue":issue})
        };
        json!({"accounts":rows, "gravity":gravity.get_mut("rows").map(V::take),
            "settings":settings,"provider":provider, "status":status})
    }

    pub fn menu(&self) -> Result<()> {
        if self.app.is_none() {
            return Ok(());
        }
        let data = self.tray_data();
        // A reset can occur even when the app has no visible windows or a
        // refresh is backing off. Redraw at expiry without issuing a query.
        let t = ms();
        let quota = &data["status"]["quota"];
        self.schedule.tray_expiry.set(
            ["session", "weekly"]
                .iter()
                .filter_map(|k| quota[*k]["resetsAt"].as_f64())
                .map(|s| (s * 1000.).ceil() as i64)
                .filter(|at| *at > t)
                .min()
                .unwrap_or(i64::MAX),
        );
        self.ui("tray", data)?;
        Ok(())
    }

    pub fn changed(&self) {
        let _ = self.ui("emit", json!(["*","state:changed",{"scope":"accounts"}]));
        let _ = self.menu();
    }
    pub fn reorder(&mut self, list: &V) -> Result<()> {
        let mut rows = vec![];
        let mut seen = std::collections::HashSet::new();
        for id in list.as_array().ok_or("排序无效。")? {
            if !seen.insert(text(id)) {
                return Err("账号列表已变更。".into());
            }
            rows.push(self.store.rows()[self.store.pos(text(id))?].clone())
        }
        if rows.len() != self.store.rows().len() {
            return Err("账号列表已变更。".into());
        }
        self.store.edit(|idx| {
            idx["accounts"] = V::Array(rows);
            Ok(())
        })
    }
}
