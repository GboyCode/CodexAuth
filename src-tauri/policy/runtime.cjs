const { Buffer } = require("buffer/");
const pending = new Map(),
  timers = new Map(),
  streams = new Map();
let sequence = 0;
function unwrap(data) {
  if (data.error) throw Object.assign(new Error(data.error.message), data.error);
  return data.value;
}
function native(op, ...args) {
  return unwrap(JSON.parse(__host(op, JSON.stringify(args), 0)));
}
function task(op, ...args) {
  const id = ++sequence;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    try {
      unwrap(JSON.parse(__host(op, JSON.stringify(args), id)));
    } catch (e) {
      pending.delete(id);
      reject(e);
    }
  });
}
function timer(fn, ms, repeat) {
  const id = ++sequence;
  timers.set(id, { fn, at: Date.now() + ms, repeat: repeat ? ms : 0 });
  return id;
}
const env = native("environment");
const process = {
  platform: env.platform,
  arch: env.arch,
  env: env.env,
  argv: [],
  getuid: () => env.uid,
  kill: (pid, signal) => native("terminateDesktop", pid, signal),
};
class AbortController {
  constructor() {
    const listeners = new Set();
    this.signal = {
      aborted: false,
      addEventListener: (name, fn) => listeners.add(fn),
      removeEventListener: (name, fn) => listeners.delete(fn),
    };
    this.abort = () => {
      this.signal.aborted = true;
      for (const fn of listeners) fn();
      listeners.clear();
    };
  }
}
class URL {
  constructor(url) {
    const { pairs, ...parsed } = native("url", url);
    Object.assign(this, parsed);
    this.searchParams = { get: (name) => pairs.find(([k]) => k === name)?.[1] ?? null };
  }
}
Object.assign(globalThis, {
  Buffer,
  process,
  AbortController,
  URL,
  setTimeout: (fn, ms = 0) => timer(fn, ms, false),
  setInterval: (fn, ms) => timer(fn, ms, true),
  clearInterval: (id) => timers.delete(id),
  clearTimeout: (id) => timers.delete(id),
  console: { warn: () => {}, error: () => {}, log: () => {} },
});
function dispatch(msg) {
  if (msg.kind === "result") {
    const call = pending.get(msg.id);
    if (!call) return;
    pending.delete(msg.id);
    try {
      call.resolve(unwrap(msg.data));
    } catch (e) {
      call.reject(e);
    }
  } else if (msg.kind === "stream") streams.get(msg.id)?.(msg.event, msg.data);
}
function tick() {
  const now = Date.now();
  for (const [id, t] of timers) {
    if (t.at > now) continue;
    if (t.repeat) t.at = now + t.repeat;
    else timers.delete(id);
    t.fn();
  }
}
function delay() {
  let next = Date.now() + 60000;
  for (const t of timers.values()) next = Math.min(next, t.at);
  return Math.max(1, next - Date.now());
}
module.exports = { native, task, dispatch, tick, delay, streams, env, next: () => ++sequence };
