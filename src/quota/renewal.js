const { TOKEN_URL, OnlineError, RENEW_UNCERTAIN_RETRY_MS, responseError } = require("./online-http");
const CLIENT_ID = "app_EMoamEEZ73f0CkXaXp7hrann";

function createRenewal({ deps, request, now }) {
  const pendingWrites = new Map();
  async function commit(id) {
    const pending = pendingWrites.get(id);
    if (!pending) return;
    try {
      await deps.saveAuth(id, pending.previous, pending.next);
      pendingWrites.delete(id);
    } catch (error) {
      if (error?.code === "TERMINAL_SAVE_AUTH") {
        pendingWrites.delete(id);
        return;
      }
      throw error;
    }
  }

  async function rotate(id, content, auth) {
    let response;
    try {
      response = await request(TOKEN_URL, { method: "POST", body: { client_id: CLIENT_ID,
        grant_type: "refresh_token", refresh_token: auth.tokens.refresh_token } });
    } catch (error) {
      if (error instanceof OnlineError) { error.retryable = false; error.retryMs = Math.max(RENEW_UNCERTAIN_RETRY_MS, error.retryMs); }
      throw error;
    }
    if (response.status !== 200) throw responseError(response, true, now());
    const tokens = response.data;
    if (typeof tokens?.access_token !== "string" || !tokens.access_token) throw new OnlineError("schema", "官方续期响应缺少有效凭据。");
    const next = { ...auth, tokens: { ...auth.tokens }, last_refresh: new Date(now()).toISOString() };
    for (const key of ["access_token", "refresh_token", "id_token"]) {
      if (typeof tokens[key] === "string" && tokens[key]) next.tokens[key] = tokens[key];
    }
    const nextContent = JSON.stringify(next, null, 2);
    try { deps.validateRenewal(content, nextContent); }
    catch { throw new OnlineError("identity", "续期返回的身份与保存账号不一致，请重新登录。", { reauth: true }); }
    pendingWrites.set(id, { previous: content, next: nextContent });
    // Do not honour cancellation until the replacement refresh token is safe.
    await commit(id);
    return { content: nextContent, auth: next };
  }

  const flushPending = async () => { for (const id of [...pendingWrites.keys()]) await commit(id); };
  return { rotate, commit, flushPending, hasWrites: () => pendingWrites.size > 0 };
}

module.exports = { createRenewal };
