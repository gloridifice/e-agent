#requires -Version 7.2
param([Parameter(Mandatory)][string] $Directory)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'Installation smoke checks require a disposable GitHub-hosted runner.'
}
function Assert-HistoryRoot([string]$Exe, [string]$StateRoot) {
    $rows = & $Exe history list
    if ($LASTEXITCODE -or $rows -or (Test-Path -LiteralPath $StateRoot)) {
        throw "$Exe should return empty history without creating $StateRoot (exit $LASTEXITCODE)"
    }

    # A missing store looks empty everywhere. Block only the expected root to prove which one was read.
    $blocker = New-Item -ItemType File -Path $StateRoot
    try {
        $PSNativeCommandUseErrorActionPreference = $false
        $failure = & $Exe history list 2>&1 | Out-String
        if ($LASTEXITCODE -ne 1 -or $failure -notmatch 'unsafe history storage path') {
            throw "$Exe did not reject blocked root $StateRoot (exit $LASTEXITCODE): $failure"
        }
    } finally { Remove-Item -LiteralPath $blocker.FullName }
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
$cargoCli = './target/windows-pack/cargo/release/e.exe'
Assert-HistoryRoot $cargoCli "$dev/state"
if (Test-Path $production) { throw 'Cargo build touched production storage' }
if ((Test-Path "$dev/config/desktop-v1.json") -or (Get-Content "$dev/config/themes/example.toml") -ne '# original') { throw 'Unexpected development seed' }
Set-Content "$dev/config/themes/example.toml" '# local'
& $cargoCli history list
if ($LASTEXITCODE -or (Get-Content "$dev/config/themes/example.toml") -ne '# local' -or (Get-Content "$env:APPDATA/e/themes/example.toml") -ne '# original') { throw 'Configuration isolation failed' }
Assert-HistoryRoot "$portable/e.exe" $production
if (Test-Path "$portable/data") { throw 'Default ZIP created private data' }
New-Item -ItemType File "$portable/portable.flag" | Out-Null
Assert-HistoryRoot "$portable/e.exe" "$portable/data/state"
if (Test-Path $production) { throw 'Flagged ZIP touched production storage' }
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
    Assert-HistoryRoot "$installed/e.exe" $production
    if (Test-Path "$installed/data") { throw 'Installed application created private data' }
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
