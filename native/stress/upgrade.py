#!/usr/bin/env python3
"""Verify an install-over with synthetic Chromium data on a fresh, disposable Android emulator."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import time

from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "com.local.inhousenotes"
DATA = "/data/user/0/" + PACKAGE
SOURCE = DATA + "/app_webview"
STORE = DATA + "/files/ihn"
DATABASE = STORE + "/store.db"
PRIOR = "1bd3e0eb0d75f8bcd363c0455e684fbe00775a31fe4adfb2c135706144d4c3d0"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def command(*args, timeout=300, env=None):
    return subprocess.check_output(args, cwd=ROOT, timeout=timeout, env=env, text=True).strip()


def adb(*args, timeout=300):
    return command("adb", *args, timeout=timeout)


def shell(script, timeout=240):
    return adb("shell", script, timeout=timeout)


def event(message):
    print(time.strftime("%H:%M:%S", time.gmtime()), message, flush=True)


def validate(spec):
    require(digest(spec.old) == PRIOR, "expected the published v1.0.30 APK")
    command(sys.executable, "-B", ".github/scripts/verify_native_apk.py",
            "--previous", spec.old, "--apk", spec.new, "--version-name", spec.version,
            "--version-code", spec.code, "--changelog", "Check existing signed artifact")
    reference = json.loads((spec.fixture / "expected.json").read_text())
    require(reference["origin"] == "https://inhousenotes.com", "wrong WebView origin")
    require(len(reference["documents"]) == 2 and len(reference["assets"]) >= 2,
            "incomplete test fixture")
    require(all(d["account"] == "ana@example.test" and d["added"] == 4 for d in reference["documents"]),
            "only this test's synthetic account is accepted")
    require(not spec.kill or reference["padding"] >= 5000, "kill trial needs multiple transactions")
    return reference


def emulator():
    serial = adb("get-serialno")
    require(re.fullmatch(r"emulator-\d+", serial), "only a local emulator can be used")
    require(shell("getprop ro.kernel.qemu") == "1", "physical devices are forbidden")
    require(shell("getprop sys.boot_completed") == "1", "emulator has not booted")
    require(shell("getprop ro.debuggable") == "1", "need a userdebug emulator")
    adb("root")
    adb("wait-for-device")
    require(shell("id -u") == "0", "the disposable emulator must support adb root")
    require(shell("am get-current-user") == "0", "unexpected Android user")
    return serial


def network(online):
    event("Restoring emulator connectivity" if online else "Disconnecting the emulator")
    if online:
        shell("cmd connectivity airplane-mode disable; svc data enable; svc wifi enable")
    else:
        shell("cmd connectivity airplane-mode enable; svc data disable; svc wifi disable")
    deadline = time.monotonic() + 180
    attempted = False
    while time.monotonic() < deadline:
        status = shell("dumpsys connectivity | grep -i 'Active default network' | head -1 || true")
        state = status.split(":", 1)[-1].strip()
        if (online and state.isdigit()) or (not online and state.lower() in ("none", "null", "-1")):
            event("Connectivity confirmed, default network " + state)
            return
        if online and not attempted:
            # AndroidWifi is the standard AVD's built-in network.
            shell("cmd wifi connect-network AndroidWifi open >/dev/null 2>&1 || true")
            attempted = True
        time.sleep(1)
    raise RuntimeError("could not confirm emulator connectivity")


def profile_manifest():
    # Capture bytes, identity and modification time. Reading changes access
    # times, which are not evidence of an importer writing into the source.
    text = shell("cd " + SOURCE + " && find . -type f -print0 | xargs -0 sha256sum")
    files = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})\s+\./(.+)", line)
        require(match, "unexpected profile digest output")
        files[match[2]] = match[1]
    stat = shell("cd " + SOURCE + " && find . -print0 | xargs -0 stat -c '%i %h %s %Y %a %n' | sort")
    require(stat, "empty WebView profile")
    return files, stat


def install(spec):
    event("Checking signed APKs and isolated fixture")
    reference = validate(spec)
    serial = emulator()
    require(not shell("pm list packages " + PACKAGE), "existing apps must be left alone")
    require(shell(f"test ! -e {DATA} && echo fresh") == "fresh", "existing data directory")
    spec.output.mkdir(mode=0o700)
    profile = spec.fixture / "app_webview"
    entries = list(profile.rglob("*"))
    require(entries and not profile.is_symlink() and not any(p.is_symlink() for p in entries),
            "expected an isolated profile without links")
    expected = {p.relative_to(profile).as_posix(): digest(p) for p in entries if p.is_file()}
    require(any(k.startswith("Default/IndexedDB/https_inhousenotes.com_0.") for k in expected),
            "missing fixture origin")
    network(False)
    quiet()
    event("Installing the published Android v1.0.30 on an empty emulator")
    require("Success" in adb("install", spec.old), "old APK installation failed")
    owner = shell("stat -c %u " + DATA)
    require(owner.isdigit() and int(owner) >= 10000, "invalid package owner")
    require(shell(f"test ! -e {SOURCE} && echo fresh") == "fresh", "existing WebView data")
    # Provision exactly once before the install-over. Never launch a real
    # account or let an old WebView rewrite a newer Chromium test fixture.
    adb("push", profile, SOURCE)
    shell(f"chown -R {owner}:{owner} {SOURCE} && restorecon -RF {SOURCE}")
    initial = profile_manifest()
    require(initial[0] == expected, "profile provisioning changed bytes")
    event("Updating the installed app with adb install -r")
    require("Success" in adb("install", "-r", spec.new, timeout=600), "signed update failed")
    require(owner == shell("stat -c %u " + DATA), "package owner changed")
    require(initial == profile_manifest(), "install-over changed the origin")
    require(shell(f"test ! -e {DATABASE} && echo fresh") == "fresh", "unexpected native store")
    proof = dict(serial=serial, source=initial, owner=owner, previous=PRIOR, apk=digest(spec.new),
                 expected=digest(spec.fixture / "expected.json"), chromium=reference["chromium"],
                 interrupted=spec.kill)
    (spec.output / "installed.json").write_text(json.dumps(proof))
    event("Same signer accepted and Chromium profile unchanged")
    return proof


def options():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("fixture", "output", "old", "new"):
        p.add_argument("--" + name, type=lambda s: Path(s).resolve(), required=True)
    p.add_argument("--version", default="2.0.0")
    p.add_argument("--code", default="32")
    p.add_argument("--kill", action="store_true")
    p.add_argument("--check-home", action="store_true",
                   help="require both fixture titles on Home using local Tesseract OCR")
    spec = p.parse_args()
    require(not spec.check_home or shutil.which("tesseract"), "--check-home requires tesseract")
    return spec


def cargo_check(spec, case, store=None):
    env = dict(os.environ, IHN_DEVICE_FIXTURE=str(spec.fixture))
    if store:
        env["IHN_DEVICE_COPY"] = str(store)
    out = command("cargo", "test", "--manifest-path", "native/stress/Cargo.toml",
                  "--release", "--locked", "--", "--exact", "device::" + case,
                  "--ignored", "--nocapture", env=env, timeout=1200)
    require("test result: ok. 1 passed" in out, "the native verifier did not run")


def pull(spec, label):
    path = spec.output / label
    require(not path.exists(), "use a fresh evidence directory")
    adb("pull", STORE, path)
    require((path / "store.db").is_file(), "native database missing")
    return path


def launch():
    result = shell(f"am start -W -n {PACKAGE}/.MainActivity")
    require("Status: ok" in result, "native activity did not start")


def interrupt(spec, owner):
    # Poll from inside the emulator to avoid a whole ADB round trip between a
    # committed piece and the signal. Never address a PID without checking its
    # package and installed UID. The post-kill WAL is independently examined.
    event("Interrupting a committed, incomplete migration")
    cmd = f"""
