# This changes the current user's installation. Only run on a fresh hosted VM.
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a disposable GitHub-hosted Windows runner.'
}
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$installer = (Resolve-Path "release\CapySwitch-Setup-$version.exe").Path
$store = "$env:APPDATA\coding-auth"
$oldGravity = "$env:LOCALAPPDATA\Coding Auth\Antigravity"
$newGravity = "$store\antigravity"
$setup = 'HKCU:\Software\local.codingauth.desktop\Setup'
$registration = 'HKCU:\Software\CapySwitch\CapySwitch'
$destination = "$env:RUNNER_TEMP\Custom Path\CapySwitch"
$exe = "$destination\CapySwitch.exe"
$env:CODEX_HOME = "$env:RUNNER_TEMP\coding-auth-home"
foreach ($path in @($store, $oldGravity, $setup, $registration, $destination, $env:CODEX_HOME)) {
    if (Test-Path $path) { throw 'A clean Windows profile is required.' }
}

function Invoke-Setup([string]$program, [string]$options) {
    $process = Start-Process $program -ArgumentList $options -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Setup failed with code $($process.ExitCode)" }
}

# Exercise the installed GUI executable with piped stdin, as agy's Windows
# status line does. A direct invocation of the debug exe misses cmd quoting.
function Test-PlanCallback {
    $profileDir = Join-Path $env:RUNNER_TEMP 'usage-probe-test & spaces'
    New-Item -ItemType Directory -Path $profileDir | Out-Null
    Copy-Item 'src-tauri/src/antigravity/plan-status.cmd' $profileDir
    $result = Join-Path $profileDir '.capyswitch-plan'
    $start = [Diagnostics.ProcessStartInfo]::new($env:ComSpec)
    $start.UseShellExecute = $false
    $start.CreateNoWindow = $true
    $start.WorkingDirectory = $profileDir
    $start.RedirectStandardInput = $true
    $start.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
    $start.RedirectStandardError = $true
    $start.Environment['HOME'] = $profileDir
    $start.Environment['USERPROFILE'] = $profileDir
    $start.Environment['AGY_CLI_FORCE_FILE_TOKEN_STORAGE'] = '1'
    $start.Environment['CAPYSWITCH_STATUS_EXE'] = $exe
    $start.Environment['CAPYSWITCH_EXPECTED_IDENTITY'] = [Convert]::ToHexString(
        [Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes('fixture@example.test'))).ToLowerInvariant()
    $start.ArgumentList.Add('/d')
    $start.ArgumentList.Add('/c')
    # Compare the old quoted argv with the single-token command. Whether the
    # old form works depends on how the shell's caller escapes its arguments.
    $start.ArgumentList.Add('.\plan-status.cmd')
    foreach ($case in @(
        @{legacy=$true; email='fixture@example.test'},
        @{legacy=$false; email='different@example.test'},
        @{legacy=$false; email='fixture@example.test'}
    )) {
        $email = $case.email
        $start.ArgumentList[2] = if ($case.legacy) { '"%CAPYSWITCH_STATUS_EXE%" --capyswitch-plan-status' } else { '.\plan-status.cmd' }
        $child = [Diagnostics.Process]::Start($start)
        try {
            $child.StandardInput.Write((@{email=$email; plan_tier='Pro'} | ConvertTo-Json -Compress))
            $child.StandardInput.Close()
        } catch {
            if (!$case.legacy) { throw }
        }
        if (!$child.WaitForExit(10000)) { $child.Kill($true); throw 'Status command timed out' }
        if ($case.legacy) {
            Write-Host "Legacy quoted callback returned a plan: $(Test-Path $result)"
            if (Test-Path $result) { Remove-Item -LiteralPath $result }
            continue
        }
        if ($child.ExitCode -ne 0) { throw 'Failed to run installed status callback' }
        if ($email -eq 'different@example.test' -and (Test-Path $result)) { throw 'Plan attributed to wrong user' }
    }
    if ((Get-Content $result -Raw) -cne 'Google AI Pro') { throw 'No verified plan from status callback' }
    Write-Host 'Installed Windows plan callback validated via cmd /c and piped JSON'
}

# An explicitly selected CodexAuth folder must be rejected before any file or registration changes.
$originalDir = Join-Path $env:RUNNER_TEMP 'Original CodexAuth'
New-Item -ItemType Directory -Path $originalDir | Out-Null
$originalExe = Join-Path $originalDir 'codexauth-switch.exe'
Set-Content -LiteralPath $originalExe -Value 'original installation' -NoNewline
$blocked = Start-Process -FilePath $installer -ArgumentList "/S /D=$originalDir" -WindowStyle Hidden -Wait -PassThru
if ($blocked.ExitCode -eq 0 -or (Get-Content -Raw -LiteralPath $originalExe) -ne 'original installation' -or
    (Test-Path "$originalDir\CapySwitch.exe") -or (Test-Path $registration)) {
    throw 'CapySwitch did not protect the existing CodexAuth folder.'
}

