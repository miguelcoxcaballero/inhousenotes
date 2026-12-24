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
  size=$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1); W=${size%x*}; H=${size#*x}
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 12); do
    adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250
    adb shell input swipe $((W/2)) $((H*2/10)) $((W/2)) $((H*8/10)) 250
  done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-scroll.txt"
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 20); do adb shell input stylus swipe $((W/5)) $((H*4/10 + n*12)) $((W*4/5)) $((H*4/10 + n*12)) 200; done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-pen.txt"
  adb exec-out screencap -p > "$OUT/benchmark-pen.png"
  adb shell dumpsys meminfo $P > "$OUT/meminfo.txt"
  for f in scroll pen; do echo "== $f"; grep -E 'Total frames|Janky frames|percentile' "$OUT/gfxinfo-$f.txt" | head -8; done | tee "$OUT/frames.txt"
  grep -E 'TOTAL PSS|TOTAL:|Native Heap|Dalvik Heap|Graphics' "$OUT/meminfo.txt" | head -6 | tee -a "$OUT/frames.txt"
  adb logcat -d > "$OUT/logcat-benchmark.txt"
  grep -q "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" && { echo "crash in the benchmark build"; grep -A25 "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" | head -60; status=1; }
fi
exit $status
