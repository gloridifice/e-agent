#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$TargetDir, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$archive = 'sherpa-onnx-v1.12.39-win-x64-static-MT-Release-lib'
$sha256 = '2ed08b1b475e8b1ee90555c64c1bcd55e65639a2876bdb14cbd01f913690ee45'
$TargetDir = [IO.Path]::GetFullPath($TargetDir, $PWD.Path)
# Cargo tracks the Sherpa library path; keep it stable so unchanged helpers are not relinked.
$native = Join-Path $TargetDir "native-$($sha256.Substring(0, 16))"

function Invoke-VoiceStep([Diagnostics.ProcessStartInfo]$StartInfo, [string]$Step, [int]$Minutes) {
    Write-Host "[voice] $Step ($Minutes minute limit)"
    $StartInfo.UseShellExecute = $false
    $process = [Diagnostics.Process]::Start($StartInfo)
    try {
        if (!$process.WaitForExit($Minutes * 60000)) {
            $process.Kill($true)
            $process.WaitForExit()
            throw "${Step} timed out"
        }
        if ($process.ExitCode) { throw "${Step} failed (exit $($process.ExitCode))" }
    } finally { $process.Dispose() }
}

function Build-Engine([string]$Engine) {
    $engineTarget = Join-Path $TargetDir $Engine
    $start = [Diagnostics.ProcessStartInfo]::new((Get-Command cargo -CommandType Application).Source)
    $start.WorkingDirectory = $PSScriptRoot
    $start.Environment['CARGO_BUILD_BUILD_DIR'] = $engineTarget
    $start.Environment['SHERPA_ONNX_LIB_DIR'] = "$native/$archive/lib"
    $start.Environment['CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'] = '-C target-feature=+crt-static'
    $start.Environment['GGML_NATIVE'] = 'OFF'
    foreach ($arg in 'build', '--locked', '--release', '--features', $Engine, '--target', $target, '--target-dir', $engineTarget) {
        $start.ArgumentList.Add($arg)
    }
    Invoke-VoiceStep $start "Building $Engine" 15
    Copy-Item "$engineTarget/$target/release/e-voice.exe" "$Out/e-voice-$Engine.exe" -Force
}

New-Item -ItemType Directory -Force $TargetDir | Out-Null
$lock = [IO.File]::Open((Join-Path $TargetDir 'voice-build.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
try {
    if (Test-Path -LiteralPath $native) { Remove-Item -LiteralPath $native -Recurse -Force }
    New-Item -ItemType Directory -Force $native, $Out | Out-Null
    $path = "$TargetDir/$archive.tar.bz2"
    if (!(Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path).Hash -ne $sha256) {
        Write-Host '[voice] Downloading Sherpa-ONNX static libraries (5 minute limit per attempt)'
        $download = "$native/archive.tar.bz2"
        & "$env:SystemRoot/System32/curl.exe" --fail --location --silent --show-error --connect-timeout 15 --max-time 300 --retry 2 --output $download "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.39/$archive.tar.bz2"
        if ($LASTEXITCODE -or (Get-FileHash $download).Hash -ne $sha256) { throw 'Sherpa native archive download or digest check failed' }
        Move-Item $download $path -Force
    }
    $extract = [Diagnostics.ProcessStartInfo]::new('python.exe')
    foreach ($arg in '-I', '-m', 'tarfile', '--filter', 'data', '-e', $path, $native) {
        $extract.ArgumentList.Add($arg)
    }
    Invoke-VoiceStep $extract 'Extracting verified Sherpa-ONNX libraries' 5
    if (!(Test-Path -LiteralPath "$native/$archive/lib" -PathType Container)) { throw 'Missing Sherpa native libraries' }
    Build-Engine whisper
    Build-Engine sensevoice
} finally {
    try { if (Test-Path -LiteralPath $native) { Remove-Item -LiteralPath $native -Recurse -Force } }
    finally { $lock.Dispose() }
}
