#!/usr/bin/env bash
# Runs on the emulator: instrumentation suite, then start-up time and frame statistics of the optimised APK.
set -uo pipefail
cd "$(dirname "$0")/.."
OUT=${1:-$PWD/build/device}
P=com.local.inhousenotes
mkdir -p "$OUT"
# Nothing here may wait for ever: a hung app or emulator ends in a failure with its log, not in a job without artifacts.
ADB=$(type -P adb)
adb() { local t=60; [ "${2:-}${3:-}" = aminstrument ] && t=300; [ "$1" = install ] && t=180
  timeout -k 5 $t "$ADB" "$@"; local r=$?; [ $r -ge 124 ] && echo "[$(date +%T)] TIMEOUT adb $*" | cut -c1-200 >&2; return $r; }
step() { echo "[$(date +%T)] == $*" | tee -a "$OUT/steps.txt"; }
"$ADB" logcat -c
"$ADB" logcat > "$OUT/logcat-all.txt" 2>/dev/null &
LOG=$!
( sleep 1500; echo "device.sh took longer than 25 minutes" >> "$OUT/steps.txt"; kill $$ ) > /dev/null 2>&1 &
DOG=$!
# What the machine around the emulator had left, and why the emulator ended if it did.
( while sleep 3; do echo "$(date +%T) $(ps -eo rss,comm | awk '/qemu/{s+=$1}END{printf "emulator %d MB", s/1024}') $(awk '/MemAvailable/{printf "free %d MB", $2/1024}' /proc/meminfo)"; done ) > "$OUT/host.txt" 2>/dev/null &
HOST=$!
MOCK=; LONG=
finish() { kill $LOG $DOG $HOST $MOCK $LONG 2>/dev/null; sudo -n dmesg -T 2>/dev/null | tail -30 > "$OUT/host-kernel.txt"; gzip -f "$OUT/logcat-all.txt" 2>/dev/null; }
trap finish EXIT; trap 'exit 1' TERM
step instrumentation
adb shell settings put global window_animation_scale 1
adb shell settings put secure immersive_mode_confirmations confirmed
# "Pixel Launcher isn't responding" would take the next tap. An app of ours that hangs fails by name instead.
adb shell settings put global hide_error_dialogs 1
hung() { adb logcat -d -b all -s ActivityManager:E | grep -A6 "ANR in $P" && { echo "Notes stopped responding ($1)"; status=1; }; }
status=0
adb install -r -t app/build/outputs/apk/debug/app-debug.apk || exit 1
adb install -r -t app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk || exit 1
adb shell am instrument -w $P.test/androidx.test.runner.AndroidJUnitRunner | tee "$OUT/instrumentation.txt"
grep -q '^OK (' "$OUT/instrumentation.txt" || status=1
adb pull "/sdcard/Android/data/$P/files/shots" "$OUT/" || true
# The Google mock on this machine: signed in, open, write, "Drive" has it, kill, reopen.
( cd ../.. && exec node tests/v6/mock/http.mjs --port 4460 --scene library --scene dense-20 ) > "$OUT/mock.txt" 2>&1 &
MOCK=$!
sleep 3
step signed in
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
  step benchmark build: start
  adb uninstall $P >/dev/null; adb install -r "$APK" || exit 1
  : > "$OUT/start.txt"
  for n in 1 2 3 4 5 6 7 8; do
    adb shell am force-stop $P; sleep 1
    adb shell am start -W -n $P/.MainActivity | grep -E 'TotalTime|WaitTime' | tr '\n' ' ' >> "$OUT/start.txt"; echo >> "$OUT/start.txt"
    sleep 3
  done
  cat "$OUT/start.txt"
  # Where the main thread is while the app starts.
  for n in 1 2 3; do adb shell am force-stop $P; sleep 1; adb shell am start -W -n $P/.MainActivity --ez ihn.watch true >/dev/null; sleep 4; done
  adb logcat -d -s ihn-watch ihn-start | tail -48 | cut -c1-900 > "$OUT/start-watch.txt"
  sleep 5
  adb exec-out screencap -p > "$OUT/benchmark-start.png"
  # Frames are measured signed in, on Home and on a page of 20 dense pages.
  M="-n $P/.MainActivity --es ihn.mock http://10.0.2.2:4460"
  report() { adb shell am start -n $P/.MainActivity --es ihn.frames "$1" >/dev/null; sleep 1; }
  step benchmark build: signed in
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
  # A folder opens and closes: Files, the last tab, starts with them.
  adb shell input tap $((W*851/1000)) $((H*930/1000)); sleep 5; adb exec-out screencap -p > "$OUT/benchmark-files.png"
  report before-folders
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 6); do
    adb shell input tap $((W*17/100)) $((H*38/100)); sleep 2; [ $n = 1 ] && adb exec-out screencap -p > "$OUT/benchmark-folder.png"
    adb shell input keyevent BACK; sleep 2
  done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-folders.txt"
  report folders
  adb exec-out screencap -p > "$OUT/benchmark-files-after.png"
  adb shell am start $M -a android.intent.action.VIEW -d 'https://inhousenotes.com/?drive=scene-dense-20' >/dev/null; sleep 12
  adb exec-out screencap -p > "$OUT/benchmark-document.png"
  report open-document
  # Edit mode: the switch near the lower edge.
  adb shell input tap $((W*575/1000)) $((H*941/1000)); sleep 3; report edit
  adb exec-out screencap -p > "$OUT/benchmark-edit.png"
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 20); do adb shell input stylus swipe $((W/5)) $((H*4/10 + n*12)) $((W*4/5)) $((H*4/10 + n*12)) 200; done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-pen.txt"
  report pen
  for n in $(seq 1 6); do adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250; done
  report scroll-document; sleep 3; report idle-document
  adb exec-out screencap -p > "$OUT/benchmark-pen.png"
  adb shell dumpsys meminfo $P > "$OUT/meminfo.txt"
  step frames
  for f in scroll folders pen; do echo "== $f"; grep -E 'Total frames|Janky frames|percentile' "$OUT/gfxinfo-$f.txt" | head -8; done | tee "$OUT/frames.txt"
  adb logcat -d -s ihn-frames ihn-start | grep -oE "ihn-(frames|start).*" | tee -a "$OUT/frames.txt"
  grep -E 'TOTAL PSS|TOTAL:|Native Heap|Dalvik Heap|Graphics' "$OUT/meminfo.txt" | head -6 | tee -a "$OUT/frames.txt"
  adb logcat -d > "$OUT/logcat-benchmark.txt"
  hung "benchmark build"
  grep -q "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" && { echo "crash in the benchmark build"; grep -A25 "FATAL EXCEPTION\|Fatal signal" "$OUT/logcat-benchmark.txt" | head -60; status=1; }
