const crypto = require("node:crypto");
const { normalizeResetCredits } = require("./local-records");
const { RESET_CREDITS_URL } = require("./reset-credits");
const { USAGE_URL, TOKEN_URL, CACHE_MS, RENEW_UNCERTAIN_RETRY_MS, OnlineError,
  requestJson, encodeRequestBody, responseError } = require("./online-http");
const { SOURCE, parseUsage, availability, shouldRenew } = require("./online-usage");
const { createRenewal } = require("./renewal");
const { createResetActions } = require("./reset-actions");
const digest = (text) => crypto.createHash("sha256").update(text).digest("hex");
function createOnlineAccounts(deps) {
  const now = deps.now ?? Date.now, request = deps.request ?? requestJson;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  const flights = new Map(), attempts = new Map();
  let stopping = false;
  const { rotate, commit, flushPending, hasWrites } = createRenewal({ deps, now, request });
  const { readResetCreditLocked, consumeResetLocked } = createResetActions({
    deps, now, request, attempts, checkLocked, digest, isStopping: () => stopping,
  });

  async function checkLocked(id, { force = false, manual = false, allowed = () => true } = {}) {
    if (stopping || !allowed()) return { available: null, reason: "检查已取消。" };
    try {
      // A rotated token must be persisted before any later request or switch.
      await commit(id);
      let context = await deps.readAccount(id);
      if (!context || context.active) return { available: null, reason: "当前账号由 Codex 维护登录和额度。" };
      if (context.account.needsReauth) return { available: null, reason: "此账号需要重新登录。" };
      let content = context.content, auth = JSON.parse(content), fingerprint = digest(content);
      const attempt = attempts.get(id);
      if (attempt?.fingerprint === fingerprint && attempt.retryAt > now() && !(manual && attempt.retryable)) {
        return { available: null, reason: attempt.reason };
      }
      const cached = context.account.quotaSnapshot;
      if (!force && !manual && cached?.source === SOURCE && cached.authFingerprint === fingerprint
        && cached.accountId === context.account.identity?.userId && Date.parse(cached.checkedAt) <= now()
        && now() - Date.parse(cached.checkedAt) < CACHE_MS && !shouldRenew(auth, now())) {
        return { available: availability(cached, now()), quota: cached };
      }
      const renew = async () => {
        if (!allowed()) throw new OnlineError("cancelled", "检查已取消。");
        const fresh = await deps.readAccount(id);
        if (!fresh || fresh.active || fresh.content !== content) throw new OnlineError("changed", "账号状态已改变，请重新检查。");
        ({ content, auth } = await rotate(id, content, auth));
        fingerprint = digest(content);
      };
      let renewed = false;
      if (shouldRenew(auth, now())) { await renew(); renewed = true; }
      // Retry only the read-only usage request. Token rotation and reset-card
      // POSTs must never be replayed after an uncertain network outcome.
      const read = async () => {
        for (let attempt = 0; attempt < 2; attempt++) {
          if (stopping || !allowed()) throw new OnlineError("cancelled", "检查已取消。");
          const fresh = await deps.readAccount(id);
          if (!fresh || fresh.active || fresh.content !== content) throw new OnlineError("changed", "账号状态已改变，请重新检查。");
          try {
            const response = await request(USAGE_URL, { headers: { Authorization: `Bearer ${auth.tokens.access_token}`,
              "ChatGPT-Account-Id": context.account.identity.userId } });
            if (response.status !== 200 && response.status !== 401) throw responseError(response, false, now());
            return response;
          } catch (error) {
            if (attempt > 0 || !(error instanceof OnlineError) || !error.retryable) throw error;
            await sleep(750);
          }
        }
      };
      if (!allowed()) throw new OnlineError("cancelled", "检查已取消。");
      let response = await read();
      if (response.status === 401 && !renewed) { await renew(); response = await read(); }
      if (response.status !== 200) throw responseError(response, false, now());
      const quota = { ...parseUsage(response.data, context.account.identity.userId, now()), authFingerprint: fingerprint };
      if (manual) {
        // Usage and banked resets are separate balances. A manual refresh
        // verifies the card count with the dedicated, read-only endpoint.
        quota.resetCredits = null;
        try {
          const detail = await request(RESET_CREDITS_URL, { method: "GET", headers: {
            Authorization: `Bearer ${auth.tokens.access_token}`, "ChatGPT-Account-Id": quota.accountId,
          } });
          const returnedId = detail.data?.account_id ?? detail.data?.accountId;
          const count = detail.data?.available_count ?? detail.data?.availableCount;
          if (detail.status === 200 && Number.isInteger(count) && (returnedId == null || returnedId === quota.accountId)) {
            const reset = normalizeResetCredits(detail.data, new Date(now()).toISOString());
            if (reset) quota.resetCredits = { ...reset, source: SOURCE };
          }
        } catch { /* Reset balance unknown; the usage response is still usable. */ }
      }
      const fresh = await deps.readAccount(id);
      if (!allowed() || !fresh || fresh.active || fresh.content !== content) throw new OnlineError("changed", "账号状态已改变，请重新检查。");
      await deps.saveQuota(id, content, quota);
      if (fresh.account.autoResetAttempt && fresh.account.autoResetAttempt.status !== "verified"
        && fresh.account.autoResetAttempt.accountId === quota.accountId && availability(quota, now()) === true) {
        await deps.saveResetAttempt(id, content, { ...fresh.account.autoResetAttempt, status: "verified" });
      }
      attempts.delete(id);
      return { available: availability(quota, now()), quota,
        ...(manual && !quota.resetCredits ? { reason: "额度已刷新，暂时无法确认重置次数。" } : {}) };
    } catch (error) {
      const safe = error instanceof OnlineError ? error : new OnlineError("storage", "账号凭据读取或保存失败，请检查本机存储后重试。");
      const context = await deps.readAccount(id).catch(() => null);
      if (context && !context.active) {
        const retryAt = now() + safe.retryMs;
        attempts.set(id, { fingerprint: digest(context.content), retryAt, reason: safe.message, retryable: safe.retryable });
        await deps.saveStatus(id, context.content, { checkedAt: new Date(now()).toISOString(), error: safe.message,
          code: safe.code, httpStatus: safe.status || null, retryAt, source: SOURCE, needsReauth: safe.reauth }).catch(() => {});
      }
      return { available: null, reason: safe.message };
    }
  }
  function check(id, options) {
    if (stopping) return Promise.resolve({ available: null, reason: "程序正在退出。" });
    if (flights.has(id)) {
      const flight = flights.get(id);
      // A switch-time forced check cannot inherit a display-only cached read.
      return options?.force || options?.manual ? flight.then(() => check(id, options)) : flight;
    }
    const promise = deps.runExclusive(() => checkLocked(id, options)).finally(() => flights.delete(id));
    flights.set(id, promise);
    return promise;
  }
  async function renewOnlyLocked(id) {
    if (stopping) return { renewed: false, reason: "程序正在退出。" };
    try {
      await commit(id);
      const context = await deps.readAccount(id);
      if (!context || context.active || context.account.needsReauth) return { renewed: false };
      const content = context.content, auth = JSON.parse(content), fp = digest(content);
      const attempt = attempts.get(id);
      if (attempt?.fingerprint === fp && attempt.retryAt > now()) return { renewed: false };
      if (deps.keepAliveEnabled?.() === false || !shouldRenew(auth, now())) return { renewed: false };
      await rotate(id, content, auth);
      attempts.delete(id);
      return { renewed: true };
    } catch (error) {
      const safe = error instanceof OnlineError ? error
        : new OnlineError("storage", "账号凭据读取或保存失败，请检查本机存储后重试。", { retryable: false, retryMs: RENEW_UNCERTAIN_RETRY_MS });
      const context = await deps.readAccount(id).catch(() => null);
      if (context && !context.active && context.content) {
        const retryAt = now() + Math.max(CACHE_MS, safe.retryMs);
        attempts.set(id, { fingerprint: digest(context.content), retryAt, reason: safe.message, retryable: false });
        if (safe.reauth) {
          const checkedAt = new Date(now()).toISOString();
          await deps.saveStatus(id, context.content, { checkedAt, error: safe.message, code: safe.code,
            httpStatus: safe.status || null, retryAt: null, needsReauth: true, source: SOURCE }).catch(() => {});
        }
      }
      return { renewed: false, error: safe.message };
    }
  }
  function keepAlive(id) {
    if (stopping || flights.has(id)) return Promise.resolve({ renewed: false });
    const promise = deps.runExclusive(() => renewOnlyLocked(id)).finally(() => flights.delete(id));
    flights.set(id, promise);
    return promise;
  }
  return { check, checkLocked, keepAlive, readResetCreditLocked, consumeResetLocked, flushPending, hasPendingWork: () => flights.size > 0 || hasWrites(),
    async shutdown() {
      stopping = true;
      await Promise.allSettled([...flights.values()]);
      await deps.runExclusive(flushPending);
    }, resume: () => { stopping = false; } };
}

module.exports = { createOnlineAccounts, parseUsage, availability, shouldRenew, requestJson, encodeRequestBody, OnlineError, responseError,
  SOURCE, CACHE_MS, RENEW_UNCERTAIN_RETRY_MS, USAGE_URL, TOKEN_URL };
