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
