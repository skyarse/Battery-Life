#!/bin/sh
set -eu

project_dir=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
app=io.github.skyarse.BatteryLife
platform=org.freedesktop.Platform
runtime_version=25.08
channel=${BATTERY_LIFE_CHANNEL:-dev}
builder=${FLATPAK:-flatpak}
binary=${BATTERY_LIFE_BIN:-"$project_dir/target/release/battery-life"}
output=${1:-}
build=$(mktemp -d)
trap 'rm -rf "$build"' EXIT HUP INT TERM

if [ -z "${BATTERY_LIFE_BIN:-}" ]; then
    cargo build --locked --release --manifest-path "$project_dir/Cargo.toml"
fi
if [ -z "$output" ]; then
    version=$("$binary" --version)
    if [ "$channel" = stable ]; then
        output="$project_dir/Battery-Life-$version-x86_64.flatpak"
    else
        output="$project_dir/Battery-Life-$version-$channel-x86_64.flatpak"
    fi
fi

test "$(uname -m)" = x86_64
case "$channel" in
    dev|stable) ;;
    *) exit 2 ;;
esac

"$builder" build-init --type=app "$build/app" "$app" "$platform" "$platform" "$runtime_version"
install -Dm755 "$binary" "$build/app/files/bin/battery-life"
install -Dm644 "$project_dir/packaging/$app.desktop" "$build/app/files/share/applications/$app.desktop"
install -Dm644 "$project_dir/packaging/battery-life.svg" "$build/app/files/share/icons/hicolor/scalable/apps/$app.svg"
install -Dm644 "$project_dir/packaging/$app.metainfo.xml" "$build/app/files/share/metainfo/$app.metainfo.xml"
install -Dm644 "$project_dir/packaging/sounds/low-battery.wav" "$build/app/files/share/battery-life/sounds/low-battery.wav"
install -Dm644 -t "$build/app/files/share/battery-life/icons/hicolor/scalable/status" \
    "$project_dir/packaging/tray-icons/hicolor/scalable/status/"*.svg
install -Dm644 "$project_dir/LICENSE" "$build/app/files/share/licenses/$app/LICENSE"

desktop-file-validate "$build/app/files/share/applications/$app.desktop"
appstreamcli validate --no-net "$build/app/files/share/metainfo/$app.metainfo.xml"
appstreamcli compose --prefix=/ --origin="$app" --components="$app" \
    --result-root="$build/app/files" --data-dir="$build/app/files/share/app-info/xmls" \
    --icons-dir="$build/app/files/share/app-info/icons/flatpak" "$build/app/files"
test -s "$build/app/files/share/app-info/xmls/$app.xml.gz"

"$builder" build-finish --no-inherit-permissions --command=battery-life \
    --socket=wayland --socket=fallback-x11 --share=ipc \
    --device=all \
    --system-talk-name=org.freedesktop.UPower \
    --system-talk-name=org.bluez \
    --system-talk-name=org.freedesktop.login1 \
    --talk-name=org.kde.StatusNotifierWatcher \
    --talk-name=org.freedesktop.Notifications \
    --talk-name=org.freedesktop.portal.Desktop \
    --filesystem=xdg-config/autostart:create \
    --filesystem=xdg-config/plasmarc:ro \
    --filesystem=xdg-config/kdeglobals:ro \
    --filesystem=xdg-data/plasma/desktoptheme:ro \
    "$build/app"

set --
if [ "${FLATPAK_ICON_SANDBOX:-1}" = 0 ]; then
    set -- --disable-sandbox
fi
"$builder" build-export "$@" "$build/repo" "$build/app" "$channel"
"$builder" build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$build/repo" "$output" "$app" "$channel"
