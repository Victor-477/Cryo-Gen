#!/bin/bash
# Checks Cryo Engine on this Mac and measures its speed. Double-click it in Finder, or run
# `bash scripts/check-mac.command` in a terminal. Nothing is committed or published.
#
#  1. builds the editor (release) and runs the automatic tests;
#  2. plays the three example games by themselves, and what is exported from them (windows open
#     and close by themselves: leave them alone); their pictures stay in target/check/pictures;
#  3. measures how fast two of them run, and what each part of the picture costs (100 s each);
#  4. makes the package of a release, and plays a game exported by it;
#  5. writes everything to mac-report.txt at the top of the repository.
#
# `bash scripts/check-mac.command speed` only builds and measures.
# `bash scripts/check-mac.command compare 281f4b5` measures this version and another one in turns, so
# that whatever else the Mac is doing counts the same for both (about 10 minutes, and as many more to
# build the other one the first time).
cd "$(dirname "$0")/.." || exit 1
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
ONLY=${1:-all}
REPORT="$PWD/mac-report.txt"
WORK="$PWD/target/check"   # inside the repository, so the logs are easy to find

if ! command -v cargo >/dev/null; then
  echo "Rust is not installed. Install it with:"
  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"
  echo "then run this script again."
  echo "Rust not installed" > "$REPORT"
  read -r -p "Press Enter to close." _
  exit 1
fi

# what else keeps the processor busy: only the names of the programs
busiest() {
  echo "busiest programs: $(ps -Aro %cpu,comm | awk 'NR > 1 && NR < 7 { cpu = $1; $1 = ""; n = split($0, path, "/"); sub(/^ +/, "", path[n]); printf "%s%s %s%%", (NR > 2 ? ", " : ""), path[n], cpu }')"
}

{
  echo "== Cryo Engine check on macOS, $(date)"
  echo "macOS $(sw_vers -productVersion) ($(uname -m)), $(sysctl -n machdep.cpu.brand_string 2>/dev/null)"
  system_profiler SPDisplaysDataType 2>/dev/null | grep -E "Chipset Model|VRAM|Resolution" | sed 's/^ */  /'
  echo "rust: $(rustc --version)"
  echo "version: $(git log -1 --format='%h %s' 2>/dev/null)"
  # (on battery, or saving power, a Mac is slower)
  echo "power: $(pmset -g batt 2>/dev/null | head -1), low power mode: $(pmset -g 2>/dev/null | awk '/lowpowermode/ {print $2}')"
} > "$REPORT"

echo "== 1/4  Build and tests (a few minutes the first time) =="
mkdir -p "$WORK"
if cargo build --release > "$WORK/build.log" 2>&1; then
  echo "build: ok" | tee -a "$REPORT"
else
  echo "BUILD FAILED:" | tee -a "$REPORT"
  tail -30 "$WORK/build.log" | tee -a "$REPORT"
fi
if [ "$ONLY" = all ]; then
cargo test --release 2>&1 | grep -E "test result|FAILED|panicked" | tee -a "$REPORT"

echo "== 2/4  The examples play by themselves (about 10 s for each window) =="
# (it empties target/check first)
bash scripts/check-examples.sh target/release/cryo 8 2>&1 | tee "$PWD/target/examples.log"
{
  echo "-- examples"
  cat "$PWD/target/examples.log"
  echo "warnings of the graphics driver: $(cat "$WORK"/*.log | grep -c "unloadable")"
} >> "$REPORT"
fi

