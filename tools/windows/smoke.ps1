#requires -Version 7.2
param([Parameter(Mandatory)][string] $Directory)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Installation smoke checks require a disposable GitHub-hosted runner.'
}
$registry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\gloridifice.e-desktop_is1'
if (Test-Path $registry) { throw 'Pre-existing installation' }
$setup = (Get-Item "$Directory/*-setup.exe").FullName
$portable = "$env:RUNNER_TEMP\便携 package"
$installed = "$env:RUNNER_TEMP\installed 应用"
Expand-Archive (Get-Item "$Directory/*-portable.zip").FullName $portable
$production = "$env:LOCALAPPDATA/e-agent"
$dev = "$env:LOCALAPPDATA/e-agent-dev"
if ((Test-Path $production) -or (Test-Path $dev) -or (Test-Path "$env:APPDATA/e")) { throw 'Expected clean application roots' }
New-Item -ItemType Directory "$env:APPDATA/e/themes" -Force | Out-Null
Set-Content "$env:APPDATA/e/themes/example.toml" '# original'
Set-Content "$env:APPDATA/e/desktop-v1.json" '{}'
& ./target/release/e.exe history list
if ($LASTEXITCODE -or !(Test-Path "$dev/state/history.sqlite3") -or (Test-Path $production)) { throw 'Cargo build touched production storage' }
if ((Test-Path "$dev/config/desktop-v1.json") -or (Get-Content "$dev/config/themes/example.toml") -ne '# original') { throw 'Unexpected development seed' }
Set-Content "$dev/config/themes/example.toml" '# local'
& ./target/release/e.exe history list
if ($LASTEXITCODE -or (Get-Content "$dev/config/themes/example.toml") -ne '# local' -or (Get-Content "$env:APPDATA/e/themes/example.toml") -ne '# original') { throw 'Configuration isolation failed' }
& "$portable/e.exe" history list
if ($LASTEXITCODE -or !(Test-Path "$production/history.sqlite3") -or (Test-Path "$portable/data")) { throw 'Default ZIP must share production storage' }
New-Item -ItemType File "$portable/portable.flag" | Out-Null
& "$portable/e.exe" history list
if ($LASTEXITCODE -or !(Test-Path "$portable/data/state/history.sqlite3")) { throw 'Portable data root failed' }
$before = [Environment]::GetEnvironmentVariable('Path', 'User')
try {
    foreach ($attempt in 1,2) {
        $process = Start-Process $setup -Wait -PassThru -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TASKS=addpath /DIR=`"$installed`""
        if ($process.ExitCode) { throw "Setup failed: $($process.ExitCode)" }
        $entries = [Environment]::GetEnvironmentVariable('Path', 'User') -split ';'
        if (@($entries | Where-Object { $_ -eq $installed }).Count -ne 1) { throw 'Incorrect PATH registration' }
        foreach ($name in 'e.exe','e-desktop.exe','e-server.exe','vcruntime140.dll','e-voice-whisper.exe','e-voice-sensevoice.exe') {
            if ((Get-FileHash "$portable/$name").Hash -ne (Get-FileHash "$installed/$name").Hash) { throw "Setup mismatch: $name" }
        }
    }
    Move-Item $production "$env:LOCALAPPDATA/e-agent-zip-check"
    & "$installed/e.exe" history list
    if ($LASTEXITCODE -or !(Test-Path "$production/history.sqlite3") -or (Test-Path "$installed/data")) { throw 'Installed application did not use shared storage' }
    & "$installed/e-server.exe" --help
    if ($LASTEXITCODE) { throw 'Server startup failed' }
    Set-Content "$installed/user.txt" 'preserve'
} finally {
    if (Test-Path "$installed/unins000.exe") {
        $uninstall = Start-Process "$installed/unins000.exe" -Wait -PassThru -ArgumentList '/VERYSILENT /NORESTART /SUPPRESSMSGBOXES'
        if ($uninstall.ExitCode) { throw 'Uninstall failed' }
    }
}
if ((Test-Path $registry) -or !(Test-Path "$installed/user.txt")) { throw 'Uninstall damaged user files or left registration' }
if ([string]$before -cne [string][Environment]::GetEnvironmentVariable('Path', 'User')) { throw 'PATH was not restored' }
