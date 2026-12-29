#!/bin/bash
# Plays the three example games by themselves for a few seconds, exports them and plays what
# came out. Fails on an error in the Console, a black screen or an export that does not run.
# Linux (without a screen it needs xvfb-run) and macOS. Nothing is committed or published.
#
#   bash scripts/check-examples.sh [program] [seconds]
#
# A game that did not end after 5 minutes counts as stuck (CRYO_CHECK_LIMIT: other seconds).
#
# The pictures and what each one said stay in target/check.
cd "$(dirname "$0")/.." || exit 1
CRYO=${1:-target/debug/cryo}; SECS=${2:-16}
[ -x "$CRYO" ] || { echo "$CRYO does not exist: build it first (cargo build)"; exit 1; }
OUT=$PWD/target/check; rm -rf "$OUT"; mkdir -p "$OUT/pictures"
export CRYO_HOME=$OUT/home CRYO_NO_TOUR=1
SCREEN=()
[ "$(uname)" = Darwin ] || [ -n "$DISPLAY" ] || SCREEN=(xvfb-run -a -s "-screen 0 1280x800x24")
# (a Mac has no `timeout`)
command -v timeout > /dev/null || timeout() { perl -e 'alarm shift; exec @ARGV' "$@"; }
FAILED=0

# play NAME PROGRAM ARGS... : --check, with the picture kept
play() {
  local name=$1; shift
  timeout "${CRYO_CHECK_LIMIT:-300}" "${SCREEN[@]}" "$@" "--check=$SECS" > "$OUT/$name.log" 2>&1
  local code=$?
  grep -v ALSA "$OUT/$name.log" | grep -E "^(check|error|warning)|panicked" -A1 | sed "s/^/  /"
  if [ $code -ne 0 ]; then
    echo "$name: FAILED (code $code)"
    grep -v ALSA "$OUT/$name.log" | tail -20
    FAILED=1
  fi
}

example() {
  local name=$1 flag=$2
  echo "== $name"
  play "$name" "$CRYO" "$OUT/$name" $flag
  cp "$OUT/$name/.cryo/check.png" "$OUT/pictures/$name.png" 2>/dev/null
  "$CRYO" "$OUT/$name" --export "$OUT/exported" > "$OUT/$name-export.log" 2>&1 \
    || { echo "$name: the export FAILED"; cat "$OUT/$name-export.log"; FAILED=1; return; }
  # the folder is named after the title; its program has the same name
  local folder program game
  folder=$(ls -td "$OUT"/exported/*/ | head -1)
  program=$folder$(basename "$folder")
  game=${folder}game
  if [ "$(uname)" = Darwin ]; then
    program=${folder}Contents/MacOS/$(basename "$folder" .app)
    game=${folder}Contents/Resources/game
  fi
  play "$name-exported" "$program"
  cp "$game/.cryo/check.png" "$OUT/pictures/$name-exported.png" 2>/dev/null
}

example Frostpeak ""
example AshenKeep --ashen
example OutpostKestrel --outpost
[ $FAILED -eq 0 ] && echo "All of them work." || echo "Something is wrong: see above."
exit $FAILED