set -eu
db={DATABASE}
pkg={PACKAGE}
command -v sqlite3 >/dev/null
am start -n "$pkg/.MainActivity" >/dev/null &
i=0
while [ "$i" -lt 6000 ]; do
  i=$((i+1))
  if [ -f "$db" ]; then
    pid=$(pidof -s "$pkg" || true)
    if [ -n "$pid" ] && [ "$(stat -c %u /proc/$pid)" = {owner} ]; then
      count=$(sqlite3 -readonly "$db" "SELECT count(*) FROM meta WHERE k LIKE 'imported:%'" 2>/dev/null || true)
      if [ "$((count+0))" -gt 0 ]; then
        kill -9 "$pid"
        am force-stop "$pkg"
        echo INTERRUPTED
        exit 0
      fi
    fi
  fi
  sleep 0.01
done
exit 1
"""
    require("INTERRUPTED" in shell(cmd), "the import completed before interruption")
    cut = pull(spec, "interrupted")
    # SQLite sees only committed rows, even if a later commit was being written.
    uri = (cut / "store.db").as_uri() + "?mode=ro"
    with sqlite3.connect(uri, uri=True) as db:
        pieces = db.execute("SELECT count(*) FROM meta WHERE k LIKE 'imported:%'").fetchone()[0]
        final = db.execute("SELECT v FROM meta WHERE k='legacy_import'").fetchone()
        require(pieces > 0 and not final, "not a verified interruption during import")
    event("Confirmed incomplete migration after SIGKILL")
    return pieces


def wait_for_import():
    deadline = time.monotonic() + 300
    while time.monotonic() < deadline:
        status = shell(f'''if [ -f {DATABASE} ]; then
            sqlite3 -readonly {DATABASE} "SELECT v FROM meta WHERE k='legacy_import'" 2>/dev/null || true
        fi''')
        if status == "done":
            return
        time.sleep(0.5)
    raise RuntimeError("no successful Android migration marker")


def wait_for_frame():
    # Android can report a successful launch while the window only contains
    # the splash background. CoreView's first draw emits the app's boot mark.
    pid = shell("pidof -s " + PACKAGE)
    require(pid.isdigit(), "no running Notes process")
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        marks = adb("logcat", "-d", "--pid=" + pid, "-s", "ihn-start:I")
        if re.search(r"\bihn-start:\s+.*\bdrawn=\d+", marks):
            return pid
        require(pid == shell("pidof -s " + PACKAGE), "process changed before the first frame")
        time.sleep(0.5)
    raise RuntimeError("no native frame drawn by Notes")


def quiet():
    # "Pixel Launcher isn't responding" covers the documents on a busy runner. Stopping it closes a dialog that is
    # already there; a hang of Notes itself is looked for in the log (capture).
    shell("settings put global hide_error_dialogs 1; am force-stop com.google.android.apps.nexuslauncher")


def visible_documents(image):
    # The only eligible input is our disposable emulator with synthetic notes.
    # Do not keep the OCR text. A loaded toolbar or a skeleton is insufficient.
    # The titles are black on the colour of their card, which the reader takes for a picture: only the darkest ink stays.
    ink = io.BytesIO()
    Image.open(io.BytesIO(image)).convert("L").point(lambda v: 0 if v < 70 else 255).save(ink, "PNG")
    words = subprocess.check_output(
        ["tesseract", "stdin", "stdout", "-l", "eng", "--psm", "11"],
        input=ink.getvalue(), timeout=30, stderr=subprocess.DEVNULL,
        env=dict(os.environ, OMP_THREAD_LIMIT="1"),
    ).decode(errors="replace").lower()
    return all(name in words for name in ("inline", "template"))


def capture(spec, mode):
    pid = wait_for_frame()
    # Let Home consume the imported library and resolve any silent login.
    deadline = time.monotonic() + 180
    while True:
        time.sleep(3)
        screenshot = subprocess.check_output(["adb", "exec-out", "screencap", "-p"], timeout=180)
        require(screenshot.startswith(b"\x89PNG\r\n\x1a\n") and screenshot.endswith(b"IEND\xaeB\x60\x82"),
                "invalid or truncated display capture")
        require(pid == shell("pidof -s " + PACKAGE), "process changed after its first frame")
        # The dialogs are hidden (verify): a hang of Notes itself has to fail here instead.
        require("ANR in " + PACKAGE not in adb("logcat", "-d", "-b", "all", "-s", "ActivityManager:E"), "Notes stopped responding")
        (spec.output / (mode + ".png")).write_bytes(screenshot)
        if not spec.check_home or visible_documents(screenshot):
            return
        require(time.monotonic() < deadline, "could not confirm both document titles on Home " + mode)


def verify(spec, proof):
    require(proof["serial"] == emulator(), "the emulator changed")
    require(proof["apk"] == digest(spec.new), "the signed APK changed")
    require(proof["expected"] == digest(spec.fixture / "expected.json"), "the reference changed")
    require(proof["owner"] == shell("stat -c %u " + DATA), "package owner changed")
    require(proof["interrupted"] == spec.kill, "trial does not match the installation")
    initial = tuple(proof["source"])
    require(initial == profile_manifest(), "the provisioned profile changed")
    quiet()
    pieces = interrupt(spec, proof["owner"]) if spec.kill else None
    if spec.kill:
        require(initial == profile_manifest(), "the interrupted importer changed the origin")
    for mode in ("offline", "online"):
        if mode == "online":
            network(True)
        event("Starting the updated app " + mode)
        launch()
        wait_for_import()
        capture(spec, mode)
        shell("am force-stop " + PACKAGE)
        require(initial == profile_manifest(), "Android modified the Chromium source " + mode)
        destination = pull(spec, mode)
        cargo_check(spec, "installed_apk", destination)
        event("Verified Android " + mode + " store against the original editable revisions")
    record = json.loads((spec.fixture / "expected.json").read_text())
    summary = dict(
        command="python3 native/stress/upgrade.py --fixture <fixture> --old <v1.0.30> --new <signed> --output <new>" +
                (" --kill" if spec.kill else "") + (" --check-home" if spec.check_home else ""),
        sourceRun=os.environ.get("IHN_SOURCE_RUN"), candidateCommit=os.environ.get("IHN_APK_COMMIT"),
        verifierCommit=command("git", "rev-parse", "HEAD"),
        verifierDirty=bool(command("git", "status", "--porcelain", "--", "native", "rust", "host", "tests/v6")),
        candidateSha256=proof["apk"], priorSha256=PRIOR, referenceSha256=proof["expected"],
        chromium=proof["chromium"], androidApi=shell("getprop ro.build.version.sdk"),
        scope="Real install -r over v1.0.30. Prepared synthetic Chromium data. Reopen offline and online. No real account or Drive upload.",
        homeTitlesVerified=spec.check_home, firstDrawVerified=True, uidPreserved=True, sourceUnchanged=True, sourceFiles=len(initial[0]), checkedAfter=["offline", "online"],
        interrupted=spec.kill, unitsCommittedBeforeKill=pieces,
        documents=len(record["documents"]), addedStrokes=sum(d["added"] for d in record["documents"]),
        distinctImages=len(record["assets"]), batchKeys=record["padding"],
    )
    (spec.output / "upgrade.json").write_text(json.dumps(summary, indent=2) + "\n")
    event("Signed upgrade checks passed")


def main():
    spec = options()
    cargo_check(spec, "fixture_import")
    proof = install(spec)
    verify(spec, proof)


if __name__ == "__main__":
    main()
