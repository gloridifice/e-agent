#!/bin/bash
set -euo pipefail

if [[ $# != 1 || -z $1 ]]; then
    echo 'Usage: bash tools/voice/build-macos.sh OUTPUT_DIR' >&2
    exit 2
fi
if [[ $(uname -s) != Darwin || $(uname -m) != arm64 ]]; then
    echo 'Speech helpers require an Apple Silicon Mac.' >&2
    exit 1
fi

root=$(cd "$(dirname "$0")" && pwd -P)
target=${E_VOICE_TARGET_DIR:-$root/target}
mkdir -p "$target" "$1"
target=$(cd "$target" && pwd -P)
out=$(cd "$1" && pwd -P)
stage=$(mktemp -d "$target/native.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT

version=v1.12.39
archive=sherpa-onnx-$version-osx-arm64-static-lib
size=18556146
sha256=a78aeccaed65e2fd5419b32e07ad2b2eea2dff71ed087a320a8a97938a71f31d
cached=$target/$archive.tar.bz2
verified() {
    [[ -f $1 && $(stat -f %z "$1") == "$size" && $(shasum -a 256 < "$1") == "$sha256  -" ]]
}
if ! verified "$cached"; then
    curl -q --proto '=https' --fail --location --silent --show-error \
        --connect-timeout 15 --max-time 300 --retry 2 --max-filesize "$size" \
        --output "$stage/download" \
        "https://github.com/k2-fsa/sherpa-onnx/releases/download/$version/$archive.tar.bz2"
    verified "$stage/download" || { echo 'Sherpa-ONNX size or SHA-256 mismatch.' >&2; exit 1; }
    mv "$stage/download" "$cached"
fi
# Always extract from the verified archive, not the crate's unchecked native cache.
tar -xjf "$cached" -C "$stage" "$archive/lib"
export SHERPA_ONNX_LIB_DIR="$stage/$archive/lib"
export MACOSX_DEPLOYMENT_TARGET=14.0 GGML_NATIVE=OFF
triple=aarch64-apple-darwin
cd "$root"
for engine in whisper sensevoice; do
    cargo build --locked --release --features "$engine" --target "$triple" --target-dir "$target"
    install -m 755 "$target/$triple/release/e-voice" "$out/e-voice-$engine"
done
