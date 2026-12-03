const assert = require("node:assert/strict");
const { EventEmitter } = require("node:events");
const { PassThrough } = require("node:stream");
const { createWindowsDpapiWorker, DPAPI_WORKER_SCRIPT } = require("../src/windows-dpapi-worker");

(async () => {
  let spawns = 0;
  let killed = 0;
  let failNext = false;

  const spawnMock = () => {
    spawns++;
    const proc = new EventEmitter();
    proc.stdin = new PassThrough();
    proc.stdout = new PassThrough();
    proc.stderr = new PassThrough();
    proc.killed = false;
    proc.exitCode = null;
    proc.kill = () => {
      if (proc.killed) return;
      proc.killed = true;
      proc.exitCode = 1;
      killed++;
      proc.emit("close", 1);
    };
    let buf = "";
    proc.stdin.setEncoding("utf8");
    proc.stdin.on("data", (chunk) => {
      buf += chunk;
      let idx;
      while ((idx = buf.indexOf("\n")) !== -1) {
        const line = buf.slice(0, idx).trim();
        buf = buf.slice(idx + 1);
        if (!line) continue;
        const req = JSON.parse(line);
        if (failNext) {
          failNext = false;
          proc.stdout.write('{"ok":false}\n');
          continue;
        }
        const bytes = Buffer.from(req.data, "base64");
        const out = req.op === "protect"
          ? Buffer.concat([Buffer.from("ENC:"), bytes])
          : bytes.subarray(4);
        proc.stdout.write(JSON.stringify({ ok: true, data: out.toString("base64") }) + "\n");
      }
    });
    return proc;
  };

  const worker = createWindowsDpapiWorker({ spawnProcess: spawnMock, idleTimeoutMs: 50, requestTimeoutMs: 500 });

  // 1. Multiple calls reuse a single warm worker process
  const [c1, c2] = await Promise.all([
    worker.protect("secret-token-1"),
    worker.protect("中文密钥-2"),
  ]);
  assert.equal(spawns, 1, "multiple DPAPI calls share one PowerShell worker");
  assert.equal(await worker.unprotect(c1), "secret-token-1");
  assert.equal(await worker.unprotect(c2), "中文密钥-2");
  assert.equal(spawns, 1);

  // 2. Sanitized error never leaks plaintext
  failNext = true;
  await assert.rejects(worker.unprotect(c1), (err) => !err.message.includes("secret-token-1"));

  // 3. Auto-shuts down on idle and transparently respawns on next call
  await new Promise((r) => setTimeout(r, 90));
  assert.equal(killed, 1, "worker exits after idle timeout");
  assert.equal(await worker.unprotect(c2), "中文密钥-2");
  assert.equal(spawns, 2, "worker transparently respawns after idle shutdown");

  // 4. Verify PowerShell AST syntax on real Windows runners
  if (process.platform === "win32") {
    const { execFileSync } = require("node:child_process");
    execFileSync("powershell.exe", [
      "-NoProfile", "-Command",
      "$tokens=$null;$errors=$null;$null=[System.Management.Automation.Language.Parser]::ParseInput($env:CODEXAUTH_DPAPI_SCRIPT,[ref]$tokens,[ref]$errors);if($errors.Count){throw ($errors|ForEach-Object{$_.ErrorId})}",
    ], { windowsHide: true, env: { ...process.env, CODEXAUTH_DPAPI_SCRIPT: DPAPI_WORKER_SCRIPT } });
  }

  worker.close();
  console.log("Windows DPAPI worker validation passed: process reuse, serialization, sanitized errors and idle shutdown.");
})().catch((error) => { console.error(error); process.exitCode = 1; });
