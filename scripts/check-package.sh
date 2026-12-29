#!/usr/bin/env bash
# Tries the packages made by scripts/package.sh: takes them out of their file or installs them,
# starts the program, exports a game with it, and takes it off again. On a Mac it plays the game too:
# a window opens and closes by itself.
#
#   bash scripts/check-package.sh v1.0.0 linux-x86_64      (the same words given to package.sh)
set -euo pipefail
cd "$(dirname "$0")/.."

TAG="$1"
NAME="$2"
PACKAGE="$PWD/dist/CryoEngine-$TAG-$NAME"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# try PROGRAM: it starts, and a game it exports starts too
try() {
  "$1" --version
  rm -rf "$WORK/project" "$WORK/out"
  "$1" "$WORK/project" --outpost --export "$WORK/out"
  local game="$WORK/out/project/project"
  case "$NAME" in
    windows-*) game="$game.exe" ;;
    macos-*) game="$WORK/out/project.app/Contents/MacOS/project" ;;
  esac
  "$game" --version
}

case "$NAME" in
  windows-*)
    (cd "$WORK" && 7z x "$PACKAGE.zip" > /dev/null)
    "$WORK/$(basename "$PACKAGE")/cryo.exe" --version
    # (without questions; `/S` is not a folder, whatever this shell thinks. Only here: the folders
    # given to the program below do have to be turned into those of Windows)
    MSYS_NO_PATHCONV=1 "$PACKAGE-setup.exe" /S
    HOME_OF_IT="$(cygpath -u "$LOCALAPPDATA")/Programs/Cryo Engine"
    LINK="$(cygpath -u "$APPDATA")/Microsoft/Windows/Start Menu/Programs/Cryo Engine.lnk"
    test -e "$LINK"
    try "$HOME_OF_IT/cryo.exe"
    MSYS_NO_PATHCONV=1 "$HOME_OF_IT/uninstall.exe" /S
    # (the uninstaller goes on by itself from a copy: one cannot erase itself)
    for _ in $(seq 30); do
      if [ ! -e "$HOME_OF_IT" ] && [ ! -e "$LINK" ]; then break; fi
      sleep 1
    done
    test ! -e "$HOME_OF_IT"
    test ! -e "$LINK"
    ;;
  macos-*)
    (cd "$WORK" && unzip -q "$PACKAGE.zip")
    APP="$WORK/$(basename "$PACKAGE")/Cryo Engine.app/Contents"
    plutil -lint "$APP/Info.plist"
    test -s "$APP/Resources/cryo.icns"
    try "$APP/MacOS/cryo"
    # (a Mac always has a screen: the game is played too, for what only shows when something is drawn)
    CRYO_HOME="$WORK/home" "$WORK/out/project.app/Contents/MacOS/project" --check=4
    ;;
  *)
    (cd "$WORK" && unzip -q "$PACKAGE.zip")
    "$WORK/$(basename "$PACKAGE")/cryo" --version
    # (the way to run one where disks cannot be mounted, as in most containers)
    export APPIMAGE_EXTRACT_AND_RUN=1
    try "$PACKAGE.AppImage"
    ;;
esac
echo "The packages work: $PACKAGE"
