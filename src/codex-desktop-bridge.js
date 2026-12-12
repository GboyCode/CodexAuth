// The desktop app-tools pipe is a version-dependent local interface. Never fall
// back to a separate CLI session: that would lose the desktop's tool routing.
const net = require("node:net");
const fs = require("node:fs/promises");
const path = require("node:path");
const crypto = require("node:crypto");

const MAX_FRAME_BYTES = 8 * 1024 * 1024;
const REQUIRED_TOOLS = ["read_thread", "list_threads", "send_message_to_thread", "get_usage_limits"];
const READ_ONLY_TOOLS = new Set(["read_thread", "list_threads", "get_usage_limits"]);
const RETRYABLE_PIPE_ERRORS = new Set(["CODEX_PIPE_CONNECTION", "CODEX_PIPE_CLOSED", "CODEX_PIPE_TIMEOUT", "CODEX_PIPE_UNAVAILABLE"]);
const PIPE_PREFIX = "\\\\.\\pipe\\";
// New desktop versions separate app tools from the browser-use service.
const APP_TOOLS_PIPE_NAME = /^codex-(?:app-tools|browser-use)-[0-9a-f-]{36}$/i;

function pipeError(message, code) {
  return Object.assign(new Error(message), { code });
}

function pipeRequest(pipePath, method, params, timeoutMs = 8000, beforeSend) {
  return new Promise((resolve, reject) => {
    const socket = net.createConnection(pipePath);
    let buffer = Buffer.alloc(0), settled = false;
    const finish = (error, value) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      if (error) reject(error); else resolve(value);
    };
    const timer = setTimeout(() => finish(pipeError("Codex 本地接口响应超时。", "CODEX_PIPE_TIMEOUT")), timeoutMs);
    socket.on("error", (error) => {
      // Surface only known OS codes, never arbitrary native text or request data.
      const code = ["ENOENT", "ECONNREFUSED", "ECONNRESET", "EPIPE", "EBUSY", "EACCES", "EPERM"].includes(error.code) ? `（${error.code}）` : "";
      finish(pipeError(`Codex 本地接口连接失败${code}。`, "CODEX_PIPE_CONNECTION"));
    });
    socket.on("close", () => finish(pipeError("Codex 本地接口已断开。", "CODEX_PIPE_CLOSED")));
    socket.on("connect", async () => {
      try { await beforeSend?.(); }
      catch { finish(new Error("账号状态已改变，已取消发送继续指令。")); return; }
      if (settled) return;
      const body = Buffer.from(JSON.stringify({ id: 1, jsonrpc: "2.0", method, params }));
      if (body.length > MAX_FRAME_BYTES) return finish(new Error("Codex 本地请求过大。"));
      const frame = Buffer.alloc(4 + body.length);
      frame.writeUInt32LE(body.length);
      body.copy(frame, 4);
      socket.write(frame);
    });
    socket.on("data", (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      if (buffer.length < 4) return;
      const length = buffer.readUInt32LE(0);
      if (length > MAX_FRAME_BYTES) return finish(new Error("Codex 本地响应过大。"));
      if (buffer.length < length + 4) return;
      try {
        const message = JSON.parse(buffer.subarray(4, length + 4).toString("utf8"));
        if (message.id !== 1 || message.jsonrpc !== "2.0") throw new Error();
        // Do not put arbitrary native error text (possibly containing auth data) in UI/logs.
        if (message.error) return finish(pipeError("Codex 拒绝了本地任务接口请求。", "CODEX_PIPE_REJECTED"));
        finish(null, message.result);
      } catch { finish(pipeError("Codex 本地接口返回了不兼容的数据。", "CODEX_PIPE_PROTOCOL")); }
    });
  });
}

