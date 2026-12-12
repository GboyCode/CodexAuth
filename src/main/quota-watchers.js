const fs = require("node:fs/promises");
const fsSync = require("node:fs");
const { SESSION_POLL_RECENT_FILE_LIMIT, SESSION_POLL_RECENT_WINDOW_MS } = require("../quota/constants");
const quotaCache = require("./quota-cache");
const platform = require("./config");
const dashboardService = require("./dashboard");
const localQuota = require("./local-quota");
const notifications = require("./notifications");
const locations = require("./paths");
const runtime = require("./runtime");

let pollInFlight = false;
let localLogWatcher;
let localLogRefreshTimer;
let localLogRefreshInFlight = false;
let localLogRefreshPending = false;
let sessionsWatcher;
let sessionsPollingInterval;
let lastKnownLocalQuotaMtimeMs = 0;

function shouldRefreshForLocalLog(filename) {
  const value = String(filename || "").toLowerCase();
  return /^logs_\d+\.sqlite(?:-wal|-shm)?$/.test(value);
}

function scheduleLocalLogRefresh() {
  if (platform.isMac || runtime.isQuitting) return;
  if (localLogRefreshTimer) return;
  localLogRefreshTimer = setTimeout(() => {
    localLogRefreshTimer = null;
    quotaCache.localDataCache.invalidate();
    refreshQuotaSnapshotFromLocalLog().catch(() => {});
  }, 2500);
  localLogRefreshTimer.unref?.();
}

async function refreshQuotaSnapshotFromLocalLog() {
  if (localLogRefreshInFlight) {
    localLogRefreshPending = true;
    return;
  }

  localLogRefreshInFlight = true;
  try {
    do {
      localLogRefreshPending = false;
      const scope = await dashboardService.dashboardScope();
      if (!scope.hasCurrentAuth || !scope.accountId) continue;
      const files = await quotaCache.localDataCache.getSessionFiles(locations.sessionsDir(), localQuota.walkSessionFiles);
      await dashboardService.resolveQuotaWithMode(scope, files);
      notifications.broadcastStateChanged({ scope: "quota" });
    } while (localLogRefreshPending);
  } catch {
    // Codex can write the sqlite database in bursts; the next file event will retry.
  } finally {
    localLogRefreshInFlight = false;
  }
}

async function startLocalLogWatcher() {
  if (platform.isMac) return;
  if (localLogWatcher) return;
  try {
    await fs.mkdir(locations.codexDir(), { recursive: true, mode: 0o700 });
    localLogWatcher = fsSync.watch(locations.codexDir(), { persistent: false }, (_event, filename) => {
      if (shouldRefreshForLocalLog(filename)) scheduleLocalLogRefresh();
    });
    localLogWatcher.on("error", () => {
      try { localLogWatcher?.close(); } catch { /* ignore */ }
      localLogWatcher = null;
    });
  } catch {
    localLogWatcher = null;
  }
}

// Watch the sessions directory for new/updated rollout-*.jsonl files.
// Codex writes rate_limits into these files during conversations, so watching
// them lets us pick up quota changes without needing a separate API call.
async function startSessionsWatcher() {
  if (platform.isMac) return;
  if (sessionsWatcher) return;
  const dir = locations.sessionsDir();
  try {
    await fs.mkdir(dir, { recursive: true });
    sessionsWatcher = fsSync.watch(dir, { persistent: false, recursive: true }, (_event, filename) => {
      const name = String(filename || "").toLowerCase();
      if (/\.jsonl(?:\.gz|\.zst)?$/.test(name)) scheduleLocalLogRefresh();
    });
    sessionsWatcher.on("error", () => {
      try { sessionsWatcher?.close(); } catch { /* ignore */ }
      sessionsWatcher = null;
    });
  } catch {
    sessionsWatcher = null;
  }
}

// Periodic polling fallback: checks if sqlite logs or session files changed
// since the last check. This catches writes that the filesystem watcher may
// miss (e.g. WAL checkpoints, or when Codex writes nested rollout JSONL files).
// Runs every 15 seconds — low enough frequency to avoid any risk of triggering
// rate-limiting or appearing as automated API access.
async function startSessionsPolling() {
  if (sessionsPollingInterval) return;
  if (platform.isMac) {
    const refresh = async () => {
      if (pollInFlight || runtime.isQuitting) return;
      pollInFlight = true;
      try {
        await dashboardService.getQuota({ force: true });
        if (!runtime.isQuitting) notifications.broadcastStateChanged({ scope: "quota" });
      } catch {
        // A transient auth or log read failure is retried on the next tick.
      } finally {
        pollInFlight = false;
      }
    };
    sessionsPollingInterval = setInterval(refresh, 60000);
    sessionsPollingInterval.unref?.();
    void refresh();
    return;
  }
  sessionsPollingInterval = setInterval(async () => {
    if (pollInFlight || runtime.isQuitting) return;
    pollInFlight = true;
    try {
      // Continued pre-switch threads can keep writing the old plan's bucket.
      // Refresh account-wide desktop data even if no rollout file has changed.
      dashboardService.desktopQuotaReader.read(await dashboardService.dashboardScope());
      const dbPath = locations.logsDbPath();
      const walPath = locations.logsDbWalPath();
      let latestMtime = 0;
      for (const p of [dbPath, walPath]) {
        try {
          const stat = await fs.stat(p);
          if (stat.mtimeMs > latestMtime) latestMtime = stat.mtimeMs;
        } catch {
          // File may not exist yet.
        }
      }
      const files = await quotaCache.localDataCache.getSessionFiles(locations.sessionsDir(), localQuota.walkSessionFiles);
      const recentCutoff = Date.now() - SESSION_POLL_RECENT_WINDOW_MS;
      const pollCandidates = files
        .filter((file) => file.mtimeMs >= recentCutoff)
        .slice(0, SESSION_POLL_RECENT_FILE_LIMIT);
      for (const file of pollCandidates.length ? pollCandidates : files.slice(0, SESSION_POLL_RECENT_FILE_LIMIT)) {
        if (file.mtimeMs > latestMtime) latestMtime = file.mtimeMs;
      }
      if (latestMtime > lastKnownLocalQuotaMtimeMs) {
        lastKnownLocalQuotaMtimeMs = latestMtime;
        scheduleLocalLogRefresh();
      }
    } catch {
      // The next interval retries a failed read.
    } finally {
      pollInFlight = false;
    }
  }, 15000);
  sessionsPollingInterval.unref?.();
}

function dispose() {
  if (localLogRefreshTimer) clearTimeout(localLogRefreshTimer);
  if (localLogWatcher) localLogWatcher.close();
  if (sessionsWatcher) sessionsWatcher.close();
  if (sessionsPollingInterval) clearInterval(sessionsPollingInterval);
}

module.exports = {
  startLocalLogWatcher,
  startSessionsWatcher,
  startSessionsPolling,
  dispose,
};