fi

# The release APK itself (R8, no test hook), signed here with a throwaway key: starts, draws, takes a tap, survives a restart.
APK=$(ls app/build/outputs/apk/release/*.apk 2>/dev/null | head -1)
if [ -n "$APK" ]; then
  step release build
  tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
  # A key for this run only; the published key never comes here.
  keytool -genkeypair -keystore "$OUT/test.keystore" -storepass android -keypass android -alias test -keyalg RSA -keysize 2048 -validity 2 -dname CN=test 2>/dev/null || exit 1
  "$tools/apksigner" sign --ks "$OUT/test.keystore" --ks-pass pass:android --key-pass pass:android --out "$OUT/release.apk" "$APK" || exit 1
  adb uninstall $P >/dev/null; adb logcat -c; adb install -r "$OUT/release.apk" || exit 1; rm "$OUT/release.apk" "$OUT/test.keystore"
  shot() { adb exec-out screencap -p > "$OUT/release-$1.png"; }
  adb shell am start -W -n $P/.MainActivity; sleep 8; shot start
  size=$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1); W=${size%x*}; H=${size#*x}
  adb shell input tap $((W/2)) $((H*909/1000)); sleep 2; shot sheet
  adb shell input keyevent BACK; sleep 1; adb shell am force-stop $P; adb shell am start -W -n $P/.MainActivity; sleep 5; shot again
  adb logcat -d > "$OUT/logcat-release.txt"
  hung "release build"
  grep -E 'ihn|AndroidRuntime' "$OUT/logcat-release.txt" | tail -40
  adb shell pidof $P >/dev/null || { echo "the release app is not running"; status=1; }
  grep -A25 "FATAL EXCEPTION\|Fatal signal\|UnsatisfiedLinkError\|NoSuchMethodError" "$OUT/logcat-release.txt" | grep -q "$P" && { echo "the release app crashed"; status=1; }
  cmp -s "$OUT/release-start.png" "$OUT/release-sheet.png" && { echo "the release app ignored a tap"; status=1; }
  [ "$(adb logcat -d -s ihn-start | grep -c drawn)" -ge 2 ] || { echo "the release app did not draw"; status=1; }
fi
# Last, because it has ended the emulator before: a library of 120 documents in the benchmark build.
APK=$(ls app/build/outputs/apk/benchmark/*.apk 2>/dev/null | head -1)
if [ -n "$APK" ]; then
  step long library
  # A library of 120 documents: every card has a blurred label.
  ( cd ../.. && exec node tests/v6/mock/http.mjs --port 4461 --scene long ) > "$OUT/mock-long.txt" 2>&1 &
  LONG=$!
  adb uninstall $P >/dev/null; adb logcat -c; adb install -r "$APK" || exit 1; M="-n $P/.MainActivity --es ihn.mock http://10.0.2.2:4461"
  adb shell am start $M >/dev/null; sleep 3; adb shell am force-stop $P; adb shell am start $M >/dev/null; sleep 15
  adb exec-out screencap -p > "$OUT/benchmark-long.png"
  # Files, the last tab, shows all of them.
  adb shell input tap $((W*851/1000)) $((H*930/1000)); sleep 5
  adb exec-out screencap -p > "$OUT/benchmark-long-files.png"
  report before-long
  adb shell dumpsys gfxinfo $P reset >/dev/null
  for n in $(seq 1 8); do adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250; done
  adb shell dumpsys gfxinfo $P > "$OUT/gfxinfo-long.txt"
  report scroll-long
  adb exec-out screencap -p > "$OUT/benchmark-long-end.png"
  adb shell dumpsys meminfo $P | grep 'TOTAL PSS' | sed 's/^/long library: /' | tee "$OUT/meminfo-long.txt"
  kill $LONG 2>/dev/null; LONG=
  # In px of the list, not in frames: a frame takes the emulator's GPU, which is software, up to seconds. 0 when a swipe opened a folder.
  n=$(adb logcat -d -s ihn-frames | grep '"scroll-long"' | grep -oE 'scrolled [0-9]+ px' | grep -oE '[0-9]+' | tail -1)
  hung "long library"
  [ "${n:-0}" -ge "$H" ] || { echo "the long library does not scroll: ${n:-no} px in eight swipes"; status=1; }
  { echo "== long"; grep -E 'Total frames|Janky frames|percentile' "$OUT/gfxinfo-long.txt" | head -8; adb logcat -d -s ihn-frames | grep -oE "ihn-frames.*"; cat "$OUT/meminfo-long.txt"; } | tee -a "$OUT/frames.txt"
fi
exit $status
