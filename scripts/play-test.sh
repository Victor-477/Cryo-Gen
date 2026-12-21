#!/bin/bash
# Plays an example game by itself, with a recorded controller, and checks it: no crash, no
# script errors, memory steady, and sound produced. Linux; needs xvfb-run (headless) or a
# desktop. Nothing is committed or published.
#
#   bash scripts/play-test.sh ashen 300        # game (ashen | outpost), seconds
#
# The controller presses are in scripts/pad-tour.txt (`start hold input`, see input.rs).
# What the game played is written to target/play-test/sound.wav.
cd "$(dirname "$0")/.." || exit 1
GAME=${1:-ashen}; SECS=${2:-300}
OUT=target/play-test; rm -rf "$OUT"; mkdir -p "$OUT"
cargo build --release || exit 1
RUN="./target/release/cryo $OUT/$GAME --$GAME --game"
[ -z "$DISPLAY" ] && command -v xvfb-run >/dev/null && RUN="xvfb-run -a -s '-screen 0 1280x800x24' $RUN"
CRYO_FAKE_PAD=scripts/pad-tour.txt CRYO_AUDIO_CAPTURE=$OUT/sound.wav CRYO_MSAA=0 bash -c "$RUN" > $OUT/log.txt 2>&1 &
P=$!
for i in $(seq 1 $((SECS / 30))); do
  sleep 30
  echo "$((i * 30)) s: memory $(ps -o rss= -p $(pgrep -n cryo) 2>/dev/null || echo gone) KB" | tee -a $OUT/memory.txt
done
pkill -n cryo; wait $P 2>/dev/null
echo "== script errors:"; grep -i "error\|panicked" $OUT/log.txt | grep -v ALSA | head || true
python3 - "$OUT/sound.wav" <<'PY'
import sys, struct
d = open(sys.argv[1], 'rb').read()[44:]
n = len(d) // 2
peak = max((abs(v) for v in struct.unpack('<%dh' % min(n, 4_000_000), d[:min(n, 4_000_000) * 2])), default=0)
print("== sound: %.0f s captured, loudest sample %d of 32767" % (n / 2 / 44100, peak))
PY
