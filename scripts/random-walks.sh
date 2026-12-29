#!/bin/bash
# Walks at random through the editor and an example game (clicks, drags, keys and typing), with
# seeds never tried before. Nothing may crash. Used every night by the CI; no window opens.
#
#   bash scripts/random-walks.sh [walks] [steps]
#
# To see a crash again: CRYO_SEED=n CRYO_MONKEY=steps cargo test -p cryo-editor random_clicks
cd "$(dirname "$0")/.." || exit 1
WALKS=${1:-12}; export CRYO_MONKEY=${2:-1500}
OUT=$PWD/target/walks; rm -rf "$OUT"; mkdir -p "$OUT"; export OUT
cargo test -p cryo-editor --no-run || exit 1
walk() {
  if CRYO_SEED=$1 RUST_BACKTRACE=1 cargo test -q -p cryo-editor random_clicks > "$OUT/$1.log" 2>&1; then
    echo "seed $1: ok"
  else
    echo "seed $1: FAILED"
    grep -A12 "panicked" "$OUT/$1.log" | head -40
    exit 1
  fi
}
export -f walk
for _ in $(seq "$WALKS"); do echo $((RANDOM * 32768 + RANDOM)); done | xargs -P "$(nproc)" -I{} bash -c 'walk {}' && echo "No crash."