$otherDir = Join-Path $env:RUNNER_TEMP 'Other application'
New-Item -ItemType Directory -Path $otherDir | Out-Null
$foreign = Join-Path $otherDir 'uninstall.exe'
Set-Content -LiteralPath $foreign -Value 'another application' -NoNewline
$blocked = Start-Process $installer -ArgumentList "/S /D=$otherDir" -Wait -PassThru
if ($blocked.ExitCode -eq 0 -or (Get-Content -Raw -LiteralPath $foreign) -ne 'another application' -or
    (Test-Path "$otherDir\CapySwitch.exe") -or (Test-Path $registration)) {
    throw 'Setup replaced an unrelated uninstaller.'
}

# The chosen folder can contain unrelated files before the first installation.
New-Item -ItemType Directory -Path "$destination\User files\Nested" -Force | Out-Null
$keepFiles = @("$destination\keep.txt", "$destination\User files\Nested\example.dat")
foreach ($file in $keepFiles) {
    Set-Content -LiteralPath $file -Value 'preserve this file' -NoNewline
}
function Assert-UnrelatedFiles {
    foreach ($file in $keepFiles) {
        if ((Get-Content -LiteralPath $file -Raw) -cne 'preserve this file') {
            throw 'Setup or removal changed an unrelated file.'
        }
    }
}

New-Item -ItemType Directory -Path "$store\accounts" -Force | Out-Null
$index = "$store\accounts.json"
$blob = "$store\accounts\sentinel.dpapi"
Set-Content $index '{"version":1,"accounts":[],"settings":{"language":"zh-CN","autoSwitchCountdownSeconds":73}}' -Encoding utf8NoBOM
Set-Content $blob 'synthetic data' -NoNewline
$original = (Get-FileHash $blob).Hash

# Synthetic v1 vault in the old local directory. Do not use native logins.
New-Item -ItemType Directory -Path $oldGravity -Force | Out-Null
$raw = [Text.Encoding]::UTF8.GetBytes('{"access_token":"synthetic-only","id_token_email":"fixture@example.com"}')
$encrypted = [Convert]::ToBase64String([Security.Cryptography.ProtectedData]::Protect(
    $raw, $null, [Security.Cryptography.DataProtectionScope]::CurrentUser))
$digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData(
    [Text.Encoding]::UTF8.GetBytes('at:synthetic-only'))).ToLowerInvariant()
@{version=1; accounts=@(@{id=[guid]::NewGuid().ToString(); displayName='Migration test';
  digest=$digest; credentialsEnc=$encrypted; createdAt=1; updatedAt=1})} |
    ConvertTo-Json -Depth 5 | Set-Content -LiteralPath "$oldGravity\vault.json" -Encoding utf8NoBOM
$oldHash = (Get-FileHash "$oldGravity\vault.json").Hash

foreach ($lang in @('en', 'zh-CN')) {
    $options = "/S /LANG=$lang"
    if ($lang -eq 'en') {
        $options += " /D=$destination"
    } else {
        # Exercise fallback to the quoted uninstall location when the saved path is stale.
        Set-Item -LiteralPath $registration -Value "$env:RUNNER_TEMP\missing-install"
    }
    $before = (Get-FileHash $index).Hash
    Invoke-Setup $installer $options
    Assert-UnrelatedFiles
    if ((Get-Item $registration).GetValue('') -ne $destination -or !(Test-Path $exe)) { throw 'Lost custom path' }
    if ($lang -eq 'en') { Test-PlanCallback }
    if ((Get-FileHash $index).Hash -ne $before -or (Get-FileHash $blob).Hash -ne $original) { throw 'Setup edited account data' }
    if ((Get-Item $setup).GetValue('PendingLanguage') -ne $lang) { throw 'Missing installer language' }
    Invoke-Setup $exe '--verify-store'
    if ((Get-Item $setup).GetValue('PendingLanguage') -ne $lang) { throw 'Read-only verification consumed language' }
    $app = Start-Process $exe -PassThru
    try {
        $deadline = (Get-Date).AddSeconds(30)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited -or (Get-Date) -gt $deadline) { throw "Failed to open in $lang" }
        } while (!$app.MainWindowHandle -or (Get-Item $setup).GetValue('PendingLanguage'))
        while (!(Test-Path "$newGravity\local-v1.imported")) {
            if ($app.HasExited -or (Get-Date) -gt $deadline) { throw 'Antigravity migration did not finish' }
            Start-Sleep -Milliseconds 100
        }
        $rows = (Get-Content "$newGravity\vault.json" -Raw | ConvertFrom-Json).accounts
        if ($rows.Count -ne 1 -or $rows[0].credentialsEnc -cne $encrypted -or
            (Get-FileHash "$oldGravity\vault.json").Hash -ne $oldHash -or
            !(Test-Path "$newGravity\backups\latest.json")) { throw 'Antigravity data changed during migration' }
        $settings = (Get-Content $index -Raw | ConvertFrom-Json).settings
        if ($settings.language -ne $lang -or $settings.autoSwitchCountdownSeconds -ne 73) { throw 'Unexpected settings' }
    } finally {
        if (!$app.HasExited) { $app.Kill($true); $app.WaitForExit() }
    }
}

