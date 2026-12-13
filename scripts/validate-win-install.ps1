# This changes the current user's installation. Only run on a fresh hosted VM.
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a disposable GitHub-hosted Windows runner.'
}
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$installer = (Resolve-Path "release\CodexAuthSwitch-Setup-$version.exe").Path
$store = "$env:APPDATA\codex-auth-switcher"
$setup = 'HKCU:\Software\local.codexauth.switch\Setup'
$registration = 'HKCU:\Software\codexauth\CodexAuth Switch'
$destination = "$env:RUNNER_TEMP\自定义目录\Custom Path"
$default = "$env:LOCALAPPDATA\CodexAuth Switch"
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\CodexAuth Switch'
$exe = "$destination\codexauth-switch.exe"
$env:CODEX_HOME = "$env:RUNNER_TEMP\codexauth-home"
foreach ($path in @($store, $setup, $registration, $destination, $default, $uninstallKey, $env:CODEX_HOME, 'HKCU:\Software\4e864453-a024-5deb-984d-79e3d6d5915e')) {
    if (Test-Path $path) { throw 'A clean Windows profile is required.' }
}

function Invoke-Setup([string]$program, [string]$options) {
    $process = Start-Process $program -ArgumentList $options -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Setup failed with code $($process.ExitCode)" }
}

New-Item -ItemType Directory -Path "$store\accounts" -Force | Out-Null
$index = "$store\accounts.json"
$blob = "$store\accounts\sentinel.dpapi"
Set-Content $index '{"version":1,"accounts":[],"settings":{"language":"zh-CN","autoSwitchCountdownSeconds":73}}' -Encoding utf8NoBOM
Set-Content $blob 'synthetic data' -NoNewline
$original = (Get-FileHash $blob).Hash

foreach ($lang in @('en', 'zh-CN')) {
    $options = "/S /LANG=$lang"
    if ($lang -eq 'en') { $options += " /D=$destination" }
    $before = (Get-FileHash $index).Hash
    Invoke-Setup $installer $options
    if ((Get-Item $registration).GetValue('') -ne $destination -or !(Test-Path $exe)) { throw 'Lost custom path' }
    if ((Get-Item $uninstallKey).GetValue('InstallLocation').Trim('"') -ne $destination) { throw 'Incorrect uninstall path' }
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
        $settings = (Get-Content $index -Raw | ConvertFrom-Json).settings
        if ($settings.language -ne $lang -or $settings.autoSwitchCountdownSeconds -ne 73) { throw 'Unexpected settings' }
    } finally {
        if (!$app.HasExited) { $app.Kill($true); $app.WaitForExit() }
    }
}

$before = (Get-FileHash $index).Hash
# A stale primary path must not hide a working quoted InstallLocation.
Set-Item -Path $registration -Value "$env:RUNNER_TEMP\Missing installation"
Invoke-Setup $installer '/S'
if ((Get-Item $registration).GetValue('') -ne $destination -or (Test-Path $default)) { throw 'Upgrade ignored existing installation' }
if ((Get-Item $setup).GetValue('PendingLanguage')) { throw 'Silent update reset the language' }
# An incomplete registration may only retain the standard uninstaller path.
Set-Item -Path $registration -Value ''
Remove-ItemProperty -Path $uninstallKey -Name InstallLocation
Invoke-Setup $installer '/S'
if ((Get-Item $registration).GetValue('') -ne $destination -or (Test-Path $default)) { throw 'Uninstaller path fallback failed' }
Invoke-Setup "$destination\uninstall.exe" '/S'
if (Test-Path $exe) { throw 'Uninstall left the executable behind' }
# With no existing executable, passive setup must skip the directory dialog
# and use the default instead of recreating a previously uninstalled copy.
Invoke-Setup $installer '/P /NS'
if (!(Test-Path "$default\codexauth-switch.exe") -or (Test-Path $exe)) { throw 'Stale custom path reused' }
Invoke-Setup "$default\uninstall.exe" '/S'
if ((Get-FileHash $index).Hash -ne $before -or (Get-FileHash $blob).Hash -ne $original) { throw 'Lost account data' }
