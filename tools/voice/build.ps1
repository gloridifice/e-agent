#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$TargetDir, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$archive = 'sherpa-onnx-v1.12.39-win-x64-static-MT-Release-lib'
$sha256 = '2ed08b1b475e8b1ee90555c64c1bcd55e65639a2876bdb14cbd01f913690ee45'
$TargetDir = [IO.Path]::GetFullPath($TargetDir, $PWD.Path)
$native = Join-Path $TargetDir "native-$([guid]::NewGuid())"

function Build-Engine([string]$Engine) {
    Write-Host "[voice] Building $Engine (15 minute limit)"
    $start = [Diagnostics.ProcessStartInfo]::new((Get-Command cargo -CommandType Application).Source)
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $PSScriptRoot
    $start.Environment['SHERPA_ONNX_LIB_DIR'] = "$native/$archive/lib"
    $start.Environment['CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'] = '-C target-feature=+crt-static'
    $start.Environment['GGML_NATIVE'] = 'OFF'
    foreach ($arg in 'build', '--locked', '--release', '--features', $Engine, '--target', $target, '--target-dir', $TargetDir) {
        $start.ArgumentList.Add($arg)
    }
    $process = [Diagnostics.Process]::Start($start)
    try {
        if (!$process.WaitForExit(900000)) {
            $process.Kill($true)
            $process.WaitForExit()
            throw "Voice engine build timed out: $Engine"
        }
        if ($process.ExitCode) { throw "Voice engine build failed: $Engine" }
    } finally { $process.Dispose() }
    Copy-Item "$TargetDir/$target/release/e-voice.exe" "$Out/e-voice-$Engine.exe" -Force
}

New-Item -ItemType Directory -Force $native, $Out | Out-Null
try {
    $path = "$TargetDir/$archive.tar.bz2"
    if (!(Test-Path -LiteralPath $path) -or (Get-FileHash -LiteralPath $path).Hash -ne $sha256) {
        Write-Host '[voice] Downloading Sherpa-ONNX static libraries (5 minute limit per attempt)'
        $download = "$native/archive.tar.bz2"
        & "$env:SystemRoot/System32/curl.exe" --fail --location --silent --show-error --connect-timeout 15 --max-time 300 --retry 2 --output $download "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.39/$archive.tar.bz2"
        if ($LASTEXITCODE -or (Get-FileHash $download).Hash -ne $sha256) { throw 'Sherpa native archive download or digest check failed' }
        Move-Item $download $path -Force
    }
    Write-Host '[voice] Extracting verified Sherpa-ONNX libraries'
    & "$env:SystemRoot/System32/tar.exe" -xf $path -C $native
    if ($LASTEXITCODE -or !(Test-Path "$native/$archive/lib")) { throw 'Cannot extract Sherpa native libraries' }
    Build-Engine whisper
    Build-Engine sensevoice
} finally {
    Remove-Item -LiteralPath $native -Recurse -Force
}
