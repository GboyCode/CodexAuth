$ErrorActionPreference = 'Stop'
$package = Get-AppxPackage -Name 'OpenAI.Codex' -ErrorAction SilentlyContinue | Sort-Object Version -Descending | Select-Object -First 1
$installRoot = if ($package -and $package.InstallLocation) { [IO.Path]::GetFullPath($package.InstallLocation).TrimEnd('\') } else { $null }
function Get-CodexAppProcesses {
  Get-Process -ErrorAction SilentlyContinue | Where-Object {
    try {
      $processPath = $_.Path
      if (-not $processPath) { return $false }
      $fullPath = [IO.Path]::GetFullPath($processPath)
      if ($installRoot -and $fullPath.StartsWith($installRoot + '\', [StringComparison]::OrdinalIgnoreCase)) { return $true }
      return ($_.ProcessName -in @('ChatGPT', 'Codex')) -and ($fullPath -like '*\OpenAI\Codex\*')
    } catch { return $false }
  }
}
$targets = @(Get-CodexAppProcesses)
$all = @(Get-CimInstance Win32_Process)
$owned = @($targets | ForEach-Object { $_.Id })
do {
  $children = @($all | Where-Object { $_.ParentProcessId -in $owned -and $_.ProcessId -notin $owned })
  $owned += @($children | ForEach-Object { $_.ProcessId })
} while ($children.Count -gt 0)
$servers = @($all | Where-Object { $_.Name -ieq 'codex.exe' -and $_.ProcessId -in $owned } | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
$conflicts = @($all | Where-Object {
  $_.ProcessId -notin $owned -and ($_.Name -ieq 'codex.exe' -or ($_.Name -ieq 'ChatGPT.exe' -and (
    -not $_.ExecutablePath -or $_.ExecutablePath -match '[\\/]OpenAI[.\\/]Codex')))
})
