#requires -Version 7.2
[CmdletBinding()]
param(
    [string] $Compiler = 'ISCC.exe',
    [string] $CrtDirectory,
    [string] $VoiceTargetDir = "$env:TEMP/ev-desktop",
    [ValidateSet('local','manual','stable')]
    [string] $Mode = 'local'
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = Resolve-Path "$PSScriptRoot/../.."
$compilerPath = (Get-Command $Compiler -CommandType Application).Source
$previousWhisper = $env:E_WHISPER_SHA256
$previousSenseVoice = $env:E_SENSEVOICE_SHA256
Push-Location $root
try {
    $meta = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'cargo metadata failed' }
    $version = ($meta.packages | Where-Object name -eq 'e-desktop').version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a stable workspace version' }
    $out = Join-Path $meta.target_directory 'windows-pack/dist'
    if ($Mode -ne 'local') { $out = Join-Path $meta.target_directory "windows-pack/$Mode" }
    $stage = Join-Path $meta.target_directory "windows-pack/staging-$([guid]::NewGuid())"
    New-Item -ItemType Directory -Force $out, "$stage/licenses" | Out-Null
    try {
        & ./tools/voice/build.ps1 -TargetDir $VoiceTargetDir -Out $stage
        $env:E_WHISPER_SHA256 = (Get-FileHash "$stage/e-voice-whisper.exe").Hash.ToLowerInvariant()
        $env:E_SENSEVOICE_SHA256 = (Get-FileHash "$stage/e-voice-sensevoice.exe").Hash.ToLowerInvariant()
        Write-Host '[desktop] Building service and clients with pinned speech engines'
        cargo build --release --locked -p e-agent --bin e-server
        if ($LASTEXITCODE) { throw 'Service build failed' }
        cargo build --release --locked -p e-agent --bin e -p e-desktop --bin e-desktop
        if ($LASTEXITCODE) { throw 'Client build failed' }
        foreach ($name in 'e-desktop.exe','e.exe','e-server.exe') {
            $source = Join-Path $meta.target_directory "release/$name"
            $file = [IO.BinaryReader]::new([IO.File]::OpenRead($source))
            try {
                $file.BaseStream.Position = 0x3c
                $file.BaseStream.Position = $file.ReadUInt32()
                if ($file.ReadUInt32() -ne 0x4550 -or $file.ReadUInt16() -ne 0x8664) {
                    throw "Not a Windows x64 binary: $source"
                }
            } finally { $file.Dispose() }
            Copy-Item -LiteralPath $source -Destination $stage
        }
        if (!$CrtDirectory) {
            $vswhere = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe"
            $vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
            if (!$vs) { throw 'Specify -CrtDirectory for the x64 Visual C++ redistributable' }
            $CrtDirectory = Get-ChildItem "$vs/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT" -Directory |
                Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1 -ExpandProperty FullName
        }
        if (!$CrtDirectory) { throw 'No x64 Visual C++ redistributable directory' }
        $crt = Join-Path $CrtDirectory 'vcruntime140.dll'
        $signature = Get-AuthenticodeSignature -LiteralPath $crt
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation,') {
            throw 'Invalid Microsoft redistributable signature'
        }
        Copy-Item -LiteralPath $crt -Destination $stage
        Copy-Item LICENSE-MIT, LICENSE-APACHE, crates/e-tui/assets/licenses/*.txt "$stage/licenses"
        Copy-Item crates/e-desktop/assets/fonts/Inter-OFL.txt "$stage/licenses/"
        Copy-Item crates/e-desktop/assets/fonts/OFL.txt "$stage/licenses/JetBrainsMono-OFL.txt"
        Copy-Item crates/e-desktop/assets/agents/LICENSE-LobeHub "$stage/licenses/LobeHub-MIT.txt"
        if ($Mode -ne 'local') {
            python tools/windows/release.py prepare $stage $out $version $Mode
            if ($LASTEXITCODE) { throw 'Component preparation failed' }
        }
        # Only archive the local PDB if the packaged client was built here, not reused.
        $image = (Get-FileHash "$stage/e-desktop.exe").Hash.ToLowerInvariant()
        $pdb = Join-Path $meta.target_directory 'release/e_desktop.pdb'
        if ((Test-Path $pdb) -and $image -eq (Get-FileHash "$($meta.target_directory)/release/e-desktop.exe").Hash) {
            $symbols = Join-Path $meta.target_directory "windows-pack/symbols/$image"
            New-Item -ItemType Directory -Force $symbols | Out-Null
            Copy-Item "$stage/e-desktop.exe", $pdb -Destination $symbols
        }
        & $compilerPath /Qp "/DProductVersion=$version" "/DPayload=$stage" "/O$out" "$PSScriptRoot/desktop.iss"
        if ($LASTEXITCODE) { throw 'Inno Setup compilation failed' }
        Set-Content "$stage/portable.bundle" 'Create portable.flag here to use private data/config and data/state.' -Encoding utf8NoBOM
        $archive = "$out/e-desktop-$version-windows-x64-portable.zip"
        Compress-Archive -Path "$stage/*" -DestinationPath $archive -Force
        if ($Mode -ne 'local') {
            python tools/windows/release.py finalize $out
            if ($LASTEXITCODE) { throw 'Archive validation failed' }
        }
        Get-FileHash "$out/e-desktop-$version-windows-x64-*" | Format-List Path, Hash
    } finally { Remove-Item -LiteralPath $stage -Recurse -Force }
} finally {
    $env:E_WHISPER_SHA256 = $previousWhisper
    $env:E_SENSEVOICE_SHA256 = $previousSenseVoice
    Pop-Location
}