function parseToolResult(result) {
  if (result?.success !== true) {
    const cursorRejected = (result?.contentItems ?? []).some((item) => item.type === "inputText"
      && /^(?:invalid cursor\b|unknown cursor for thread\b)/i.test(item.text ?? ""));
    throw pipeError("Codex 未完成任务接口操作，请在 Codex 中查看任务状态。",
      cursorRejected ? "CODEX_THREAD_CURSOR_UNSUPPORTED" : "CODEX_TOOL_FAILED");
  }
  for (const item of result.contentItems ?? []) {
    if (item.type !== "inputText") continue;
    try { return JSON.parse(item.text); } catch { /* Try the next structured item. */ }
  }
  throw pipeError("Codex 任务接口返回格式不兼容。", "CODEX_PIPE_PROTOCOL");
}

function createDesktopBridge({ request = pipeRequest, platform = process.platform, env = process.env, goals,
  listPipes = () => fs.readdir("\\\\.\\pipe\\") } = {}) {
  let endpoint = null;
  async function discover() {
    // This adapter is currently verified only against the Windows desktop pipe.
    if (platform !== "win32") throw new Error("自动续任务目前仅支持 Windows Codex 桌面版。" );
    const candidates = new Set();
    const configuredPipe = env.CODEX_APP_TOOLS_PIPE_PATH;
    if (configuredPipe?.startsWith(PIPE_PREFIX) && APP_TOOLS_PIPE_NAME.test(configuredPipe.slice(PIPE_PREFIX.length))) {
      candidates.add(configuredPipe);
    }
    const names = await listPipes();
    for (const name of names) {
      if (APP_TOOLS_PIPE_NAME.test(name)) candidates.add(`${PIPE_PREFIX}${name}`);
    }
    const matches = (await Promise.all([...candidates].map(async (candidate) => {
      try {
        const result = await request(candidate, "tools/list", { threadStartKind: "all" }, 4000);
        return REQUIRED_TOOLS.every((name) => result?.tools?.some((tool) => tool.name === name && tool.namespace === "codex_app")) ? candidate : null;
      } catch { return null; }
    }))).filter(Boolean);
    if (matches.length !== 1) throw pipeError(matches.length > 1
      ? "检测到多个 Codex 桌面实例，无法确定要恢复的实例。"
      : "未连接到兼容的 Codex 桌面版，请打开 Codex 并保持任务窗口可用。",
      matches.length > 1 ? "CODEX_PIPE_AMBIGUOUS" : "CODEX_PIPE_UNAVAILABLE");
    endpoint = matches[0];
    return endpoint;
  }
  async function call(tool, args, threadId, beforeSend) {
    for (let attempt = 0; attempt < 2; attempt++) {
      let currentEndpoint = endpoint;
      try {
        currentEndpoint ??= await discover();
        await beforeSend?.();
        return parseToolResult(await request(currentEndpoint, "tools/call", {
          namespace: "codex_app", tool, arguments: args, threadId, callerSource: "codex",
          callId: `codexauth-${crypto.randomUUID()}`, turnId: "codexauth-auto-recovery",
        }, 15000, beforeSend));
      } catch (error) {
        if (endpoint === currentEndpoint) endpoint = null;
        // Reconnect read-only probes once after a desktop restart/pipe failure.
        // Never replay a continuation: its first delivery may have succeeded.
        if (attempt > 0 || !READ_ONLY_TOOLS.has(tool) || !RETRYABLE_PIPE_ERRORS.has(error.code)) throw error;
      }
    }
  }
  return {
    discover,
    reset: () => { endpoint = null; },
    readThread: async (id) => {
      const result = await call("read_thread", { threadId: id, hostId: "local", turnLimit: 1, includeOutputs: false, maxOutputCharsPerItem: 0 }, id);
      return { thread: result.thread, goal: goals ? await goals.readGoal(id) : null,
        turns: (result.turns ?? []).map(({ id, status, error, startedAt, completedAt }) => ({ id, status, error, startedAt, completedAt })) };
    },
    readThreadStatuses: async (ids, anchor, allowed = () => true) => {
      if (!ids.length) return [];
      const results = [];
      // wait_threads requires a RUNNING caller turn, so it cannot guard recovery
      // after that turn exhausts quota. read_thread reports live runtime status
      // independently. In paginated history, ordinals start at 1: reading before
      // that boundary returns no turns and never materializes oversized history.
      for (let i = 0; i < ids.length; i += 4) {
        if (!allowed()) return [];
        const batch = await Promise.all(ids.slice(i, i + 4).map(async (id) => {
          const args = { threadId: id, hostId: "local", turnLimit: 1, includeOutputs: false, maxOutputCharsPerItem: 0 };
          let result;
          try {
            result = await call("read_thread", { ...args, cursor: JSON.stringify({ requestedThreadId: id,
              rolloutOrdinal: 1, includeAnchor: false, scope: { kind: "turns" } }) }, anchor);
          } catch (error) {
            // Older desktop history formats reject this cursor. Fall back to a
            // normal read, never interpret a read failure as an idle task.
            if (error.code !== "CODEX_THREAD_CURSOR_UNSUPPORTED" || !allowed()) throw error;
            result = await call("read_thread", args, anchor);
          }
          if (result.thread?.id !== id || result.thread.kind !== "codex" || result.thread.hostId !== "local"
            || !["idle", "notLoaded", "systemError", "active"].includes(result.thread.status?.type)
            || !Array.isArray(result.turns)) {
            throw new Error("本地任务状态不完整，暂缓切换账号。");
          }
          return { thread: result.thread, turns: result.turns.map(({ id, status }) => ({ id, status })) };
        }));
        results.push(...batch);
      }
      return results;
    },
    listThreads: (anchor) => call("list_threads", { limit: 50 }, anchor),
    readUsage: (anchor) => call("get_usage_limits", {}, anchor),
    continueThread: (id, prompt, beforeSend) => call("send_message_to_thread", { threadId: id, hostId: "local", prompt }, id, beforeSend),
    openThread: (id) => call("navigate_to_codex_page", { threadId: id }, id),
    listGoals: () => goals ? goals.listGoals() : Promise.resolve([]),
    resumeGoal: (id, expected, allowed) => {
      if (!goals) throw new Error("当前版本未连接目标恢复接口。");
      return goals.resumeGoal(id, expected, allowed);
    },
  };
}

