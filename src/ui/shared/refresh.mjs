// At most one active read and one trailing read. Manual refreshes keep
// their force flag even when a timer or an IPC notification arrives later.
export function createRefreshQueue(read) {
  let active = null;
  let pending = null;

  function start(batch) {
    const task = Promise.resolve().then(() => read(batch.force));
    active = task.finally(() => {
      active = null;
      if (pending) {
        const next = pending;
        pending = null;
        next.resolve(start(next));
      }
    });
    return active;
  }

  return function request({ force = false, queue = true } = {}) {
    if (!active) return start({ force });
    if (!queue && !force) return active;
    if (!pending) {
      let resolve;
      const promise = new Promise(done => { resolve = done; });
      pending = { promise, resolve, force: false };
    }
    pending.force ||= force;
    return pending.promise;
  };
}

export function createPoll(interval, tick) {
  let timer = null;
  return function sync(enabled) {
    if (!enabled && timer !== null) {
      window.clearInterval(timer);
      timer = null;
    } else if (enabled && timer === null) {
      timer = window.setInterval(() => { if (!document.hidden) tick(); }, interval);
    }
  };
}

// An IPC snapshot may have started before a committed single-account update.
// Retain deltas only for reads already in progress, never across later reads.
const pendingReads = new Set();

export function rememberAccountPatch({ id, patch }) {
  for (const changes of pendingReads) changes.set(id, { ...changes.get(id), ...patch });
}

export async function readAccountSnapshot(load) {
  const changes = new Map();
  pendingReads.add(changes);
  try {
    const snapshot = await load();
    if (changes.size && Array.isArray(snapshot?.accounts)) {
      for (const account of snapshot.accounts) Object.assign(account, changes.get(account.id));
    }
    return snapshot;
  } finally {
    pendingReads.delete(changes);
  }
}
