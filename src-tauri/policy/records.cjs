const shared = require("../../src/quota/local-records.js");
const { task } = require("./runtime.cjs");
function createRecordCache() {
  const cache = new Map();
  return async ({ path, size, mtimeMs }) => {
    const old = cache.get(path);
    if (old?.size === size && old.mtimeMs === mtimeMs) return old.value;
    const value = { events: [], resets: [] };
    for (const { timestamp, payload } of await task("rollout", path)) {
      const ms = Date.parse(timestamp);
      if (!Number.isFinite(ms)) continue;
      const rates = shared.bucketsFromRecord(payload);
      if (rates.length) value.events.push({ timestamp, ms, rates });
      for (const row of [...rates, payload]) {
        const reset = shared.normalizeResetCredits(
          row.rateLimitResetCredits ?? row.rate_limit_reset_credits,
          timestamp,
        );
        if (reset) value.resets.push(reset);
      }
    }
    cache.set(path, { size, mtimeMs, value });
    if (cache.size > 512) cache.delete(cache.keys().next().value);
    return value;
  };
}
module.exports = { ...shared, createRecordCache };
