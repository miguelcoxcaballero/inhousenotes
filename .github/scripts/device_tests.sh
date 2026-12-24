#!/usr/bin/env bash
# Runs the device tests of the generated Android project on the connected emulator.
set -uo pipefail
proof="$RUNNER_TEMP/device-proof"; mkdir -p "$proof"
adb install -r -t "$1/app/build/outputs/apk/debug/app-debug.apk" || exit 1
adb install -r -t "$1/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk" || exit 1
adb logcat -c
runner=$(adb shell pm list instrumentation | tr -d '\r' | sed -n 's/^instrumentation:\(com\.local\.inhousenotes[^ ]*\).*/\1/p' | head -1)
adb shell am instrument -w -e class com.local.inhousenotes.InhouseSpeechTest "$runner" | tee "$proof/result.txt"
adb exec-out screencap -p > "$proof/screen.png"
adb logcat -d > "$proof/logcat.txt"
grep -q '^OK (' "$proof/result.txt"