$before = (Get-FileHash $index).Hash
Invoke-Setup $installer '/S'
Assert-UnrelatedFiles
if ((Get-Item $setup).GetValue('PendingLanguage')) { throw 'Silent update reset the language' }
Invoke-Setup "$destination\uninstall.exe" '/S'
Assert-UnrelatedFiles
if ((Test-Path $exe) -or (Test-Path "$destination\uninstall.exe")) { throw 'Uninstall left program files behind' }
if ((Get-FileHash $index).Hash -ne $before -or (Get-FileHash $blob).Hash -ne $original) { throw 'Lost account data' }

if (!(Test-Path "$newGravity\vault.json") -or (Get-FileHash "$oldGravity\vault.json").Hash -ne $oldHash) {
    throw 'Lost Antigravity vault during upgrade or uninstall'
}

# Exercise in-place rename from a registered Coding Auth installation.
$legacyDir = "$env:RUNNER_TEMP\Legacy Coding Auth"
$legacyExe = "$legacyDir\Coding Auth.exe"
$legacyUninst = "$legacyDir\uninstall.exe"
$legacyUninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Coding Auth'
$legacyKey = 'HKCU:\Software\Coding Auth\Coding Auth'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
New-Item -ItemType Directory -Path $legacyDir -Force | Out-Null
Set-Content -LiteralPath $legacyExe -Value 'legacy binary' -NoNewline
Set-Content -LiteralPath $legacyUninst -Value 'legacy uninstaller' -NoNewline
New-Item -Path $legacyUninstKey -Force | Out-Null
Set-ItemProperty -Path $legacyUninstKey -Name 'DisplayName' -Value 'Coding Auth'
Set-ItemProperty -Path $legacyUninstKey -Name 'MainBinaryName' -Value 'Coding Auth.exe'
Set-ItemProperty -Path $legacyUninstKey -Name 'InstallLocation' -Value "`"$legacyDir`""
Set-ItemProperty -Path $legacyUninstKey -Name 'UninstallString' -Value "`"$legacyUninst`""
New-Item -Path $legacyKey -Force | Out-Null
Set-Item -LiteralPath $legacyKey -Value $legacyDir
if (!(Test-Path $runKey)) { New-Item -Path $runKey -Force | Out-Null }
Set-ItemProperty -Path $runKey -Name 'Coding Auth' -Value "$legacyExe --coding-auth-startup"
$shell = New-Object -ComObject WScript.Shell
$legacyDesktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Coding Auth.lnk'
$shortcut = $shell.CreateShortcut($legacyDesktopLnk)
$shortcut.TargetPath = $legacyExe
$shortcut.Save()
Invoke-Setup $installer '/S'
if (!(Test-Path "$legacyDir\CapySwitch.exe") -or (Test-Path $legacyExe)) { throw 'Failed to replace Coding Auth binary in place' }
if (Test-Path $legacyUninstKey) { throw 'Left Coding Auth uninstall registration behind' }
if (Test-Path $legacyKey) { throw 'Left Coding Auth install key behind' }
if (Test-Path $legacyDesktopLnk) { throw 'Left Coding Auth desktop shortcut behind' }
$runValues = Get-ItemProperty -Path $runKey
if ($null -ne $runValues.PSObject.Properties['Coding Auth'] -or
    $runValues.CapySwitch -ne "`"$legacyDir\CapySwitch.exe`" --capyswitch-startup") {
    throw 'Failed to migrate Coding Auth startup entry'
}
if ((Get-FileHash $index).Hash -ne $before -or (Get-FileHash $blob).Hash -ne $original) { throw 'Rename edited account data' }
Invoke-Setup "$legacyDir\uninstall.exe" '/S'
if (Test-Path "$legacyDir\CapySwitch.exe") { throw 'Uninstall after rename left the executable behind' }
