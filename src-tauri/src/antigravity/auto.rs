//! Background quota scheduling and depletion-triggered countdown auto-switch
//! for the shared Windows Antigravity account vault.
use super::vault::{UsageBucket, UsageError, UsageSnapshot, VaultAccount};
use crate::auth::ms;
use serde_json::Value as V;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

const MAX_DISMISSED: usize = 100;
const BASE_INTERVAL_MS: i64 = 1_800_000; // 30 min
const INTERVAL_JITTER_MS: i64 = 1_800_000; // +0..30 min => 30..60 min
const RESET_RECHECK_BASE_MS: i64 = 30_000;
const RESET_RECHECK_JITTER_MS: i64 = 60_000;
const INITIAL_DELAY_MS: i64 = 90_000;
const INITIAL_JITTER_MS: i64 = 60_000;

pub const WATCH_ROOT_ID: u64 = 3;
pub const WATCH_CONVERSATIONS_ID: u64 = 4;
pub const WATCH_RETRY_MS: i64 = 60_000;
const SELF_TRIGGER_GUARD_MS: i64 = 3_000;
const ACTIVITY_MAX_WAIT_CAP_MS: i64 = 30_000;
const DEPLETED_COOLDOWN_MS: i64 = 180_000;
const DEPLETED_DEBOUNCE_MS: i64 = 12_000;
const CRITICAL_COOLDOWN_MS: i64 = 20_000;
const CRITICAL_DEBOUNCE_MS: i64 = 6_000;
const LOW_COOLDOWN_MS: i64 = 45_000;
const LOW_DEBOUNCE_MS: i64 = 8_000;
const NORMAL_COOLDOWN_MS: i64 = 90_000;
const NORMAL_DEBOUNCE_MS: i64 = 10_000;
const FAILURE_BACKOFF_BASE_MS: i64 = 120_000; // 2m -> 4m -> 8m -> 16m -> 30m cap
const FAILURE_BACKOFF_MAX_MS: i64 = 1_800_000;
const MAX_FAIL_STREAK: u32 = 5;
const BACKUP_INTERVAL_MS: i64 = 3_600_000; // 1h
const BACKUP_JITTER_MS: i64 = 3_600_000; // +0..1h => 1..2h staggered
const BACKUP_INITIAL_DELAY_MS: i64 = 180_000; // 3 min
const BACKUP_INITIAL_JITTER_MS: i64 = 60_000;
const BACKUP_SPACING_MS: i64 = 300_000; // >= 5 min between different backups
const BACKUP_FAILURE_RETRY_MS: i64 = 3_600_000; // 1h retry on backup failure
pub const BACKUP_SCAN_INTERVAL_MS: i64 = 30_000;

pub struct GravityWarning {
    pub source_id: String,
    pub source_digest: String,
    pub target_id: String,
    pub depletion_key: String,
    pub details: V,
    pub deadline: Option<Instant>,
    pub last: i64,
}

pub struct Verification {
    pub source: String,
    pub tried: HashSet<String>,
    started: Instant,
}

impl Verification {
    pub fn new(source: &str) -> Self {
        Self {
            source: source.to_owned(),
            tried: HashSet::new(),
            started: Instant::now(),
        }
    }

    pub fn expired(&self) -> bool {
        self.started.elapsed().as_secs() >= 45
    }
}

pub struct GravityAuto {
    pub next_refresh: i64,
    pub next_identity_check: i64,
    pub last_usage_at: i64,
    pub activity_first: Option<i64>,
    pub activity_due: Option<i64>,
    pub fail_streak: u32,
    pub backoff_until: i64,
    pub watch_root_started: bool,
    pub watch_conv_started: bool,
    pub next_watch_probe: i64,
    pub probes_cleaned: bool,
    pub backup_due: HashMap<String, i64>,
    pub next_backup_scan: i64,
    pub cached_usage: Option<UsageSnapshot>,
    pub dismissed: Vec<String>,
    pub warning: Option<GravityWarning>,
    pub verifying: Option<Verification>,
    pub pending_refresh: Option<String>,
    // Public identity only. No raw credential survives a quota job here.
    pub current: Option<V>,
}

impl GravityAuto {
    pub fn new() -> Self {
        let t = ms();
        Self {
            next_identity_check: t + 60_000,
            next_refresh: t + INITIAL_DELAY_MS + jitter(INITIAL_JITTER_MS),
            last_usage_at: 0,
            activity_first: None,
            activity_due: None,
            fail_streak: 0,
            backoff_until: 0,
            watch_root_started: false,
            watch_conv_started: false,
            next_watch_probe: 0,
            probes_cleaned: false,
            backup_due: HashMap::new(),
            next_backup_scan: t + BACKUP_SCAN_INTERVAL_MS,
            cached_usage: None,
            dismissed: Vec::new(),
            warning: None,
            verifying: None,
            pending_refresh: None,
            current: None,
        }
    }

