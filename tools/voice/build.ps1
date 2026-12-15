#requires -Version 7.2
[CmdletBinding()]
param([Parameter(Mandatory)][string]$TargetDir, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$archive = 'sherpa-onnx-v1.12.39-win-x64-static-MT-Release-lib'
$originalFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
$originalLib = $env:SHERPA_ONNX_LIB_DIR
$native = Join-Path $TargetDir "native-$([guid]::NewGuid())"
New-Item -ItemType Directory -Force $native, $Out | Out-Null
try {
    $path = "$native/$archive.tar.bz2"
    Invoke-WebRequest "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.12.39/$archive.tar.bz2" -OutFile $path
    if ((Get-FileHash $path).Hash -ne '2ed08b1b475e8b1ee90555c64c1bcd55e65639a2876bdb14cbd01f913690ee45') {
        throw 'Sherpa native archive digest mismatch'
    }
    & "$env:SystemRoot/System32/tar.exe" -xf $path -C $native
    if ($LASTEXITCODE) { throw 'Cannot extract Sherpa native libraries' }
    $env:SHERPA_ONNX_LIB_DIR = (Resolve-Path "$native/$archive/lib").Path
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
    foreach ($engine in 'whisper', 'sensevoice') {
        cargo build --locked --release --manifest-path "$PSScriptRoot/Cargo.toml" --features $engine --target $target --target-dir $TargetDir
        if ($LASTEXITCODE) { throw "Voice engine build failed: $engine" }
        Copy-Item "$TargetDir/$target/release/e-voice.exe" "$Out/e-voice-$engine-v1-windows-x64.exe" -Force
    }
} finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $originalFlags
    $env:SHERPA_ONNX_LIB_DIR = $originalLib
    Remove-Item -LiteralPath $native -Recurse -Force
}
