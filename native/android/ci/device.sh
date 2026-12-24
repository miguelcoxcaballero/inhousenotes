#!/usr/bin/env bash
# Runs on the emulator: instrumentation suite, then start-up time and frame statistics of the optimised APK.
set -uo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-$PWD/build/device}
P=com.local.inhousenotes
mkdir -p "$OUT"
adb logcat -c
adb shell settings put global window_animation_scale 1
adb shell settings put secure immersive_mode_confirmations confirmed
status=0
adb install -r -t app/build/outputs/apk/debug/app-debug.apk || exit 1
adb install -r -t app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk || exit 1
adb shell am instrument -w $P.test/androidx.test.runner.AndroidJUnitRunner | tee "$OUT/instrumentation.txt"
grep -q '^OK (' "$OUT/instrumentation.txt" || status=1
adb pull "/sdcard/Android/data/$P/files/shots" "$OUT/" || true
# The Google mock on this machine: signed in, open, write, "Drive" has it, kill, reopen.
( cd ../.. && exec node tests/v6/mock/http.mjs --port 4460 --scene library --scene dense-20 ) > "$OUT/mock.txt" 2>&1 &
MOCK=$!
trap 'kill $MOCK 2>/dev/null' EXIT
sleep 3
signed() { # <test> <file>
  adb shell am instrument -w -e class $P.SignedInTest#$1 -e ihn.mock http://10.0.2.2:4460 $P.test/androidx.test.runner.AndroidJUnitRunner | tee "$OUT/$1.txt"
  grep -q '^OK (' "$OUT/$1.txt" || status=1
}
curl -s http://127.0.0.1:4460/__mock/files > "$OUT/files-before.json"
signed a_homeOpenWrite
adb shell am force-stop $P; sleep 1
signed b_reopened
curl -s http://127.0.0.1:4460/__mock/files > "$OUT/files-after.json"
curl -s http://127.0.0.1:4460/__mock/calls > "$OUT/calls.json"
curl -s "http://127.0.0.1:4460/__mock/content?id=lib-doc-ideas" > "$OUT/ideas.pdf"
adb pull "/sdcard/Android/data/$P/files/shots" "$OUT/" || true
adb logcat -d > "$OUT/logcat-tests.txt"
grep -E 'ihn|FATAL|AndroidRuntime|DEBUG  *:' "$OUT/logcat-tests.txt" | tail -120 > "$OUT/logcat-ihn.txt"

# The same code as a release, signed with the debug key.
APK=$(ls app/build/outputs/apk/benchmark/*.apk 2>/dev/null | head -1)
if [ -n "$APK" ]; then
  adb uninstall $P >/dev/null; adb install -r "$APK" || exit 1
  : > "$OUT/start.txt"
  for n in 1 2 3 4 5 6 7 8; do
    adb shell am force-stop $P; sleep 1
    adb shell am start -W -n $P/.MainActivity | grep -E 'TotalTime|WaitTime' | tr '\n' ' ' >> "$OUT/start.txt"; echo >> "$OUT/start.txt"
    sleep 3
  done
  cat "$OUT/start.txt"
  adb exec-out screencap -p > "$OUT/benchmark-start.png"
  # Frames are measured signed in, on Home and on a page of 20 dense pages.
  M="-n $P/.MainActivity --es ihn.mock http://10.0.2.2:4460"
  report() { adb shell am start -n $P/.MainActivity --es ihn.frames "$1" >/dev/null; sleep 1; }
  adb shell am start $M >/dev/null; sleep 1; adb shell am force-stop $P; adb shell am start $M >/dev/null; sleep 10
  adb exec-out screencap -p > "$OUT/benchmark-home.png"
  report before
  size=$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1); W=${size%x*}; H=${size#*x}
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 12); do
    adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250
    adb shell input swipe $((W/2)) $((H*2/10)) $((W/2)) $((H*8/10)) 250
  done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-scroll.txt"
  report scroll-home; sleep 3; report idle-home
  adb shell am start $M -a android.intent.action.VIEW -d 'https://inhousenotes.com/?drive=scene-dense-20' >/dev/null; sleep 12
  adb exec-out screencap -p > "$OUT/benchmark-document.png"
  report open-document
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 20); do adb shell input stylus swipe $((W/5)) $((H*4/10 + n*12)) $((W*4/5)) $((H*4/10 + n*12)) 200; done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-pen.txt"
  report pen
  for n in $(seq 1 6); do adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250; done
  report scroll-document; sleep 3; report idle-document
  adb exec-out screencap -p > "$OUT/benchmark-pen.png"
  adb shell dumpsys meminfo $P > "$OUT/meminfo.txt"
  for f in scroll pen; do echo "== $f"; grep -E 'Total frames|Janky frames|percentile' "$OUT/gfxinfo-$f.txt" | head -8; done | tee "$OUT/frames.txt"
  adb logcat -d -s ihn-frames ihn-start | grep -oE "ihn-(frames|start).*" | tee -a "$OUT/frames.txt"
  grep -E 'TOTAL PSS|TOTAL:|Native Heap|Dalvik Heap|Graphics' "$OUT/meminfo.txt" | head -6 | tee -a "$OUT/frames.txt"
  adb logcat -d > "$OUT/logcat-benchmark.txt"
  grep -q "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" && { echo "crash in the benchmark build"; grep -A25 "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" | head -60; status=1; }
fi
exit $status