    pub fn active_id(&self) -> Option<&str> {
        self.current.as_ref()?["matchedAccountId"].as_str()
    }

    pub fn counting(&self) -> bool {
        self.warning.is_some()
    }

    pub fn note_activity(&mut self, now_ms: i64, debounce_ms: i64, usage_in_flight: bool) -> bool {
        if usage_in_flight
            || (self.last_usage_at > 0
                && now_ms < self.last_usage_at.saturating_add(SELF_TRIGGER_GUARD_MS))
        {
            return false;
        }
        self.activity_first.get_or_insert(now_ms);
        let due = now_ms.saturating_add(debounce_ms.max(0));
        self.activity_due = Some(self.activity_due.map_or(due, |prev| prev.max(due)));
        true
    }

    pub fn clear_activity(&mut self) {
        self.activity_first = None;
        self.activity_due = None;
    }

    pub fn reset_backoff(&mut self) {
        self.fail_streak = 0;
        self.backoff_until = 0;
    }

    pub fn activity_ready(&self, now_ms: i64, cooldown_ms: i64) -> bool {
        if now_ms < self.backoff_until {
            return false;
        }
        let (Some(first), Some(due)) = (self.activity_first, self.activity_due) else {
            return false;
        };
        let max_wait = first.saturating_add(cooldown_ms.min(ACTIVITY_MAX_WAIT_CAP_MS));
        let trigger_at = due.min(max_wait);
        let earliest = if self.last_usage_at > 0 {
            self.last_usage_at.saturating_add(cooldown_ms)
        } else {
            0
        };
        now_ms >= trigger_at.max(earliest)
    }

    pub fn record_success(&mut self, now_ms: i64) {
        self.last_usage_at = now_ms;
        self.fail_streak = 0;
        self.backoff_until = 0;
    }

    pub fn record_failure(&mut self, now_ms: i64) {
        self.last_usage_at = now_ms;
        self.fail_streak = self.fail_streak.saturating_add(1).min(MAX_FAIL_STREAK);
        let shift = self.fail_streak.saturating_sub(1);
        let delay = FAILURE_BACKOFF_BASE_MS
            .saturating_mul(1_i64 << shift)
            .min(FAILURE_BACKOFF_MAX_MS);
        self.backoff_until = now_ms.saturating_add(delay);
        // A failed scheduled probe already advanced the regular cadence.
        // Retry at the backoff deadline, not another full interval later.
        self.next_refresh = self.next_refresh.min(self.backoff_until);
        self.clear_activity();
    }

    /// Schedules the next background quota check for a non-active saved account
    /// (1-2h staggered with >= 5m spacing between accounts, or 30-90s after a
    /// pending reset timestamp if sooner).
    pub fn schedule_backup(
        &mut self,
        account: &VaultAccount,
        now_ms: i64,
        initial: bool,
        jitter_fn: impl Fn(i64) -> i64,
    ) {
        let mut next = now_ms + BACKUP_INTERVAL_MS + jitter_fn(BACKUP_JITTER_MS);
        let stale = account
            .usage
            .as_ref()
            .is_none_or(|u| now_ms.saturating_sub(u.checked_at) >= BACKUP_INTERVAL_MS);
        if initial && stale {
            next = now_ms + BACKUP_INITIAL_DELAY_MS + jitter_fn(BACKUP_INITIAL_JITTER_MS);
        }
        if let Some(ref snapshot) = account.usage {
            let (session, weekly) = gemini_buckets(snapshot);
            for bucket in [session, weekly].into_iter().flatten() {
                if let Some(reset_at) = bucket.resets_at {
                    if reset_at > now_ms && bucket.used_percent > 0.0 {
                        next = next.min(
                            reset_at + RESET_RECHECK_BASE_MS + jitter_fn(RESET_RECHECK_JITTER_MS),
                        );
                    }
                }
            }
        }
        let mut existing: Vec<i64> = self
            .backup_due
            .iter()
            .filter(|(k, _)| k.as_str() != account.id.as_str())
            .map(|(_, &due)| due)
            .collect();
        existing.sort_unstable();
        for at in existing {
            if (at - next).abs() < BACKUP_SPACING_MS {
                next = at + BACKUP_SPACING_MS + jitter_fn(5_000);
            }
        }
        self.backup_due.insert(account.id.clone(), next);
    }

    pub fn defer_backup_failure(&mut self, account_id: &str, now_ms: i64) {
        self.backup_due
            .insert(account_id.to_owned(), now_ms + BACKUP_FAILURE_RETRY_MS);
    }

