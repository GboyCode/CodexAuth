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
    pending ??= { ...Promise.withResolvers(), force: false };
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
