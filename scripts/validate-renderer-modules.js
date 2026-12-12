const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "../src/ui");
const modules = new Set(fs.readdirSync(root, { recursive: true }).filter(name => name.endsWith(".mjs")));
const visited = new Set();

function visit(file, stack = []) {
  assert.ok(modules.has(file), "Missing local renderer module " + file);
  assert.ok(!stack.includes(file), "Circular imports " + [...stack, file].join(" -> "));
  if (visited.has(file)) return;
  visited.add(file);
  const source = fs.readFileSync(path.join(root, file), "utf8");
  for (const match of source.matchAll(/^import\s+(?:[^;]*?\s+from\s+)?["']([^"']+)["']/gm)) {
    const child = path.join(path.dirname(file), match[1]);
    visit(child, [...stack, file]);
  }
}

for (const page of ["index.html", "widget.html"]) {
  const html = fs.readFileSync(path.join(root, page), "utf8");
  const entry = html.match(/<script type="module" src="([^"]+)"/)?.[1];
  assert.ok(entry, "Missing renderer entry in " + page);
  visit(path.normalize(entry));
}
assert.deepEqual(visited, modules, "Every renderer module should be reachable from a page");

async function verifyRefreshQueue() {
  const { createRefreshQueue } = await import("../src/ui/shared/refresh.mjs");
  const calls = [];
  const first = Promise.withResolvers();
  const refresh = createRefreshQueue(async force => {
    calls.push(force);
    return calls.length === 1 ? first.promise : "latest";
  });
  const background = refresh();
  assert.equal(refresh({ queue: false }), background, "a timer tick joins the active request");
  const next = refresh();
  assert.equal(refresh({ force: true }), next);
  for (let i = 0; i < 100; i++) assert.equal(refresh(), next);
  await Promise.resolve();
  assert.deepEqual(calls, [false], "no concurrent read");
  first.reject(new Error("offline"));
  await assert.rejects(background, /offline/);
  assert.equal(await next, "latest");
  assert.deepEqual(calls, [false, true], "one trailing read preserves manual refresh after failure");
  assert.equal(await refresh(), "latest");
  assert.deepEqual(calls, [false, true, false], "manual refresh is not sticky");
}

verifyRefreshQueue().then(() => {
  console.log("Renderer checks passed:", visited.size, "reachable modules, no cycles, queued refreshes and failure recovery.");
}).catch(error => { console.error(error); process.exitCode = 1; });