    /// Reconciles `backup_due` against the current vault and returns the next non-active
    /// account ID that is due for a staggered background refresh, if any.
    pub fn next_due_backup(
        &mut self,
        accounts: &[VaultAccount],
        active_id: Option<&str>,
        now_ms: i64,
        jitter_fn: impl Fn(i64) -> i64,
    ) -> Option<String> {
        let valid: HashSet<&str> = accounts
            .iter()
            .map(|a| a.id.as_str())
            .filter(|id| Some(*id) != active_id)
            .collect();
        self.backup_due.retain(|id, _| valid.contains(id.as_str()));
        for account in accounts {
            if Some(account.id.as_str()) == active_id {
                continue;
            }
            if !self.backup_due.contains_key(&account.id) {
                self.schedule_backup(account, now_ms, true, &jitter_fn);
            }
        }
        accounts
            .iter()
            .filter(|a| {
                Some(a.id.as_str()) != active_id && a.usage_error != Some(UsageError::InvalidGrant)
            })
            .filter_map(|a| {
                self.backup_due
                    .get(&a.id)
                    .copied()
                    .filter(|&due| due <= now_ms)
                    .map(|due| (due, a.id.clone()))
            })
            .min_by_key(|(due, _)| *due)
            .map(|(_, id)| id)
    }

    pub fn dismiss(&mut self, key: String) {
        if !self.dismissed.iter().any(|existing| existing == &key) {
            self.dismissed.push(key);
            if self.dismissed.len() > MAX_DISMISSED {
                let excess = self.dismissed.len() - MAX_DISMISSED;
                self.dismissed.drain(..excess);
            }
        }
    }

    pub fn is_dismissed(&self, key: &str) -> bool {
        self.dismissed.iter().any(|existing| existing == key)
    }

    /// Clears fallback `*:current` dismissal keys once a bucket genuinely recovers above 2%.
    pub fn reconcile_recovery(&mut self, account_id: &str, usage: &UsageSnapshot, now_ms: i64) {
        let (session, weekly) = gemini_buckets(usage);
        for bucket in [session, weekly].into_iter().flatten() {
            let recovered =
                bucket.remaining_percent > 2.0 || bucket.resets_at.is_some_and(|r| r <= now_ms);
            if recovered {
                let fallback_key = format!("{account_id}:{}:current", bucket.id);
                self.dismissed.retain(|k| k != &fallback_key);
            }
        }
    }
}

pub fn jitter(range: i64) -> i64 {
    if range <= 0 {
        return 0;
    }
    (uuid::Uuid::new_v4().as_u128() % range as u128) as i64
}

fn is_gemini_group(group: &str) -> bool {
    let trimmed = group.trim();
    let lower = trimmed.to_ascii_lowercase();
    lower == "gemini"
        || lower
            .strip_prefix("gemini")
            .is_some_and(|rest| rest.starts_with(|c: char| !c.is_ascii_alphanumeric()))
}

fn find_gemini_bucket<'a>(usage: &'a UsageSnapshot, window: &str) -> Option<&'a UsageBucket> {
    let exact_id = format!("gemini-{window}");
    usage
        .buckets
        .iter()
        .find(|b| b.id == exact_id)
        .or_else(|| {
            usage.buckets.iter().find(|b| {
                is_gemini_group(&b.group) && b.window == window && !b.id.starts_with("3p-")
            })
        })
        .filter(|b| b.remaining_percent.is_finite())
}

/// Returns the `(5h, weekly)` Gemini quota buckets matching `src/ui/shared/meters.mjs`.
pub fn gemini_buckets(usage: &UsageSnapshot) -> (Option<&UsageBucket>, Option<&UsageBucket>) {
    (
        find_gemini_bucket(usage, "5h"),
        find_gemini_bucket(usage, "weekly"),
    )
}

/// Returns `true` when an OS file watcher event under `%USERPROFILE%\.gemini\antigravity`
/// represents an Antigravity conversation write rather than read-only SQLite metadata.
pub fn is_activity_path(watch_id: u64, rel_path: &str) -> bool {
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    match watch_id {
        WATCH_ROOT_ID => matches!(
            lower.as_str(),
            "conversation_summaries.db"
                | "conversation_summaries.db-wal"
                | "conversation_summaries.db-journal"
                | "agyhub_summaries_proto.pb"
        ),
        WATCH_CONVERSATIONS_ID => {
            lower.ends_with(".db")
                || lower.ends_with(".db-wal")
                || lower.ends_with(".db-journal")
                || lower.ends_with(".pb")
        }
        _ => false,
    }
}

