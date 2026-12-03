// The Mac desktop consumes its own queued messages. Only Codex writes queue
// entries. CodexAuth reads the paginated turn projection without loading chats.
const path = require("node:path");
const fs = require("node:fs");
const { pathToFileURL } = require("node:url");
const { execFile } = require("node:child_process");
const { promisify } = require("node:util");
const { resolveLoginExecutable } = require("./account-login");
const { requestJson, USAGE_URL, parseUsage, availability } = require("./quota/online-accounts");

const exec = promisify(execFile);
const uuid = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const PAIRED_ROLLOUT_RE = /^rollout-\d{4}-\d{2}-\d{2}T\d{2}-\d{2}-\d{2}-([a-f0-9-]{36})_([a-f0-9-]{36})\.jsonl$/i;
const terminal = new Set(["completed", "interrupted", "failed"]);
const busyError = () => Object.assign(new Error("其他任务仍在运行、排队或状态未确认，已暂缓切换。"), { code: "ONLINE_PREFLIGHT" });

function pairedPhysicalId(threadId, rolloutPath) {
  if (!rolloutPath) return null;
  const match = PAIRED_ROLLOUT_RE.exec(path.basename(rolloutPath));
  return match && match[1] === threadId && match[2] !== threadId && uuid.test(match[2]) ? match[2] : null;
}

function latestTurnForRow(db, row) {
  const readLatest = (tid) => db.prepare(`SELECT rollout_byte_offset,rollout_end_byte_offset,
    turn_id,status,started_at,completed_at,error_json
    FROM history.thread_turns WHERE thread_id=? ORDER BY rollout_ordinal DESC LIMIT 1`).get(tid);
  const physicalId = pairedPhysicalId(row.id, row.rollout_path);
  const physical = physicalId ? readLatest(physicalId) : null;
  return physical ?? readLatest(row.id) ?? null;
}

function latestSqliteFile(home, prefix, fallback) {
  try {
    const pattern = new RegExp(`^${prefix}_(\\d+)\\.sqlite$`);
    const matches = fs.readdirSync(home)
      .map((name) => {
        const match = pattern.exec(name);
        return match ? { name, version: Number(match[1]) } : null;
      })
      .filter(Boolean)
      .sort((left, right) => right.version - left.version);
    if (matches.length) return matches[0].name;
  } catch { /* Fall back to the default filename. */ }
  return fallback;
}

function withHistory(home, read) {
  const { DatabaseSync } = require("node:sqlite");
  let db;
  try {
    const stateFile = latestSqliteFile(home, "state", "state_5.sqlite");
    const historyFile = latestSqliteFile(home, "thread_history", "thread_history_1.sqlite");
    const queueFile = latestSqliteFile(home, "queue", "queue_1.sqlite");
    db = new DatabaseSync(path.join(home, stateFile), { readOnly: true });
    db.exec("PRAGMA busy_timeout=1000");
    for (const [alias, file] of [["history", historyFile], ["queue", queueFile]]) {
      const url = pathToFileURL(path.join(home, file));
      url.search = "mode=ro";
      db.prepare(`ATTACH DATABASE ? AS ${alias}`).run(url.href);
    }
    db.exec("PRAGMA query_only=ON; BEGIN");
    return read(db);
  } catch {
    throw new Error("无法核对 Codex 的分页任务记录或消息队列，请更新 Codex 桌面版后重试。");
  } finally { db?.close(); }
}

function asThread(row) {
  const known = row.history_mode === "paginated" && terminal.has(row.status);
  return { id: row.id, updatedAt: row.updated_at, kind: "codex", hostId: "local",
    status: { type: known ? "idle" : "active" } };
}
function recoverable(row) {
  return row.archived === 0 && row.originator === "Codex Desktop" && row.source === "vscode" && uuid.test(row.id);
}

