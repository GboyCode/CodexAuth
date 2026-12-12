const {
  WINDOWS_DESKTOP_SCAN,
  WINDOWS_WRITERS_SCAN,
  WINDOWS_CONFLICT_OUTPUT,
  parseProcessRecords,
  canStopConflicts,
  stopConflictsScript,
} = require("../codex-process-guard");
const { MAC_CODEX_APP_NAMES } = require("../platform-support");
const platform = require("./config");
const runtime = require("./runtime");
const commands = require("./commands");

let lastStoppedMacAppName = null;

async function macProcessIsRunning(processName) {
  try {
    const args = typeof process.getuid === "function"
      ? ["-u", String(process.getuid()), "-x", processName]
      : ["-x", processName];
    await commands.runProcess("/usr/bin/pgrep", args);
    return true;
  } catch (error) {
    if (error?.exitCode === 1) return false;
    throw error;
  }
}

async function stopCodexAppMac() {
  lastStoppedMacAppName = null;
  for (const processName of MAC_CODEX_APP_NAMES) {
    if (!(await macProcessIsRunning(processName))) continue;
    if (!lastStoppedMacAppName) lastStoppedMacAppName = processName;
    try {
      const args = typeof process.getuid === "function"
        ? ["-u", String(process.getuid()), "-x", processName]
        : ["-x", processName];
      await commands.runProcess("/usr/bin/pkill", args);
    } catch (error) {
      if (error?.exitCode !== 1) throw error;
    }
  }

  await waitForMacCodexExit();
}

async function waitForMacCodexExit() {
  const deadline = Date.now() + 10000;
  // The desktop exits before its app-server finishes shutting down. Wait for
  // credential writers too, without sending signals to independent CLI jobs.
  const writers = [...MAC_CODEX_APP_NAMES, "codex"];
  while (Date.now() < deadline) {
    const running = await Promise.all(writers.map(macProcessIsRunning));
    if (!running.some(Boolean)) break;
    await commands.wait(150);
  }
  const stillRunning = await Promise.all(writers.map(macProcessIsRunning));
  if (stillRunning.some(Boolean)) {
    throw new Error("仍有 Codex 客户端运行，请等待后台退出，或手动关闭独立 CLI 后重试，凭证尚未切换。");
  }

}

async function startCodexAppMac() {
  const launchErrors = [];
  const preferred = lastStoppedMacAppName
    ? [lastStoppedMacAppName, ...MAC_CODEX_APP_NAMES.filter((name) => name !== lastStoppedMacAppName)]
    : MAC_CODEX_APP_NAMES;
  for (const appName of preferred) {
    try {
      await commands.runProcess("/usr/bin/open", ["-a", appName]);
      return { ok: true, application: appName };
    } catch (error) {
      launchErrors.push(error.message);
    }
  }
  throw new Error(`Cannot find Codex App launcher. ${launchErrors.join(" ")}`.trim());
}

async function restartCodexApp() {
  await stopCodexApp();
  return startCodexApp();
}

async function assertCodexStopped() {
  if (platform.isMac) {
    if ((await Promise.all([...MAC_CODEX_APP_NAMES, "codex"].map(macProcessIsRunning))).some(Boolean)) {
      throw new Error("仍有 Codex 客户端运行，请关闭 Codex App 和 CLI 后重试，凭证尚未切换。");
    }
    return;
  }
  if (!platform.isWindows) throw new Error("Unsupported platform.");
  const conflicts = await readWindowsCodexConflicts(true);
  if (conflicts.length) throw codexProcessConflict(conflicts);
}

function codexProcessConflict(processes) {
  return Object.assign(new Error(runtime.t("仍有 Codex 进程运行（PID：{0}）。请先结束这些进程，再重试切换。", processes.map((p) => p.id).join(", "))),
    { code: "CODEX_PROCESS_CONFLICT", processes });
}

async function readWindowsCodexConflicts(allWriters = false) {
  try {
    return parseProcessRecords(await commands.runPowerShell((allWriters ? WINDOWS_WRITERS_SCAN : WINDOWS_DESKTOP_SCAN) + WINDOWS_CONFLICT_OUTPUT));
  } catch {
    throw Object.assign(new Error(runtime.t("无法检查 Codex 进程，请稍后重试。")), { code: "CODEX_PROCESS_CHECK" });
  }
}

