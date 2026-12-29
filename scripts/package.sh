#!/usr/bin/env bash
# Packages the release build of the editor into dist/CryoEngine-<tag>-<platform>.zip, and also:
#   Windows  dist/CryoEngine-<tag>-windows-x86_64-setup.exe  (needs NSIS: makensis)
#   Linux    dist/CryoEngine-<tag>-linux-x86_64.AppImage     (needs mksquashfs and curl)
#
#   bash scripts/package.sh v0.20.0-beta macos-universal
#
# Expects `cargo build --profile dist` (or `--release`) to have been run already; BIN=folder takes
# the program from another place. On macOS the zip has an .app bundle.
set -euo pipefail

TAG="${1:?usage: package.sh <tag> <platform-name>}"
NAME="${2:?usage: package.sh <tag> <platform-name>}"
VERSION="${TAG#v}"
cd "$(dirname "$0")/.."
# the shipping build (profile "dist": thin LTO) when there is one, else the release build
if [ -z "${BIN:-}" ]; then
  BIN=target/release
  if [ -e target/dist/cryo ] || [ -e target/dist/cryo.exe ]; then BIN=target/dist; fi
fi

OUT="dist/CryoEngine-$TAG-$NAME"
rm -rf "$OUT" "$OUT.zip" "$OUT-setup.exe" "$OUT.AppImage"
mkdir -p "$OUT"
# the icon in the form of each system, and on Windows the program with it
FILES="target/package"
rm -rf "$FILES"
"$BIN/cryo" --package-files "$FILES"

cat > "$OUT/README.txt" <<EOF
Cryo Engine $VERSION

Run the editor:
  Windows  double-click cryo.exe
  macOS    right-click "Cryo Engine.app" and choose Open (the app is not signed)
  Linux    ./cryo

On first launch the editor creates the example game in
~/CryoProjects/FrostpeakIsles and starts a short welcome tour.

Documentation: https://victor-477.github.io/Cryo-Gen/
Source code:   https://github.com/Victor-477/Cryo-Gen
EOF
[ -f LICENSE ] && cp LICENSE "$OUT/LICENSE.txt"

case "$NAME" in
  macos-*)
    APP="$OUT/Cryo Engine.app/Contents"
    mkdir -p "$APP/MacOS" "$APP/Resources"
    cp "$FILES/cryo.icns" "$APP/Resources/cryo.icns"
    cp "$BIN/cryo" "$APP/MacOS/cryo"
    chmod +x "$APP/MacOS/cryo"
    cat > "$APP/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Cryo Engine</string>
  <key>CFBundleDisplayName</key><string>Cryo Engine</string>
  <key>CFBundleExecutable</key><string>cryo</string>
  <key>CFBundleIdentifier</key><string>io.github.victor-477.cryo-engine</string>
  <key>CFBundleIconFile</key><string>cryo</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
    # ad-hoc signature so Apple Silicon agrees to run the merged binary
    codesign --force --deep --sign - "$OUT/Cryo Engine.app" 2>/dev/null || true
    (cd dist && ditto -c -k --keepParent "$(basename "$OUT")" "$(basename "$OUT").zip")
    ;;
  windows-*)
    cp "$FILES/cryo.exe" "$OUT/cryo.exe"
    (cd dist && 7z a -tzip "$(basename "$OUT").zip" "$(basename "$OUT")" > /dev/null)
    # a path as Windows writes it (and as it is, where the installer is only tried)
    whole() { cygpath -aw "$1" 2> /dev/null || realpath "$1"; }
    MAKENSIS="$(command -v makensis || true)"
    [ -n "$MAKENSIS" ] || MAKENSIS="/c/Program Files (x86)/NSIS/makensis.exe"
    cp "$OUT/README.txt" "$OUT/LICENSE.txt" "$FILES/"
    # (Windows wants the version as four numbers)
    "$MAKENSIS" -V2 -INPUTCHARSET UTF8 "-DVERSION=$VERSION" "-DNUMBERS=${VERSION%%-*}.0" \
      "-DFILES=$(whole "$FILES")" "-DOUT=$(whole "$OUT")-setup.exe" scripts/installer.nsi
    echo "Created $OUT-setup.exe"
    ;;
  *)
    cp "$BIN/cryo" "$OUT/cryo"
    chmod +x "$OUT/cryo"
    (cd dist && zip -qr "$(basename "$OUT").zip" "$(basename "$OUT")")

    # An AppImage is a small program that shows the compressed folder after it as a disk, and
    # starts AppRun there. That program is a fixed version, checked before it is used.
    RUNTIME=target/appimage-runtime-20251108
    SUM=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
    if ! echo "$SUM  $RUNTIME" | sha256sum --check --status 2> /dev/null; then
      curl --fail --silent --show-error --location --retry 3 --output "$RUNTIME" \
        https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
      echo "$SUM  $RUNTIME" | sha256sum --check --status || { echo "The AppImage runtime is not the expected one" >&2; exit 1; }
    fi
    APP="$FILES/AppDir"
    mkdir -p "$APP/usr/bin"
    cp "$BIN/cryo" "$APP/usr/bin/cryo"
    chmod +x "$APP/usr/bin/cryo"
    ln -s usr/bin/cryo "$APP/AppRun"
    cp "$FILES/cryo.png" "$APP/cryo.png"
    ln -s cryo.png "$APP/.DirIcon"
    cp "$OUT/LICENSE.txt" "$APP/LICENSE.txt"
    cat > "$APP/cryo.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Cryo Engine
Comment=3D game engine and editor
Comment[pt_BR]=Engine e editor de jogos 3D
Exec=cryo
Icon=cryo
Categories=Development;
X-AppImage-Version=$VERSION
EOF
    mksquashfs "$APP" "$FILES/cryo.squashfs" -root-owned -noappend -comp zstd -quiet -no-progress
    cat "$RUNTIME" "$FILES/cryo.squashfs" > "$OUT.AppImage"
    chmod +x "$OUT.AppImage"
    echo "Created $OUT.AppImage"
    ;;
esac

echo "Created $OUT.zip"