// Only metadata is read; credentials and conversation contents stay out of this query.
async function readLocalThreadAnchor(codexHome) {
  return (await readLocalThreadMetadata(codexHome, { anchor: true }))[0]?.id ?? null;
}

async function readLocalThreadMetadata(codexHome, { anchor = false, cutoff = 0, recentGoals = [] } = {}) {
  const names = (await fs.readdir(codexHome)).filter((name) => /^state_\d+\.sqlite$/.test(name))
    .sort((a, b) => Number(b.match(/\d+/)[0]) - Number(a.match(/\d+/)[0]));
  if (!names.length) return [];
  const { DatabaseSync } = require("node:sqlite");
  const db = new DatabaseSync(path.join(codexHome, names[0]), { readOnly: true });
  try {
    const select = "SELECT id, updated_at AS updatedAt FROM threads WHERE archived = 0";
    if (anchor) return db.prepare(select + " ORDER BY updated_at DESC LIMIT 1").all();
    // Keep the pre-restart idle check exhaustive, even for old threads.
    if (!cutoff) return db.prepare(select + " ORDER BY updated_at DESC").all();
    return db.prepare(select + " AND (updated_at >= ? OR id IN (SELECT value FROM json_each(?))) ORDER BY updated_at DESC")
      .all(Math.floor(cutoff / 1000), JSON.stringify(recentGoals));
  }
  finally { db.close(); }
}

module.exports = { createDesktopBridge, pipeRequest, parseToolResult, readLocalThreadAnchor, readLocalThreadMetadata };
