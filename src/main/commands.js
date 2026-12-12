const { spawn } = require("node:child_process");

function runProcess(command, args = [], stdinText = "", { timeoutMs = 30000, sanitizeError = false } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { windowsHide: true });
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    let stdout = "";
    let stderr = "";
    let settled = false;
    const timer = timeoutMs > 0
      ? setTimeout(() => {
          if (settled) return;
          settled = true;
          try { child.kill(); } catch { /* Best-effort kill on timeout. */ }
          const error = new Error(`${command} timed out after ${timeoutMs}ms`);
          error.code = "ETIMEDOUT";
          reject(error);
        }, timeoutMs)
      : null;
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("error", (err) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      reject(err);
    });
    child.on("close", (code) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      if (code === 0) {
        resolve(stdout.trim());
        return;
      }
      const message = sanitizeError
        ? `${command} exited with ${code}`
        : (stderr || stdout || `${command} exited with ${code}`).trim();
      const error = new Error(message);
      error.exitCode = code;
      reject(error);
    });
    child.stdin.end(stdinText);
  });
}

function runPowerShell(script, stdinText = "", options = {}) {
  return runProcess(
    "powershell.exe",
    ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command",
      "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false);\n" + script],
    stdinText,
    options
  );
}

function wait(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

module.exports = {
  runProcess,
  runPowerShell,
  wait,
};
