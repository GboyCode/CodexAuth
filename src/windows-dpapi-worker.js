const { spawn } = require("node:child_process");

const DPAPI_WORKER_SCRIPT = [
  "$ErrorActionPreference = 'Stop'",
  "Add-Type -AssemblyName System.Security",
  "$utf8NoBom = New-Object System.Text.UTF8Encoding($false)",
  "[Console]::InputEncoding = $utf8NoBom",
  "[Console]::OutputEncoding = $utf8NoBom",
  "while ($null -ne ($line = [Console]::In.ReadLine())) {",
  "  if ([string]::IsNullOrWhiteSpace($line)) { continue }",
  "  try {",
  "    $req = $line | ConvertFrom-Json",
  "    $bytes = [Convert]::FromBase64String([string]$req.data)",
  "    if ($req.op -eq 'protect') {",
  "      $out = [System.Security.Cryptography.ProtectedData]::Protect($bytes, $null, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)",
  "    } elseif ($req.op -eq 'unprotect') {",
  "      $out = [System.Security.Cryptography.ProtectedData]::Unprotect($bytes, $null, [System.Security.Cryptography.DataProtectionScope]::CurrentUser)",
  "    } else {",
  "      throw 'unsupported op'",
  "    }",
  "    $b64 = [Convert]::ToBase64String($out)",
  "    [Console]::Out.WriteLine(('{\"ok\":true,\"data\":\"' + $b64 + '\"}'))",
  "    [Console]::Out.Flush()",
  "  } catch {",
  "    [Console]::Out.WriteLine('{\"ok\":false}')",
  "    [Console]::Out.Flush()",
  "  }",
  "}",
].join("\n");

function createWindowsDpapiWorker({
  spawnProcess = spawn,
  idleTimeoutMs = 20000,
  requestTimeoutMs = 15000,
} = {}) {
  let child = null;
  let stdoutBuffer = "";
  let idleTimer = null;
  let activeRequest = null;
  let queue = Promise.resolve();

  function clearIdleTimer() {
    if (idleTimer) {
      clearTimeout(idleTimer);
      idleTimer = null;
    }
  }

  function scheduleIdleShutdown() {
    clearIdleTimer();
    if (!child || idleTimeoutMs <= 0) return;
    idleTimer = setTimeout(() => {
      idleTimer = null;
      if (!activeRequest) disposeChild();
    }, idleTimeoutMs);
    idleTimer.unref?.();
  }

  function rejectActive(message) {
    if (!activeRequest) return;
    const req = activeRequest;
    activeRequest = null;
    if (req.timer) clearTimeout(req.timer);
    req.reject(new Error(message));
  }

  function disposeChild() {
    clearIdleTimer();
    const proc = child;
    child = null;
    stdoutBuffer = "";
    if (!proc) return;
    try { proc.stdin?.end(); } catch { /* ignore */ }
    try { proc.kill(); } catch { /* ignore */ }
  }

  function handleLine(line) {
    const trimmed = line.trim();
    if (!trimmed || !activeRequest) return;
    const req = activeRequest;
    activeRequest = null;
    if (req.timer) clearTimeout(req.timer);
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed?.ok === true && typeof parsed.data === "string") {
        req.resolve(parsed.data);
      } else {
        req.reject(new Error("Windows DPAPI operation failed."));
      }
    } catch {
      disposeChild();
      req.reject(new Error("Windows DPAPI worker returned malformed output."));
    }
    scheduleIdleShutdown();
  }

  function ensureChild() {
    if (child && !child.killed && child.exitCode === null) return child;
    stdoutBuffer = "";
    const proc = spawnProcess(
      "powershell.exe",
      ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", DPAPI_WORKER_SCRIPT],
      { windowsHide: true }
    );
    child = proc;
    proc.stdout.setEncoding("utf8");
    proc.stdout.on("data", (chunk) => {
      if (child !== proc) return;
      stdoutBuffer += chunk;
      let idx;
      while ((idx = stdoutBuffer.indexOf("\n")) !== -1) {
        const line = stdoutBuffer.slice(0, idx);
        stdoutBuffer = stdoutBuffer.slice(idx + 1);
        handleLine(line);
      }
    });
    proc.stderr?.on("data", () => {
      // Drain stderr without echoing sensitive diagnostics.
    });
    proc.on("error", () => {
      if (child === proc) child = null;
      clearIdleTimer();
      rejectActive("Windows DPAPI worker process failed to start.");
    });
    proc.on("close", () => {
      if (child === proc) child = null;
      clearIdleTimer();
      rejectActive("Windows DPAPI worker exited unexpectedly.");
    });
    return proc;
  }

  function send(op, base64Data) {
    const task = async () => {
      clearIdleTimer();
      const proc = ensureChild();
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          if (activeRequest?.reject !== reject) return;
          disposeChild();
          rejectActive(`Windows DPAPI ${op} timed out after ${requestTimeoutMs}ms.`);
        }, requestTimeoutMs);
        timer.unref?.();
        activeRequest = { resolve, reject, timer };
        try {
          proc.stdin.write(`${JSON.stringify({ op, data: base64Data })}\n`, "utf8");
        } catch {
          disposeChild();
          rejectActive("Failed to communicate with Windows DPAPI worker.");
        }
      });
    };
    const next = queue.then(task, task);
    queue = next.catch(() => {});
    return next;
  }

  return {
    async protect(plainText) {
      const inputB64 = Buffer.from(String(plainText), "utf8").toString("base64");
      return send("protect", inputB64);
    },
    async unprotect(cipherText) {
      const plainB64 = await send("unprotect", String(cipherText).trim());
      return Buffer.from(plainB64, "base64").toString("utf8");
    },
    close() {
      disposeChild();
      rejectActive("Windows DPAPI worker closed.");
    },
  };
}

module.exports = { createWindowsDpapiWorker, DPAPI_WORKER_SCRIPT };
