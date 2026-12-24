#!/usr/bin/env python3
"""Measure main-thread wakeups on a disposable Android emulator without polling the running app."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import time

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "com.local.inhousenotes"
DURATION = 60
SHELL = r"""
set -eu
pkg=com.local.inhousenotes
pid=$(pidof -s "$pkg")
test -n "$pid"
echo "pid=$pid"
foreground() {
  test "$(pidof -s "$pkg")" = "$pid"
  dumpsys activity activities | grep -F 'topResumedActivity=' | grep -Fq "$pkg/.MainActivity"
}
frames() {
  dumpsys gfxinfo "$pkg" | grep 'Total frames rendered' | head -1
}
foreground
cd /sys/kernel/tracing/instances
mkdir "ihn-idle-$pid"
cleanup() {
  cd /sys/kernel/tracing/instances
  rmdir "ihn-idle-$pid"
}
trap cleanup EXIT
cd "ihn-idle-$pid"
echo 0 >tracing_on
echo mono >trace_clock
echo "pid == $pid" >events/sched/sched_waking/filter
echo 1 >events/sched/sched_waking/enable
frames
echo 1 >tracing_on
echo BEGIN >trace_marker
sleep 60
echo END >trace_marker
echo 0 >tracing_on
echo 0 >events/sched/sched_waking/enable
cat trace
frames
foreground
"""


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def classify(task):
    # Avoid recording app-specific thread names, URLs or unrelated process names.
    if re.fullmatch(r"Thread-\d+", task):
        return "attached-thread"
    if task.startswith("ihn-"):
        return "rust"
    if task.startswith("binder:"):
        return "binder"
    if "..." in task or "OkHttp" in task or "Okio" in task:
        return "possible-network"
    return "other"


def parse(text):
    pid = re.findall(r"^pid=(\d+)$", text, re.M)
    require(len(pid) == 1, "missing or ambiguous process")
    counts = re.findall(r"entries-in-buffer/entries-written:\s*(\d+)/(\d+)", text)
    require(len(counts) == 1 and counts[0][0] == counts[0][1] and "LOST EVENTS" not in text,
            "trace incomplete or overwritten")
    frames = list(map(int, re.findall(r"Total frames rendered:\s*(\d+)", text)))
    require(len(frames) == 2 and frames[1] >= frames[0], "invalid frame counters")
    marks = re.findall(r"(\d+\.\d+): tracing_mark_write: (BEGIN|END)\s*$", text, re.M)
    require([m[1] for m in marks] == ["BEGIN", "END"], "missing measurement boundary")
    start, end = [float(m[0]) for m in marks]
    require(end - start >= DURATION, "window shorter than 60 seconds")
    samples = re.findall(
        r"^\s*(.+?)-\d+\s+\[\d+\]\s+\S+\s+(\d+\.\d+): sched_waking: .*?\bpid=(\d+)\b", text, re.M)
    require(len(samples) + 2 == int(counts[0][0]), "unparsed trace event")
    timeline = []
    for task, seconds, target in samples:
        require(target == pid[0], "trace captured an unexpected thread")
        delay = float(seconds) - start
        if 0 <= delay < DURATION:
            timeline.append([round(delay * 1000, 3), classify(task)])
    return dict(observedSeconds=round(end - start, 6), measuredSeconds=DURATION,
                mainThreadWakeups=len(timeline), renderedFramesDuringBracket=frames[1] - frames[0],
                firstWakeupsMs=timeline[:32])


def run(*args, stdin=None):
    return subprocess.check_output(args, cwd=ROOT, timeout=300, text=True, input=stdin).strip()


def measure(args):
    with args.apk.open("rb") as file:
        expected = hashlib.file_digest(file, "sha256").hexdigest()
    require(re.fullmatch(r"emulator-\d+", run("adb", "get-serialno")), "local emulator required")
    require(run("adb", "shell", "getprop", "ro.kernel.qemu") == "1", "physical devices are forbidden")
    require(run("adb", "shell", "id", "-u") == "0", "use adb root on a disposable userdebug image")
    require(re.fullmatch(r"[a-f0-9]{7,40}", args.commit), "expected a git object ID")
    rev = run("git", "rev-parse", "--verify", args.commit + "^{commit}")
    apk = run("adb", "shell", "pm", "path", PACKAGE)
    require(re.fullmatch(r"package:/data/app/[\w.~/+=-]+/base.apk", apk), "unexpected APK path")
    digest = run("adb", "shell", "sha256sum", apk[8:]).split()[0]
    require(digest == expected, "the running APK does not match the specified artifact")
    date = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    trace = run("adb", "shell", "sh", "-s", stdin=SHELL)
    return dict(command="python3 -B native/stress/idle-device.py --apk <apk> --commit " +
                args.commit + " --run " + str(args.run) + " --scenario " + args.scenario,
                date=date, artifactCommit=rev, sourceRun=str(args.run), apkSha256=digest,
                verifierCommit=run("git", "rev-parse", "HEAD"),
                verifierDirty=bool(run("git", "status", "--porcelain", "--", "native/stress")),
                androidApi=run("adb", "shell", "getprop", "ro.build.version.sdk"),
                scenario=args.scenario,
                scope="Android foreground main-thread sched_waking events in a 60s window. "
                      "Includes framework wakeups, excludes background threads. Frame counters "
                      "bracket tracing and may include setup. Distinct from Platform.wake and power.",
                details=parse(trace))


def self_test():
    trace = """pid=101
Total frames rendered: 35
# entries-in-buffer/entries-written: 4/4   #P:2
              sh-100 [001] .....  3030.450000: tracing_mark_write: BEGIN
        Thread-4-204 [000] d..5.  3031.450000: sched_waking: comm=al.inhousenotes pid=101 prio=110 target_cpu=000
            Task-224 [000] d..5.  3090.450000: sched_waking: comm=al.inhousenotes pid=101 prio=110 target_cpu=000
              sh-100 [001] .....  3091.000000: tracing_mark_write: END
Total frames rendered: 37
"""
    result = parse(trace)
    require(result["firstWakeupsMs"] == [[1000., "attached-thread"]], "boundary or label")
    require(result["renderedFramesDuringBracket"] == 2, "wrong frame delta")
    for before, after in (("4/4", "4/5"), (" END", " LOST"), ("pid=101 prio", "pid=102 prio"),
                          ("3091.0", "3075.0"), ("37\n", "34\n"), ("sched_waking:", "other:")):
        try:
            parse(trace.replace(before, after))
        except RuntimeError:
            continue
        raise RuntimeError("malformed fixture accepted: " + before)
    print("Android idle trace and boundary checks passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--apk", type=Path)
    parser.add_argument("--commit")
    parser.add_argument("--run", type=int)
    parser.add_argument("--scenario", choices=["upgrade-online", "upgrade-offline", "mock-home"])
    args = parser.parse_args()
    if args.self_test:
        self_test()
    elif not (args.apk and args.commit and args.run and args.run > 0 and args.scenario):
        parser.error("specify --apk, --commit, --run and --scenario")
    else:
        print(json.dumps(measure(args), indent=2))


if __name__ == "__main__":
    main()
