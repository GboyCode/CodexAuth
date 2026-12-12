$records = @($conflicts | ForEach-Object {
  $entry = $_
  $executable = $entry.ExecutablePath
  $startedAt = $null
  try {
    $live = Get-Process -Id $entry.ProcessId -ErrorAction Stop
    if (($live.ProcessName + '.exe') -ieq $entry.Name) {
      $executable = $live.Path
      $startedAt = $live.StartTime.ToUniversalTime().Ticks.ToString()
    }
  } catch {}
  [pscustomobject]@{ id = [int]$entry.ProcessId; name = $entry.Name; path = $executable; startedAt = $startedAt }
})
ConvertTo-Json -InputObject $records -Compress