function listThreads(home) {
  return withHistory(home, db => {
    const baseRows = db.prepare(`SELECT t.id,t.updated_at,t.history_mode,t.source,t.originator,t.archived,t.rollout_path
      FROM threads t WHERE t.archived=0`).all();
    const rows = baseRows.map(row => {
      const turn = latestTurnForRow(db, row);
      return turn ? { ...row, status: turn.status } : { ...row, status: null };
    });
    // Include non-panel tasks (CLI, subagents, archived work) in the idle
    // decision, but only offer a continuation to a top-level desktop chat.
    const blocked = rows.some(row => asThread(row).status.type === "active")
      || !!db.prepare("SELECT 1 FROM queue.queued_items LIMIT 1").get()
      || !!db.prepare(`SELECT 1 FROM history.thread_turns WHERE status='inProgress' LIMIT 1`).get();
    return { threads: rows.filter(recoverable).map(asThread), localCoverageComplete: true,
      unavailableSources: blocked ? ["busy-or-unknown"] : [] };
  });
}
// Account-scoped copies can keep a physical rollout whose filename UUID has
// its own projection. Verify both the byte boundary and the final turn before
// accepting that projection for a logical thread with a different offset.
function matchesPhysicalProjection(db, row, physicalId, size) {
  if (!uuid.test(physicalId) || !size) return false;
  const last = db.prepare(`SELECT v.turn_id,v.status FROM history.thread_history_projection_state p
    JOIN history.thread_turns v ON v.thread_id=p.thread_id
    WHERE p.thread_id=? AND p.next_rollout_byte_offset=? ORDER BY v.rollout_ordinal DESC LIMIT 1`).get(physicalId, size);
  if (!last || !terminal.has(last.status)) return false;
  const fd = fs.openSync(row.rollout_path, "r");
  try {
    const stat = fs.fstatSync(fd);
    if (stat.size !== size || !stat.isFile()) return false;
    const tail = Buffer.alloc(Math.min(size, 65536));
    if (fs.readSync(fd, tail, 0, tail.length, size-tail.length) !== tail.length || tail.at(-1) !== 10) return false;
    const lines = tail.toString("utf8").trimEnd().split("\n");
    if (size > tail.length) lines.shift();
    for (const line of lines.reverse()) {
      const entry = JSON.parse(line);
      if (entry.type !== "event_msg") return false;
      if (entry.payload?.type === "thread_settings_applied") continue;
      const marker = entry.payload?.type;
      const after = fs.statSync(row.rollout_path);
      return entry.payload?.turn_id === last.turn_id && (marker === "turn_aborted" ? last.status === "interrupted"
        : marker === "task_complete" && ["completed", "failed"].includes(last.status))
        && after.ino === stat.ino && after.size === size && after.mtimeMs === stat.mtimeMs;
    }
    return false;
  } finally { fs.closeSync(fd); }
}
// A turn can be appended before it becomes visible in the history projection.
function historyCaughtUp(home) {
  return withHistory(home, db => db.prepare(`SELECT t.id,t.rollout_path,p.next_rollout_byte_offset
    FROM threads t LEFT JOIN history.thread_history_projection_state p ON p.thread_id=t.id
    WHERE t.archived=0`).all().every(row => {
      let stat;
      try { stat = fs.statSync(row.rollout_path); }
      catch (error) {
        return error.code === "ENOENT" && Number.isSafeInteger(row.next_rollout_byte_offset);
      }
      const physicalId = pairedPhysicalId(row.id, row.rollout_path);
      if (physicalId) {
        return matchesPhysicalProjection(db, row, physicalId, stat.size);
      }
      return stat.size === row.next_rollout_byte_offset;
    }));
}
// The final token_count belongs to this completed turn only if its byte
// range ends with the matching task_complete. Never search older turns.
function endedAtQuota(row) {
  const { rollout_byte_offset: start, rollout_end_byte_offset: end } = row;
  if (row.status !== "completed" || !Number.isSafeInteger(start) || !Number.isSafeInteger(end)
    || start < 0 || end <= start) return false;
  let fd;
  try {
    fd = fs.openSync(row.rollout_path, "r");
    const bytes = Buffer.alloc(Math.min(end - start, 256 * 1024));
    if (fs.readSync(fd, bytes, 0, bytes.length, end - bytes.length) !== bytes.length || bytes.at(-1) !== 10) return false;
    const lines = bytes.toString("utf8").trimEnd().split("\n");
    if (end - start > bytes.length) lines.shift();
    const last = JSON.parse(lines.pop());
    if (last.type !== "event_msg" || last.payload?.type !== "task_complete" || last.payload.turn_id !== row.turn_id) return false;
    for (const line of lines.reverse()) {
      const event = JSON.parse(line);
      if (event.type !== "event_msg") continue;
      if (["task_started", "task_complete", "turn_aborted"].includes(event.payload?.type)) break;
      if (event.payload?.type !== "token_count") continue;
      const q = event.payload.rate_limits;
      if (!q || q.limit_id !== "codex") continue;
      return [q.primary, q.secondary].some(w => w?.used_percent === 100);
    }
  } catch { /* Missing or partially written history is not evidence of exhaustion. */ }
  finally { if (fd !== undefined) fs.closeSync(fd); }
  return false;
}