async function stopCodexApp({ confirmConflicts } = {}) {
  if (runtime.accountLogin?.isBusy()) throw new Error("请先完成或取消面板中的账号登录，再切换或重启 Codex。");
  if (platform.isMac) return stopCodexAppMac();
  if (!platform.isWindows) throw new Error("Restart is supported on Windows and macOS only.");
  const conflicts = await readWindowsCodexConflicts();
  if (conflicts.length) {
    if (!confirmConflicts || !canStopConflicts(conflicts)) throw codexProcessConflict(conflicts);
    if (!await confirmConflicts(conflicts)) return false;
    try { await commands.runPowerShell(stopConflictsScript(conflicts)); }
    catch {
      throw Object.assign(new Error(runtime.t("未能结束冲突进程，或进程已变化。请重新检查后再切换。")), { code: "CODEX_PROCESS_STOP", processes: conflicts });
    }
  }
  const script = `
${WINDOWS_DESKTOP_SCAN}
# Recheck after confirmation, before closing any desktop window.
if ($conflicts.Count -gt 0) { ${WINDOWS_CONFLICT_OUTPUT}; exit 0 }
$targets = @($targets) + @($servers)
if ($targets.Count -gt 0) {
  $targets | ForEach-Object { try { $_.CloseMainWindow() | Out-Null } catch {} }
  $graceDeadline = [DateTime]::UtcNow.AddSeconds(1.2)
  do {
    Start-Sleep -Milliseconds 100
    $remaining = @(Get-CodexAppProcesses)
  } while ($remaining.Count -gt 0 -and [DateTime]::UtcNow -lt $graceDeadline)
  if ($remaining.Count -gt 0) {
    $targets | Stop-Process -Force -ErrorAction SilentlyContinue
  }
  $deadline = [DateTime]::UtcNow.AddSeconds(10)
  do {
    Start-Sleep -Milliseconds 150
    $remaining = @(Get-CodexAppProcesses)
  } while ($remaining.Count -gt 0 -and [DateTime]::UtcNow -lt $deadline)
  if ($remaining.Count -gt 0) {
    throw 'Codex App did not fully exit before restart.'
  }
  foreach ($server in $servers) {
    if (-not $server.WaitForExit(10000)) { throw 'Codex app-server did not fully exit.' }
    try { $server.Dispose() } catch {}
  }
}
Write-Output '[]'
`;
  let remaining;
  try { remaining = parseProcessRecords(await commands.runPowerShell(script)); }
  catch { throw Object.assign(new Error(runtime.t("无法关闭 Codex，请手动退出后重试。")), { code: "CODEX_PROCESS_STOP" }); }
  if (remaining.length) throw codexProcessConflict(remaining);
  await assertCodexStopped();
}

function codexProcessDetails(processes) {
  return processes.map((p) => `${p.name} · PID ${p.id}\n${p.path || runtime.t("路径不可读取，请手动关闭")}`).join("\n\n");
}

async function startCodexApp() {
  if (platform.isMac) return startCodexAppMac();
  if (!platform.isWindows) throw new Error("Unsupported platform.");
  const script = `
$ErrorActionPreference = 'Stop'
$alias = Join-Path $env:LOCALAPPDATA 'Microsoft\\WindowsApps\\Codex.exe'
if (Test-Path $alias) {
  Start-Process -FilePath $alias
  exit 0
}
$package = Get-AppxPackage -Name 'OpenAI.Codex' -ErrorAction SilentlyContinue | Sort-Object Version -Descending | Select-Object -First 1
if ($package -and $package.PackageFamilyName) {
  Start-Process -FilePath 'explorer.exe' -ArgumentList "shell:AppsFolder\\$($package.PackageFamilyName)!App"
  exit 0
}
$startApp = Get-StartApps | Where-Object { $_.AppID -like 'OpenAI.Codex_*!App' } | Select-Object -First 1
if ($startApp -and $startApp.AppID) {
  Start-Process -FilePath 'explorer.exe' -ArgumentList "shell:AppsFolder\\$($startApp.AppID)"
  exit 0
}
throw 'Cannot find Codex App launcher.'
`;
  await commands.runPowerShell(script);
  return { ok: true };
}

module.exports = {
  waitForMacCodexExit,
  restartCodexApp,
  assertCodexStopped,
  stopCodexApp,
  codexProcessDetails,
  startCodexApp,
};
