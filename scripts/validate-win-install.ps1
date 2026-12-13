# This changes the current user's installation. Only run on a fresh hosted VM.
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Requires a disposable GitHub-hosted Windows runner.'
}
$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
$installer = (Resolve-Path "release\CodingAuth-Setup-$version.exe").Path
$store = "$env:APPDATA\coding-auth"
$setup = 'HKCU:\Software\local.codingauth.desktop\Setup'
$registration = 'HKCU:\Software\Coding Auth\Coding Auth'
$destination = "$env:RUNNER_TEMP\Custom Path\Coding Auth"
$exe = "$destination\Coding Auth.exe"
$env:CODEX_HOME = "$env:RUNNER_TEMP\coding-auth-home"
foreach ($path in @($store, $setup, $registration, $destination, $env:CODEX_HOME)) {
    if (Test-Path $path) { throw 'A clean Windows profile is required.' }
}

function Invoke-Setup([string]$program, [string]$options) {
    $process = Start-Process $program -ArgumentList $options -PassThru -Wait
    if ($process.ExitCode -ne 0) { throw "Setup failed with code $($process.ExitCode)" }
}

# An explicitly selected CodexAuth folder must be rejected before any file or registration changes.
$originalDir = Join-Path $env:RUNNER_TEMP 'Original CodexAuth'
New-Item -ItemType Directory -Path $originalDir | Out-Null
$originalExe = Join-Path $originalDir 'codexauth-switch.exe'
Set-Content -LiteralPath $originalExe -Value 'original installation' -NoNewline
$blocked = Start-Process -FilePath $installer -ArgumentList "/S /D=$originalDir" -WindowStyle Hidden -Wait -PassThru
if ($blocked.ExitCode -eq 0 -or (Get-Content -Raw -LiteralPath $originalExe) -ne 'original installation' -or
    (Test-Path "$originalDir\Coding Auth.exe") -or (Test-Path $registration)) {
    throw 'Coding Auth did not protect the existing CodexAuth folder.'
}

New-Item -ItemType Directory -Path "$store\accounts" -Force | Out-Null
$index = "$store\accounts.json"
$blob = "$store\accounts\sentinel.dpapi"
Set-Content $index '{"version":1,"accounts":[],"settings":{"language":"zh-CN","autoSwitchCountdownSeconds":73}}' -Encoding utf8NoBOM
Set-Content $blob 'synthetic data' -NoNewline
$original = (Get-FileHash $blob).Hash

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
    if ((Get-Item $registration).GetValue('') -ne $destination -or !(Test-Path $exe)) { throw 'Lost custom path' }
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
Invoke-Setup $installer '/S'
if ((Get-Item $setup).GetValue('PendingLanguage')) { throw 'Silent update reset the language' }
Invoke-Setup "$destination\uninstall.exe" '/S'
if (Test-Path $exe) { throw 'Uninstall left the executable behind' }
if ((Get-FileHash $index).Hash -ne $before -or (Get-FileHash $blob).Hash -ne $original) { throw 'Lost account data' }