function readThread(home, id) {
  return withHistory(home, db => {
    const base = db.prepare(`SELECT t.id,t.updated_at,t.history_mode,t.source,t.originator,t.archived,t.rollout_path
      FROM threads t WHERE t.id=?`).get(id);
    if (!base) return { thread: null, turns: [] };
    const turn = latestTurnForRow(db, base);
    const row = turn ? { ...base, ...turn } : base;
    const thread = asThread(row);
    if (!recoverable(row)) thread.kind = "other";
    return { thread, endedAtQuota: thread.kind === "codex" && endedAtQuota(row), turns: row.turn_id ? [{ id: row.turn_id, status: row.status,
      startedAt: row.started_at, completedAt: row.completed_at, error: row.error_json ? JSON.parse(row.error_json) : null }] : [] };
  });
}

function desktopPid(output, bundle) {
  const processes = new Map();
  for (const line of output.trim().split("\n")) {
    const m = /^\s*(\d+)\s+(\d+)\s+(.+?)\s*$/.exec(line);
    if (!m) throw busyError();
    processes.set(Number(m[1]), { parent: Number(m[2]), exe: m[3] });
  }
  const apps = [...processes].filter(([, p]) => /\/(?:ChatGPT|Codex)$/.test(p.exe));
  if (apps.length !== 1 || apps[0][1].exe !== path.posix.join(bundle, "Contents", "MacOS", path.posix.basename(bundle, ".app"))) throw busyError();
  const [pid] = apps[0];
  for (const [id, p] of processes) {
    if (path.posix.basename(p.exe) !== "codex") continue;
    let parent = id;
    const seen = new Set();
    while (parent && parent !== pid && !seen.has(parent)) {
      seen.add(parent);
      parent = processes.get(parent)?.parent;
    }
    if (parent !== pid) throw busyError();
  }
  return pid;
}

async function readActiveUsage(readAuth) {
  const { identity, parsed } = await readAuth();
  const id = identity.userId;
  if (!id || !parsed.tokens.access_token) throw new Error("当前登录身份无法确认。");
  let response;
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      response = await requestJson(USAGE_URL, { headers: {
        Authorization: `Bearer ${parsed.tokens.access_token}`, "ChatGPT-Account-Id": id,
      } });
      if (response.status === 200 || ![408, 500, 502, 503, 504].includes(response.status)) break;
    } catch (error) {
      if (attempt > 0 || !error?.retryable) throw new Error("当前账号在线额度尚未确认。");
    }
    if (attempt === 0) await new Promise((resolve) => setTimeout(resolve, 750));
  }
  if (response?.status !== 200) throw new Error("当前账号在线额度尚未确认。");
  const { data } = response;
  const q = parseUsage(data, id);
  const exhausted = q.allowed === false || q.limitReached === true || [q.session, q.weekly]
    .some(w => w?.usedPercent === 100 && w.resetsAt * 1000 > Date.now());
  return { accountId: id, exhausted, ordinaryUsageAllowed: availability(q), rateLimits: { primary: q.session, secondary: q.weekly } };
}

