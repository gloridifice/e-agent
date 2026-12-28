#!/bin/sh
# Install only inside disposable containers, with the candidate directory mounted read-only.
set -eu
packages=$(realpath "${1:?pass the Linux dist directory}")
test -d "$packages"
for kind in deb rpm; do
    case $kind in
        deb) image=ubuntu:22.04 ;;
        rpm) image=registry.fedoraproject.org/fedora:latest ;;
    esac
    docker run --rm -i --mount "type=bind,src=$packages,dst=/packages,readonly" \
        -e "kind=$kind" "$image" /bin/sh -eu <<'CONTAINER'
set -- /packages/*."$kind"
test "$#" = 1 && test -f "$1" || exit 1
case $kind in
    deb)
        export DEBIAN_FRONTEND=noninteractive
        package=$(dpkg-deb -f "$1" Package)
        apt-get update
        apt-get install -y --no-install-recommends "$1"
        ;;
    rpm)
        package=$(rpm -qp --queryformat '%{NAME}' "$1")
        dnf -y --setopt=install_weak_deps=False install "$1"
        ;;
esac
case $package in e-desktop|e-desktop-preview) ;; *) exit 1 ;; esac
lib=/usr/lib/e-desktop
desktop=/usr/share/applications/e-desktop.desktop
icon=/usr/share/icons/hicolor/256x256/apps/e-desktop.png
test "$(cat "$lib/install-kind")" = "$kind"
test -s "$desktop"
test -s "$icon"
for program in e e-server e-desktop; do
    test "$(readlink -f "$(command -v "$program")")" = "$lib/$program"
done
e-desktop --build-info
e --help >/dev/null
e-server --help >/dev/null
for engine in whisper sensevoice; do
    if "$lib/e-voice-$engine" 2>/tmp/helper-error; then exit 1; fi
    grep -q 'Missing model' /tmp/helper-error
done
mkdir -p "$HOME/.local/share/e-agent"
echo keep >"$HOME/.local/share/e-agent/sentinel"
case $kind in
    deb) apt-get purge -y "$package" ;;
    rpm) dnf remove -y "$package" ;;
esac
for path in /usr/bin/e /usr/bin/e-server /usr/bin/e-desktop "$desktop" "$icon" "$lib" /usr/share/doc/e-desktop; do
    test ! -e "$path" && test ! -L "$path" || exit 1
done
grep -qx keep "$HOME/.local/share/e-agent/sentinel"
CONTAINER
done
