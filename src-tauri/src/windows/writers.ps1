$ErrorActionPreference = 'Stop'
$conflicts = @(Get-CimInstance Win32_Process | Where-Object {
  $_.Name -ieq 'codex.exe' -or ($_.Name -ieq 'ChatGPT.exe' -and (
    -not $_.ExecutablePath -or $_.ExecutablePath -match '[\\/]OpenAI[.\\/]Codex'))
})