/// Computes `(cooldown_ms, debounce_ms)` for activity-driven `agy usage` refreshes.
/// Adapts from 90s (plenty of quota) down to 20s (approaching 0%) while backing off to 3 min
/// once an active bucket is already confirmed depleted before its reset time.
pub fn activity_cadence(
    usage: Option<&UsageSnapshot>,
    auto_switch_enabled: bool,
    now_ms: i64,
) -> (i64, i64) {
    let Some(snapshot) = usage else {
        return (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS);
    };
    let (session, weekly) = gemini_buckets(snapshot);
    let mut min_rem: Option<f64> = None;
    let mut active_depleted = false;
    for bucket in [session, weekly].into_iter().flatten() {
        if bucket.remaining_percent <= 0.5 && bucket_still_active(bucket, now_ms) {
            active_depleted = true;
        }
        if let Some(rem) = effective_remaining(Some(bucket), now_ms) {
            min_rem = Some(min_rem.map_or(rem, |prev| prev.min(rem)));
        }
    }
    if active_depleted {
        return (DEPLETED_COOLDOWN_MS, DEPLETED_DEBOUNCE_MS);
    }
    let Some(rem) = min_rem else {
        return (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS);
    };
    let critical_threshold = if auto_switch_enabled { 25.0 } else { 20.0 };
    if rem <= critical_threshold {
        (CRITICAL_COOLDOWN_MS, CRITICAL_DEBOUNCE_MS)
    } else if rem <= 40.0 {
        (LOW_COOLDOWN_MS, LOW_DEBOUNCE_MS)
    } else {
        (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS)
    }
}

/// Computes the next background `agy usage` timestamp (30-60 min staggered, or
/// 30-90s after an active window's `resets_at` if sooner).
pub fn next_refresh_at(
    usage: Option<&UsageSnapshot>,
    now_ms: i64,
    jitter_fn: impl Fn(i64) -> i64,
) -> i64 {
    let mut next = now_ms + BASE_INTERVAL_MS + jitter_fn(INTERVAL_JITTER_MS);
    if let Some(snapshot) = usage {
        let (session, weekly) = gemini_buckets(snapshot);
        for bucket in [session, weekly].into_iter().flatten() {
            if let Some(reset_at) = bucket.resets_at {
                if reset_at > now_ms && bucket.used_percent > 0.0 {
                    next = next
                        .min(reset_at + RESET_RECHECK_BASE_MS + jitter_fn(RESET_RECHECK_JITTER_MS));
                }
            }
        }
    }
    next
}

fn bucket_still_active(bucket: &UsageBucket, now_ms: i64) -> bool {
    bucket.resets_at.is_none_or(|r| r > now_ms)
}

/// Returns a stable depletion key when the active Antigravity account's Gemini
/// 5h or weekly bucket is at 0% remaining and has not yet passed its reset time.
pub fn active_depletion_key(
    account_id: &str,
    usage: &UsageSnapshot,
    now_ms: i64,
) -> Option<String> {
    let (session, weekly) = gemini_buckets(usage);
    // Prefer weekly key if both are depleted so the key stays stable across 5h rolls.
    for bucket in [weekly, session].into_iter().flatten() {
        if bucket.remaining_percent <= 0.5 && bucket_still_active(bucket, now_ms) {
            return Some(match bucket.resets_at {
                Some(reset_at) => format!("{account_id}:{}:{reset_at}", bucket.id),
                None => format!("{account_id}:{}:current", bucket.id),
            });
        }
    }
    None
}

/// Returns `true` when a backup account's cached Gemini quota is known to be depleted
/// (<= 2% remaining on an active window that has not passed its reset timestamp).
pub fn is_candidate_depleted(account: &VaultAccount, now_ms: i64) -> bool {
    let Some(ref usage) = account.usage else {
        return false;
    };
    let (session, weekly) = gemini_buckets(usage);
    [session, weekly]
        .into_iter()
        .flatten()
        .any(|bucket| bucket.remaining_percent <= 2.0 && bucket_still_active(bucket, now_ms))
}

pub fn verified_candidate(account: &VaultAccount, now: i64, max_age: i64) -> bool {
    let Some(usage) = account.usage.as_ref() else {
        return false;
    };
    if account.usage_error.is_some()
        || !(0..=max_age).contains(&now.saturating_sub(usage.checked_at))
        || is_candidate_depleted(account, now)
    {
        return false;
    }
    let (session, weekly) = gemini_buckets(usage);
    [session, weekly]
        .into_iter()
        .flatten()
        .any(|b| bucket_still_active(b, now) && b.remaining_percent > 2.)
}

fn effective_remaining(bucket: Option<&UsageBucket>, now_ms: i64) -> Option<f64> {
    let b = bucket?;
    if b.resets_at.is_some_and(|r| r <= now_ms) {
        None
    } else {
        Some(b.remaining_percent.clamp(0.0, 100.0))
    }
}

