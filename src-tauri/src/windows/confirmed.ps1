$ErrorActionPreference = 'Stop'
$approved = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__APPROVED__')) | ConvertFrom-Json
$confirmed = @()
try {
  foreach ($entry in $approved) {
    $live = Get-Process -Id $entry.id -ErrorAction SilentlyContinue
    if (-not $live) { continue }
    # Open the process handle before checking identity; Kill uses this same handle.
    $null = $live.Handle
    $confirmed += $live
    if ($live.ProcessName -ine 'codex' -or $live.Path -ine $entry.path -or $live.StartTime.ToUniversalTime().Ticks.ToString() -ne $entry.startedAt) {
      throw 'CODEXAUTH_PROCESS_CHANGED'
    }
  }
  foreach ($live in $confirmed) { if (-not $live.HasExited) { $live.Kill() } }
  $deadline = [DateTime]::UtcNow.AddSeconds(10)
  foreach ($live in $confirmed) {
    $remaining = [Math]::Max(0, [int]($deadline - [DateTime]::UtcNow).TotalMilliseconds)
    if (-not $live.WaitForExit($remaining)) { throw 'CODEXAUTH_PROCESS_EXIT_TIMEOUT' }
  }
} finally { foreach ($live in $confirmed) { $live.Dispose() } }
