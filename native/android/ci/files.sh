#!/usr/bin/env bash
# One question: what does the Files tab with many documents ask of the system, and does the emulator survive it?
# files.sh <out> <benchmark apk> <documents> <filters to leave out, or "-"> [1: stack of a crash of the emulator]
set -uo pipefail
OUT=$1; APK=$2; N=$3; OFF=$4 TRACE=${5:-}; P=com.local.inhousenotes
mkdir -p "$OUT"; cd "$(dirname "$0")/../../.."
ADB=$(type -P adb)
adb() { timeout -k 2 "${T:-30}" "$ADB" "$@"; }
now() { date +%T.%1N; }
"$ADB" logcat -c; "$ADB" logcat > "$OUT/logcat.txt" 2>/dev/null & LOG=$!
( while sleep 1; do echo "$(now) $(ps -eo rss,pcpu,comm | awk '/qemu/{r+=$1;c+=$2}END{printf "emulator %d MB, %d %% cpu", r/1024, c}') $(awk '/MemAvailable/{printf "free %d MB", $2/1024}' /proc/meminfo)"; done ) > "$OUT/host.txt" 2>/dev/null & HOST=$!
node native/android/ci/cards.mjs "$N" 4461 > "$OUT/mock.txt" 2>&1 & MOCK=$!
finish() { kill $LOG $HOST $MOCK 2>/dev/null; sudo -n dmesg -T 2>/dev/null | tail -60 > "$OUT/kernel.txt"; cp -r /tmp/android-runner/emu-crash* "$OUT/" 2>/dev/null; true; }
trap finish EXIT
adb shell settings put global hide_error_dialogs 1
T=180 adb install -r "$APK" || exit 1
M="-n $P/.MainActivity --es ihn.mock http://10.0.2.2:4461"; [ "$OFF" = - ] || M="$M --es ihn.off $OFF"
adb shell am start $M >/dev/null; sleep 4; adb shell am force-stop $P; adb shell am start $M >/dev/null; sleep 15
size=$(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1); W=${size%x*}; H=${size#*x}
kept() { echo "== $(now) $1"; T=10 adb shell dumpsys gfxinfo $P | grep -iE 'Total GPU memory|Total CPU memory|Layers|Texture|Render ?Target|bytes' | head -20
  T=10 adb shell dumpsys meminfo $P | grep -E 'TOTAL PSS|Graphics:|Native Heap:|GL mtrack|EGL mtrack' | head -6
  T=10 adb shell dumpsys SurfaceFlinger > "$OUT/sf.txt" 2>/dev/null; grep -iE 'Total allocated|allocated buffers' "$OUT/sf.txt" | head -3; echo "surfaceflinger layers: $(grep -c "^+ .*Layer\|^+ Layer" "$OUT/sf.txt")"; }
report() { adb shell am start -n $P/.MainActivity --es ihn.frames "$1" >/dev/null; sleep 1; adb logcat -d -s ihn-frames | tail -1 | tee -a "$OUT/frames.txt" | grep -oE '"kept":"[^"]*"'; }
{
  kept "Home, $N documents, off: $OFF"; report home
  if [ -n "$TRACE" ]; then
    sudo -n gdb -p "$(pgrep -f qemu-system | head -1)" -batch -ex 'set pagination off' -ex 'handle all nostop noprint pass' -ex 'handle SIGSEGV SIGABRT SIGILL SIGBUS stop print' -ex continue \
      -ex 'bt 40' -ex 'x/6i $pc' -ex 'info registers' -ex 'thread apply all bt 6' > "$OUT/crash.txt" 2>&1 &
    sleep 25
  fi
  echo "== $(now) tap on Files"
  adb shell input tap $((W*851/1000)) $((H*930/1000))
  for s in 1 2 3 4 5 6; do kept "after the tap, $s"; sleep 1; done
  report files
} 2>&1 | tee "$OUT/kept.txt"
adb exec-out screencap -p > "$OUT/files.png"
for n in 1 2 3 4 5 6; do adb shell input swipe $((W/2)) $((H*8/10)) $((W/2)) $((H*2/10)) 250; done
{ report scroll; kept "after scrolling"; } 2>&1 | tee -a "$OUT/kept.txt"
adb exec-out screencap -p > "$OUT/scrolled.png"
adb logcat -d | grep -q "ANR in $P" && { echo "Notes stopped responding"; exit 1; }
[ "$(adb get-state 2>/dev/null)" = device ] && [ -n "$(adb shell pidof $P)" ] || { echo "the emulator or the app ended"; exit 1; }
n=$(grep '"kept"' "$OUT/kept.txt" | tail -1 | grep -oE 'scrolled [0-9]+' | grep -oE '[0-9]+')
[ "${n:-0}" -ge "$H" ] || [ "$N" -lt 50 ] || { echo "Files does not scroll: ${n:-no} px"; exit 1; }
echo "alive with $N documents, off: $OFF"