/// Picks the best cached backup Antigravity account to switch to:
/// 1. Skips `source_id` and any account whose cached Gemini quota is depleted.
/// 2. Prefers accounts with known available cached Gemini quota over unchecked accounts.
/// 3. Among known-available accounts, prefers higher minimum remaining quota, then higher
///    5h remaining quota, then earlier upcoming reset time.
pub fn select_candidate<'a>(
    accounts: &'a [VaultAccount],
    round: &Verification,
    now_ms: i64,
) -> Option<&'a VaultAccount> {
    let mut ranked = Vec::new();
    for (index, account) in accounts.iter().enumerate() {
        if account.id == round.source
            || round.tried.contains(&account.id)
            || account.usage_error == Some(UsageError::InvalidGrant)
            || is_candidate_depleted(account, now_ms)
        {
            continue;
        }
        let (has_known, min_rem, session_rem, soonest_reset) = match account.usage.as_ref() {
            Some(usage) => {
                let (session, weekly) = gemini_buckets(usage);
                let s_rem = effective_remaining(session, now_ms);
                let w_rem = effective_remaining(weekly, now_ms);
                let known = s_rem.is_some() || w_rem.is_some();
                let min_r = match (s_rem, w_rem) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) | (None, Some(a)) => a,
                    (None, None) => -1.0,
                };
                let soonest = [session, weekly]
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b.resets_at.filter(|r| *r > now_ms))
                    .min()
                    .unwrap_or(i64::MAX);
                (
                    known,
                    min_r.round() as i64,
                    s_rem.unwrap_or(min_r).round() as i64,
                    soonest,
                )
            }
            None => (false, -1, -1, i64::MAX),
        };
        ranked.push((
            (account.usage_error.is_none(), has_known),
            min_rem,
            session_rem,
            soonest_reset,
            index,
            account,
        ));
    }

    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
            .then_with(|| a.4.cmp(&b.4))
    });
    ranked.first().map(|item| item.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(id: &str, window: &str, remaining: f64, resets_at: Option<i64>) -> UsageBucket {
        UsageBucket {
            id: id.to_owned(),
            group: "Gemini Models".to_owned(),
            name: id.to_owned(),
            window: window.to_owned(),
            used_percent: 100.0 - remaining,
            remaining_percent: remaining,
            resets_at,
        }
    }

    #[test]
    fn tray_uses_only_gemini_windows_and_converts_reset_times() {
        let mut other = bucket("third-party-5h", "5h", 10., None);
        other.group = "Third party".into();
        let mut snapshot = UsageSnapshot {
            checked_at: 1_800_000_000_000,
            buckets: vec![
                other,
                bucket("gemini-weekly", "weekly", 84., Some(1_800_000_001_500)),
            ],
            summary: None,
        };
        let quota = crate::engine::Core::gravity_tray_quota(&snapshot);
        assert!(quota["session"].is_null());
        assert_eq!(quota["weekly"]["usedPercent"], 16.);
        assert_eq!(quota["weekly"]["resetsAt"], 1_800_000_001.5);
        snapshot.buckets.push(bucket("gemini-5h", "5h", 100., None));
        let quota = crate::engine::Core::gravity_tray_quota(&snapshot);
        assert_eq!(quota["session"]["usedPercent"], 0.);
        assert!(quota["session"]["resetsAt"].is_null());
    }

    fn account(id: &str, usage: Option<UsageSnapshot>) -> VaultAccount {
        VaultAccount {
            id: id.to_owned(),
            display_name: id.to_owned(),
            email: Some(format!("{id}@example.com")),
            subject: Some(id.to_owned()),
            auth_method: "oauth".to_owned(),
            tier: Some("Pro".to_owned()),
            tier_checked_at: None,
            digest: id.to_owned(),
            content_hash: None,
            native_baseline: None,
            native_digest: None,
            credentials_enc: String::new(),
            created_at: 1,
            updated_at: 1,
            usage,
            usage_error: None,
        }
    }

    #[test]
    fn next_refresh_at_uses_30_to_60m_and_respects_reset_window() {
        let now = 1_000_000;
        let base = next_refresh_at(None, now, |_| 600_000);
        assert_eq!(base, now + 1_800_000 + 600_000);

        let soon_reset = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 40.0, Some(now + 300_000))],
            summary: None,
        };
        let planned = next_refresh_at(
            Some(&soon_reset),
            now,
            |r| if r == 60_000 { 15_000 } else { 0 },
        );
        assert_eq!(planned, now + 300_000 + 30_000 + 15_000);
    }

    #[test]
    fn active_depletion_key_detects_zero_remaining_and_ignores_past_resets() {
        let now = 5_000_000;
        let depleted = UsageSnapshot {
            checked_at: now,
            buckets: vec![
                bucket("gemini-5h", "5h", 0.0, Some(now + 600_000)),
                bucket("gemini-weekly", "weekly", 80.0, Some(now + 86_400_000)),
            ],
            summary: None,
        };
        assert_eq!(
            active_depletion_key("ag-1", &depleted, now).as_deref(),
            Some("ag-1:gemini-5h:5600000")
        );

        let expired_reset = UsageSnapshot {
            checked_at: now - 10_000,
            buckets: vec![bucket("gemini-5h", "5h", 0.0, Some(now - 1_000))],
            summary: None,
        };
        assert_eq!(active_depletion_key("ag-1", &expired_reset, now), None);

        let still_ok = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 5.0, Some(now + 600_000))],
            summary: None,
        };
        assert_eq!(active_depletion_key("ag-1", &still_ok, now), None);
    }

    #[test]
    fn select_candidate_skips_depleted_prefers_known_available_and_falls_back_to_unchecked() {
        let now = 10_000_000;
        let src = account(
            "src",
            Some(UsageSnapshot {
                checked_at: now,
                buckets: vec![bucket("gemini-5h", "5h", 0.0, Some(now + 100_000))],
                summary: None,
            }),
        );
        let depleted = account(
            "depleted",
            Some(UsageSnapshot {
                checked_at: now,
                buckets: vec![bucket("gemini-weekly", "weekly", 1.0, Some(now + 100_000))],
                summary: None,
            }),
        );
        let unchecked = account("unchecked", None);
        let lower = account(
            "lower",
            Some(UsageSnapshot {
                checked_at: now,
                buckets: vec![
                    bucket("gemini-5h", "5h", 50.0, Some(now + 500_000)),
                    bucket("gemini-weekly", "weekly", 60.0, Some(now + 900_000)),
                ],
                summary: None,
            }),
        );
        let higher = account(
            "higher",
            Some(UsageSnapshot {
                checked_at: now,
                buckets: vec![
                    bucket("gemini-5h", "5h", 90.0, Some(now + 500_000)),
                    bucket("gemini-weekly", "weekly", 85.0, Some(now + 900_000)),
                ],
                summary: None,
            }),
        );

        let all = [
            src.clone(),
            depleted.clone(),
            unchecked.clone(),
            lower,
            higher,
        ];
        assert!(!verified_candidate(&all[1], now, 60000));
        assert!(!verified_candidate(&all[2], now, 60000));
        assert!(verified_candidate(&all[4], now, 60000));
        assert!(!verified_candidate(&all[4], now + 60001, 60000));
        let mut round = Verification::new("src");
        let picked = select_candidate(&all, &round, now);
        assert_eq!(picked.map(|a| a.id.as_str()), Some("higher"));

        round.tried.insert("higher".into());
        assert_eq!(select_candidate(&all, &round, now).unwrap().id, "lower");
        let mut stale = all.clone();
        stale[4].usage_error = Some(UsageError::Stale);
        assert_eq!(
            select_candidate(&stale, &Verification::new("src"), now)
                .unwrap()
                .id,
            "lower"
        );
        stale[3].usage_error = Some(UsageError::InvalidGrant);
        assert_eq!(
            select_candidate(&stale, &round, now).unwrap().id,
            "unchecked"
        );

        // Falls back to unchecked when only depleted + unchecked remain.
        let remaining = [src, depleted, unchecked];
        let fallback = select_candidate(&remaining, &round, now);
        assert_eq!(fallback.map(|a| a.id.as_str()), Some("unchecked"));
    }

    #[test]
    fn dismissed_keys_deduplicate_and_cap() {
        let mut auto = GravityAuto::new();
        auto.dismiss("k1".into());
        auto.dismiss("k1".into());
        assert_eq!(auto.dismissed.len(), 1);
        assert!(auto.is_dismissed("k1"));
        for i in 0..120 {
            auto.dismiss(format!("key-{i}"));
        }
        assert_eq!(auto.dismissed.len(), MAX_DISMISSED);
        assert!(!auto.is_dismissed("k1"));
        assert!(auto.is_dismissed("key-119"));
    }

    #[test]
    fn no_reset_depletion_stays_dismissed_until_quota_recovers() {
        let now = 8_000_000;
        let first = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 0.0, None)],
            summary: None,
        };
        let second = UsageSnapshot {
            checked_at: now + 1_800_000,
            buckets: vec![bucket("gemini-5h", "5h", 0.0, None)],
            summary: None,
        };
        let key1 = active_depletion_key("ag-1", &first, now).unwrap();
        let key2 = active_depletion_key("ag-1", &second, now + 1_800_000).unwrap();
        assert_eq!(key1, "ag-1:gemini-5h:current");
        assert_eq!(key1, key2);

        let mut auto = GravityAuto::new();
        auto.dismiss(key1);
        assert!(auto.is_dismissed(&key2));

        let recovered = UsageSnapshot {
            checked_at: now + 3_600_000,
            buckets: vec![bucket("gemini-5h", "5h", 80.0, None)],
            summary: None,
        };
        auto.reconcile_recovery("ag-1", &recovered, now + 3_600_000);
        assert!(!auto.is_dismissed(&key2));
    }

    #[test]
    fn activity_path_filter_matches_conversation_writes_and_ignores_shm() {
        assert!(is_activity_path(WATCH_ROOT_ID, "conversation_summaries.db"));
        assert!(is_activity_path(
            WATCH_ROOT_ID,
            "CONVERSATION_SUMMARIES.DB-WAL"
        ));
        assert!(is_activity_path(WATCH_ROOT_ID, "agyhub_summaries_proto.pb"));
        assert!(!is_activity_path(WATCH_ROOT_ID, "antigravity_state.pbtxt"));
        assert!(!is_activity_path(WATCH_ROOT_ID, "installation_id"));

        assert!(is_activity_path(
            WATCH_CONVERSATIONS_ID,
            "1470e3aa-739a.db-wal"
        ));
        assert!(is_activity_path(WATCH_CONVERSATIONS_ID, "abc.db"));
        assert!(is_activity_path(WATCH_CONVERSATIONS_ID, "legacy.pb"));
        assert!(!is_activity_path(
            WATCH_CONVERSATIONS_ID,
            "1470e3aa-739a.db-shm"
        ));
        assert!(!is_activity_path(WATCH_CONVERSATIONS_ID, ""));
    }

    #[test]
    fn activity_cadence_accelerates_as_quota_drops_and_backs_off_when_depleted() {
        let now = 20_000_000;
        assert_eq!(
            activity_cadence(None, false, now),
            (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS)
        );

        let plenty = UsageSnapshot {
            checked_at: now,
            buckets: vec![
                bucket("gemini-5h", "5h", 80.0, Some(now + 600_000)),
                bucket("gemini-weekly", "weekly", 60.0, Some(now + 86_400_000)),
            ],
            summary: None,
        };
        assert_eq!(
            activity_cadence(Some(&plenty), true, now),
            (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS)
        );

        let low = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 35.0, Some(now + 600_000))],
            summary: None,
        };
        assert_eq!(
            activity_cadence(Some(&low), true, now),
            (LOW_COOLDOWN_MS, LOW_DEBOUNCE_MS)
        );

        // 25% enters critical cadence when auto-switch is enabled, low otherwise.
        let near_critical = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 25.0, Some(now + 600_000))],
            summary: None,
        };
        assert_eq!(
            activity_cadence(Some(&near_critical), false, now),
            (LOW_COOLDOWN_MS, LOW_DEBOUNCE_MS)
        );
        assert_eq!(
            activity_cadence(Some(&near_critical), true, now),
            (CRITICAL_COOLDOWN_MS, CRITICAL_DEBOUNCE_MS)
        );

        // Already confirmed 0% before reset backs off to 3m to avoid polling spam.
        let depleted = UsageSnapshot {
            checked_at: now,
            buckets: vec![bucket("gemini-5h", "5h", 0.0, Some(now + 600_000))],
            summary: None,
        };
        assert_eq!(
            activity_cadence(Some(&depleted), true, now),
            (DEPLETED_COOLDOWN_MS, DEPLETED_DEBOUNCE_MS)
        );

        // Past reset time treats cached 0% as recovered (normal cadence, fires on debounce).
        let past_reset = UsageSnapshot {
            checked_at: now - 10_000,
            buckets: vec![bucket("gemini-5h", "5h", 0.0, Some(now - 1_000))],
            summary: None,
        };
        assert_eq!(
            activity_cadence(Some(&past_reset), true, now),
            (NORMAL_COOLDOWN_MS, NORMAL_DEBOUNCE_MS)
        );
    }

    #[test]
    fn activity_debounce_guards_self_triggers_prevents_starvation_and_backs_off() {
        let mut auto = GravityAuto::new();
        let t0 = 50_000_000;

        // Ignored while a usage refresh is in flight.
        assert!(!auto.note_activity(t0, CRITICAL_DEBOUNCE_MS, true));
        assert!(!auto.activity_ready(t0 + 60_000, CRITICAL_COOLDOWN_MS));

        // Ignored within 3s self-trigger guard after a refresh completes.
        auto.record_success(t0);
        assert!(!auto.note_activity(t0 + 2_500, CRITICAL_DEBOUNCE_MS, false));

        // Continuous writes cannot starve beyond max_wait (20s for critical).
        assert!(auto.note_activity(t0 + 4_000, CRITICAL_DEBOUNCE_MS, false));
        assert!(auto.note_activity(t0 + 9_000, CRITICAL_DEBOUNCE_MS, false));
        assert!(auto.note_activity(t0 + 14_000, CRITICAL_DEBOUNCE_MS, false));
        assert!(auto.note_activity(t0 + 19_000, CRITICAL_DEBOUNCE_MS, false));
        assert!(auto.note_activity(t0 + 23_000, CRITICAL_DEBOUNCE_MS, false));
        // Still blocked before first + 20s (= t0 + 24s).
        assert!(!auto.activity_ready(t0 + 23_500, CRITICAL_COOLDOWN_MS));
        // Ready at t0 + 24s (both max_wait and last_usage_at + 20s satisfied).
        assert!(auto.activity_ready(t0 + 24_000, CRITICAL_COOLDOWN_MS));

        // Failure triggers exponential backoff: 2m, 4m, 8m, 16m, 30m cap.
        auto.next_refresh = t0 + 3_600_000;
        auto.record_failure(t0 + 25_000);
        assert_eq!(auto.next_refresh, auto.backoff_until);
        assert_eq!(auto.fail_streak, 1);
        assert_eq!(auto.backoff_until, t0 + 25_000 + 120_000);
        assert!(auto.note_activity(t0 + 30_000, CRITICAL_DEBOUNCE_MS, false));
        assert!(!auto.activity_ready(t0 + 140_000, CRITICAL_COOLDOWN_MS));
        assert!(auto.activity_ready(t0 + 145_000, CRITICAL_COOLDOWN_MS));

        auto.record_failure(t0 + 145_000);
        assert_eq!(auto.backoff_until, t0 + 145_000 + 240_000);
        auto.record_failure(t0 + 400_000);
        assert_eq!(auto.backoff_until, t0 + 400_000 + 480_000);
        auto.record_failure(t0 + 900_000);
        assert_eq!(auto.backoff_until, t0 + 900_000 + 960_000);
        auto.record_failure(t0 + 2_000_000);
        assert_eq!(auto.backoff_until, t0 + 2_000_000 + 1_800_000);
        auto.record_failure(t0 + 4_000_000);
        assert_eq!(auto.fail_streak, MAX_FAIL_STREAK);
        assert_eq!(auto.backoff_until, t0 + 4_000_000 + 1_800_000);

        // Success clears backoff and streak immediately.
        auto.record_success(t0 + 4_100_000);
        assert_eq!(auto.fail_streak, 0);
        assert_eq!(auto.backoff_until, 0);
    }

    #[test]
    fn standby_retries_stale_usage_but_skips_rejected_grants() {
        let mut auto = GravityAuto::new();
        let mut rejected = account("rejected", None);
        rejected.usage_error = Some(UsageError::InvalidGrant);
        let mut stale = account("stale", None);
        stale.usage_error = Some(UsageError::Stale);
        auto.backup_due.insert(rejected.id.clone(), 1);
        auto.backup_due.insert(stale.id.clone(), 2);
        assert_eq!(
            auto.next_due_backup(&[rejected, stale], None, 3, |_| 0)
                .as_deref(),
            Some("stale")
        );
    }

    #[test]
    fn backup_schedule_staggers_accounts_and_rechecks_on_reset() {
        let mut auto = GravityAuto::new();
        let now = 100_000_000;
        let active = account("active", None);
        let stale_backup = account("b1", None);
        let reset_backup = account(
            "b2",
            Some(UsageSnapshot {
                checked_at: now - 60_000,
                buckets: vec![bucket("gemini-5h", "5h", 0.0, Some(now + 600_000))],
                summary: None,
            }),
        );
        let list = [active, stale_backup, reset_backup];

        // First scan schedules both backups (skipping active) with >= 5m spacing.
        assert_eq!(
            auto.next_due_backup(&list, Some("active"), now, |_| 0),
            None
        );
        assert!(!auto.backup_due.contains_key("active"));
        let b1_due = auto.backup_due["b1"];
        let b2_due = auto.backup_due["b2"];
        assert_eq!(b1_due, now + BACKUP_INITIAL_DELAY_MS);
        assert_eq!(b2_due, now + 600_000 + RESET_RECHECK_BASE_MS);
        assert!((b2_due - b1_due).abs() >= BACKUP_SPACING_MS);

        // At b1_due, b1 becomes ready first.
        assert_eq!(
            auto.next_due_backup(&list, Some("active"), b1_due, |_| 0)
                .as_deref(),
            Some("b1")
        );

        // Deferring b1 on failure pushes only b1 back 1h without affecting b2.
        auto.defer_backup_failure("b1", b1_due);
        assert_eq!(auto.backup_due["b1"], b1_due + BACKUP_FAILURE_RETRY_MS);
        assert_eq!(
            auto.next_due_backup(&list, Some("active"), b2_due, |_| 0)
                .as_deref(),
            Some("b2")
        );
    }
}
