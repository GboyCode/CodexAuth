const https = require("node:https");
const { RESET_CREDITS_URL, CONSUME_RESET_URL } = require("./reset-credits");
const { isSubscriptionUrl } = require("../subscription");

const USAGE_URL = "https://chatgpt.com/backend-api/wham/usage";
const TOKEN_URL = "https://auth.openai.com/oauth/token";
const CACHE_MS = 60000;
const TRANSIENT_RETRY_MS = 10000;
const RENEW_UNCERTAIN_RETRY_MS = 5 * 60000;
const TRANSIENT_HTTP_STATUSES = new Set([408, 500, 502, 503, 504]);
const REAUTH_ERROR_CODES = new Set(["invalid_grant", "refresh_token_expired", "refresh_token_reused", "refresh_token_invalidated", "token_revoked"]);

class OnlineError extends Error {
  constructor(code, message, { status = 0, reauth = false, retryable = ["network", "timeout"].includes(code),
    retryMs = retryable ? TRANSIENT_RETRY_MS : CACHE_MS } = {}) {
    super(message); this.code = code; this.status = status; this.reauth = reauth;
    this.retryMs = retryMs; this.retryable = retryable;
  }
}

function encodeRequestBody(url, body) {
  if (body === undefined) return { data: undefined, contentType: null };
  if (url === TOKEN_URL) {
    return { data: new URLSearchParams(body).toString(), contentType: "application/x-www-form-urlencoded" };
  }
  return { data: JSON.stringify(body), contentType: "application/json" };
}

// Main process only. No redirects, configurable destinations, raw error bodies,
// cookies or renderer network permissions. Bound both elapsed time and size.
function requestJson(url, { method = "GET", headers = {}, body, signal, timeoutMs } = {}) {
  if (![USAGE_URL, TOKEN_URL, RESET_CREDITS_URL, CONSUME_RESET_URL].includes(url)
    && !(method === "GET" && body === undefined && isSubscriptionUrl(url))) return Promise.reject(new OnlineError("destination", "不支持的服务地址。"));
  if (signal?.aborted) return Promise.reject(new OnlineError("cancelled", "检查已取消。"));
  return new Promise((resolve, reject) => {
    const { data, contentType } = encodeRequestBody(url, body);
    let timer;
    const onAbort = () => req.destroy(new OnlineError("cancelled", "检查已取消。"));
    const cleanup = () => {
      clearTimeout(timer);
      signal?.removeEventListener?.("abort", onAbort);
    };
    const req = https.request(url, { method, headers: { Accept: "application/json", ...headers,
      ...(data !== undefined ? { "Content-Type": contentType, "Content-Length": Buffer.byteLength(data) } : {}) } }, (res) => {
      const chunks = []; let size = 0;
      res.on("data", (chunk) => {
        size += chunk.length;
        if (size > 1024 * 1024) req.destroy(new OnlineError("size", "官方接口响应过大。"));
        else chunks.push(chunk);
      });
      res.on("error", () => req.destroy(new OnlineError("network", "官方接口连接中断，请稍后重试。")));
      res.on("end", () => {
        cleanup();
        let json;
        try { json = JSON.parse(Buffer.concat(chunks).toString("utf8")); } catch { json = null; }
        resolve({ status: res.statusCode, data: json, retryAfter: res.headers["retry-after"] });
      });
    });
    signal?.addEventListener?.("abort", onAbort, { once: true });
    const effectiveTimeout = timeoutMs ?? (url === TOKEN_URL ? 30000 : 15000);
    timer = setTimeout(() => req.destroy(new OnlineError("timeout", "官方接口请求超时，请稍后重试。")), effectiveTimeout);
    req.on("error", (error) => { cleanup(); reject(error instanceof OnlineError ? error
      : new OnlineError("network", "无法连接官方接口，请检查网络后重试。")); });
    req.end(data);
  });
}

function responseError(response, refresh = false, now = Date.now()) {
  const code = typeof response.data?.error === "string"
    ? response.data.error
    : response.data?.error?.code ?? (typeof response.data?.detail === "string" ? response.data.detail : response.data?.detail?.code);
  // A revoked access token cannot be fixed by retrying; only a new sign-in helps.
  const reauth = refresh
    ? [400, 401, 403].includes(response.status) && REAUTH_ERROR_CODES.has(code)
    : response.status === 401 && code === "token_revoked";
  const retryAfter = response.retryAfter == null ? "" : String(response.retryAfter).trim();
  const retrySeconds = Number(retryAfter);
  const delay = retryAfter ? (Number.isFinite(retrySeconds) ? retrySeconds * 1000 : Date.parse(retryAfter) - now) : NaN;
  const serverDelay = Number.isFinite(delay) ? Math.max(0, delay) : null;
  const retryable = !refresh && TRANSIENT_HTTP_STATUSES.has(response.status) && serverDelay === null;
  const retryMs = retryable ? TRANSIENT_RETRY_MS : Math.max(CACHE_MS, serverDelay ?? 0);
  return new OnlineError(reauth ? "reauth" : "http", reauth
    ? (refresh ? "官方拒绝续期，请重新登录此账号。" : "官方已吊销此登录凭证，请在 Codex 中重新登录。")
    : `官方${refresh ? "续期" : "额度"}接口暂不可用（HTTP ${response.status}）。`, { status: response.status, reauth, retryMs, retryable });
}

module.exports = { USAGE_URL, TOKEN_URL, CACHE_MS, RENEW_UNCERTAIN_RETRY_MS, OnlineError, requestJson, encodeRequestBody, responseError };