if [ "$ONLY" = compare ]; then
  OTHER=$(git rev-parse --short "${2:?which version to compare with?}") || exit 1
  # (outside of target/check, that the examples empty)
  mkdir -p target/compare
  if [ ! -x "target/compare/cryo-$OTHER" ]; then
    echo "== Building $OTHER (a few minutes) =="
    rm -rf target/compare/source
    git worktree add --force --detach target/compare/source "$OTHER" > "$WORK/compare.log" 2>&1
    if (cd target/compare/source && CARGO_TARGET_DIR="$PWD/../build" cargo build --release) >> "$WORK/compare.log" 2>&1; then
      cp target/compare/build/release/cryo "target/compare/cryo-$OTHER"
    else
      echo "BUILD OF $OTHER FAILED:" | tee -a "$REPORT"
      tail -30 "$WORK/compare.log" | tee -a "$REPORT"
    fi
    git worktree remove --force target/compare/source
    [ -x "target/compare/cryo-$OTHER" ] || exit 1
  fi
  cp target/release/cryo target/compare/cryo-now
  rm -rf target/compare/outpost-* target/compare/ashen-*
  echo "== Comparing: 16 windows open and close by themselves, about 25 s each =="
  echo "Waiting for a minute, so that the Mac cools down."
  sleep 60
  # one, the other, the other, the first: what gets slower little by little counts the same for both
  for game in outpost ashen; do
    echo "-- $game: $OTHER and this version, in turns" | tee -a "$REPORT"
    for version in "$OTHER" now now "$OTHER" "$OTHER" now now "$OTHER"; do
      dir="$PWD/target/compare/$game-$version"
      rm -f "$dir/bench-report.txt"
      CRYO_HOME="$PWD/target/compare/home" CRYO_NO_TOUR=1 CRYO_NO_UPDATES=1 \
        "target/compare/cryo-$version" "$dir" "--$game" --bench=15 > "$WORK/compare-$game.log" 2>&1 \
        || echo "it ended with an error: $(tail -3 "$WORK/compare-$game.log")" | tee -a "$REPORT"
      awk -v v="$version" '
        /^average:/ { fps = $2; ms = substr($4, 2) }
        /^frame time:/ { slow = $7 }
        /^main thread/ { main = $(NF - 3) }
        /^telling the/ { orders = $(NF - 3) }
        /own clock:/ { card = $(NF - 3) }
        END { printf "%-8s %6s fps  %6s ms (95%%: %s)  card %s  main thread %s  orders %s\n", v, fps, ms, slow, card, main, orders == "" ? "?" : orders }
      ' "$dir/bench-report.txt" | tee -a "$REPORT"
    done
    busiest | tee -a "$REPORT"
  done
  echo
  cat "$REPORT"
  echo "Report saved in mac-report.txt."
  exit
fi

echo "== 3/4  Benchmarks (100 s each; a window opens and closes by itself) =="
echo "Waiting for a minute, so that the Mac cools down: a hot one is slower."
sleep 60
mkdir -p "$WORK"
rm -rf "$WORK/outpost" "$WORK/ashen"
busiest | tee -a "$REPORT"
for game in outpost ashen; do
  echo "-- $game" | tee -a "$REPORT"
  # (with the settings of a new installation, not the ones of who uses this Mac)
  CRYO_HOME="$WORK/home" CRYO_NO_TOUR=1 CRYO_NO_UPDATES=1 RUST_BACKTRACE=1 \
    ./target/release/cryo "$WORK/$game" "--$game" --bench=20 --costs > "$WORK/$game.log" 2>&1
  echo "exit code: $?" | tee -a "$REPORT"
  if [ -f "$WORK/$game/bench-report.txt" ]; then
    cat "$WORK/$game/bench-report.txt" >> "$REPORT"
  else
    echo "no report; last lines of the log:" >> "$REPORT"
    tail -20 "$WORK/$game.log" >> "$REPORT"
  fi
done

if [ "$ONLY" = all ]; then
echo "== 4/4  The package =="
{
  echo "-- package"
  BIN=target/release bash scripts/package.sh v0.0.1-test macos-universal 2>&1 \
    && bash scripts/check-package.sh v0.0.1-test macos-universal 2>&1
  echo "exit code: $?"
} | tail -30 | tee -a "$REPORT"
fi

echo "== Done =="
cat "$REPORT"
echo
echo "Report saved in mac-report.txt."
[ -n "$CRYO_CHECK_NO_WAIT" ] || read -r -t 20 -p "Press Enter to close (closes by itself in 20 s)." _
