//! Background quota scheduling and depletion-triggered countdown auto-switch
//! for the shared Windows Antigravity account vault.
use super::vault::{UsageBucket, UsageSnapshot, VaultAccount};
use crate::auth::ms;
use serde_json::Value as V;
use std::time::Instant;

const MAX_DISMISSED: usize = 100;
const BASE_INTERVAL_MS: i64 = 1_800_000; // 30 min
const INTERVAL_JITTER_MS: i64 = 1_800_000; // +0..30 min => 30..60 min
const RESET_RECHECK_BASE_MS: i64 = 30_000;
const RESET_RECHECK_JITTER_MS: i64 = 60_000;
const INITIAL_DELAY_MS: i64 = 90_000;
const INITIAL_JITTER_MS: i64 = 60_000;

pub struct GravityWarning {
    pub source_id: String,
    pub source_digest: String,
    pub target_id: String,
    pub depletion_key: String,
    pub details: V,
    pub deadline: Option<Instant>,
    pub last: i64,
}

pub struct GravityAuto {
    pub next_refresh: i64,
    pub dismissed: Vec<String>,
    pub warning: Option<GravityWarning>,
    pub pending_refresh: Option<(Option<String>, Option<String>)>,
}

impl GravityAuto {
    pub fn new() -> Self {
        let t = ms();
        Self {
            next_refresh: t + INITIAL_DELAY_MS + jitter(INITIAL_JITTER_MS),
            dismissed: Vec::new(),
            warning: None,
            pending_refresh: None,
        }
    }

    pub fn counting(&self) -> bool {
        self.warning.is_some()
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

fn effective_remaining(bucket: Option<&UsageBucket>, now_ms: i64) -> Option<f64> {
    let b = bucket?;
    if b.resets_at.is_some_and(|r| r <= now_ms) {
        Some(100.0)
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
    source_id: &str,
    now_ms: i64,
) -> Option<&'a VaultAccount> {
    let mut ranked: Vec<(bool, i64, i64, i64, usize, &'a VaultAccount)> = Vec::new();
    for (index, account) in accounts.iter().enumerate() {
        if account.id == source_id || is_candidate_depleted(account, now_ms) {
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
            has_known,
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

    fn account(id: &str, usage: Option<UsageSnapshot>) -> VaultAccount {
        VaultAccount {
            id: id.to_owned(),
            display_name: id.to_owned(),
            email: Some(format!("{id}@example.com")),
            subject: Some(id.to_owned()),
            auth_method: "oauth".to_owned(),
            tier: Some("Pro".to_owned()),
            digest: id.to_owned(),
            content_hash: None,
            credentials_enc: String::new(),
            created_at: 1,
            updated_at: 1,
            usage,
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
        let picked = select_candidate(&all, "src", now);
        assert_eq!(picked.map(|a| a.id.as_str()), Some("higher"));

        // Falls back to unchecked when only depleted + unchecked remain.
        let remaining = [src, depleted, unchecked];
        let fallback = select_candidate(&remaining, "src", now);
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
}