function createMacRecovery({ home, goals, readAuth, run = exec, resolveExecutable = resolveLoginExecutable }) {
  let runtime;
  async function resolveRuntime() {
    if (runtime) return runtime;
    const executable = await resolveExecutable();
    const bundle = executable.match(/^(.+?\/(?:ChatGPT|Codex)\.app)\/Contents\/Resources\//)?.[1];
    if (!bundle) throw new Error("未找到与 Codex 匹配的 Mac 桌面应用。");
    const { stdout } = await run(executable, ["queue", "--help"], { timeout: 5000 });
    if (!stdout.includes("--thread") || !stdout.includes("--message")) throw new Error("此 Codex 版本缺少对话队列，请更新桌面版。");
    return runtime = { executable, bundle };
  }
  async function openThread(id, wake, bundle) {
    if (!uuid.test(id)) throw new Error("无效的 Codex 对话 ID。");
    const url = wake ? `codex://threads/wake/${id}` : `codex://threads/${id}?hostId=local`;
    await run("/usr/bin/open", ["-a", bundle, "-u", url], { timeout: 8000 });
  }
  return {
    reset() { runtime = null; },
    listThreads: () => listThreads(home),
    historyCaughtUp: () => historyCaughtUp(home),
    readThread: async id => ({ ...readThread(home, id), goal: await goals.readGoal(id) }),
    listGoals: goals.listGoals,
    resumeGoal: goals.resumeGoal,
    readUsage: () => readActiveUsage(readAuth),
    async beforeQuit(checkJobs) {
      const { bundle } = await resolveRuntime();
      const { stdout } = await run("/bin/ps", ["-xo", "pid=,ppid=,comm="], { timeout: 5000 });
      const pid = desktopPid(stdout, bundle);
      if (!await checkJobs() || listThreads(home).unavailableSources.length) throw busyError();
      if (!historyCaughtUp(home)) throw Object.assign(busyError(), { reason: "history-not-synced" });
      return { pid, bundle };
    },
    async continueThread(id, prompt, beforeSend, expectedTurn) {
      const { executable, bundle } = await resolveRuntime();
      if (!uuid.test(id)) throw new Error("无效的 Codex 对话 ID。");
      await beforeSend();
      const fresh = readThread(home, id);
      const queued = withHistory(home, db => {
        const row = db.prepare("SELECT rollout_path FROM threads WHERE id=?").get(id);
        const physicalId = pairedPhysicalId(id, row?.rollout_path);
        const ids = physicalId ? [id, physicalId] : [id];
        return !!db.prepare(`SELECT 1 FROM queue.queued_items WHERE thread_id IN (${ids.map(() => "?").join(",")}) LIMIT 1`).get(...ids);
      });
      if (fresh.thread?.kind !== "codex" || fresh.thread.status.type !== "idle" || fresh.turns[0]?.id !== expectedTurn || queued) throw busyError();
      await run(executable, ["queue", "--thread", id, "--message", prompt], {
        env: { ...process.env, CODEX_HOME: home }, timeout: 15000, maxBuffer: 65536,
      });
      await beforeSend();
      await openThread(id, true, bundle);
    },
    // Confirm that the newly observed turn starts with our queued input.
    confirmContinuation: (id, turnId, prompt) => withHistory(home, db => {
      const row = db.prepare("SELECT rollout_path FROM threads WHERE id=?").get(id);
      const physicalId = pairedPhysicalId(id, row?.rollout_path);
      const ids = physicalId ? [id, physicalId] : [id];
      return !!db.prepare(`SELECT 1 FROM history.thread_turns v
        JOIN history.thread_items i ON i.thread_id=v.thread_id AND i.turn_id=v.turn_id AND i.item_id=v.first_user_item_id
        WHERE v.thread_id IN (${ids.map(() => "?").join(",")}) AND v.turn_id=? AND i.item_type='userMessage'
        AND json_extract(i.item_json,'$.content[0].text')=?`).get(...ids, turnId, prompt);
    }),
    navigateAfterQueue: true,
    openThread: async id => openThread(id, false, (await resolveRuntime()).bundle),
  };
}

module.exports = { createMacRecovery, listThreads, readThread, desktopPid };
