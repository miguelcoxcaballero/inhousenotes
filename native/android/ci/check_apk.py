#!/usr/bin/env python3
"""Fails when an APK holds anything of a web runtime. Usage: check_apk.py app.apk [--sdk DIR]"""
import argparse, os, re, subprocess, sys, tempfile, zipfile
from pathlib import Path

FORBIDDEN = re.compile(r"L(?:android/webkit|androidx/webkit|com/getcapacitor|org/apache/cordova|org/mozilla/geckoview|com/facebook/(?:react|hermes)|org/liquidplayer|app/cash/quickjs|com/eclipsesource/v8)/[\w/$]*;")
# A table of file types that androidx.core.content.FileProvider reads; no part of a web view.
ALLOWED = {"Landroid/webkit/MimeTypeMap;"}
WEB_FILES = re.compile(r"\.(?:js|mjs|cjs|html?|wasm|css|jsbundle|hbc)$", re.I)
WEB_LIBS = re.compile(r"(?:webview|chromium|cronet|hermes|jsc|v8|quickjs|capacitor)", re.I)


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("apk", type=Path)
    p.add_argument("--sdk", type=Path, default=Path(os.environ.get("ANDROID_HOME", Path.home() / "android-sdk")))
    a = p.parse_args()
    dexdump = sorted(a.sdk.glob("build-tools/*/dexdump"))[-1]
    bad = []
    with zipfile.ZipFile(a.apk) as z, tempfile.TemporaryDirectory() as tmp:
        names = z.namelist()
        bad += [f"web file {n}" for n in names if WEB_FILES.search(n)]
        bad += [f"web library {n}" for n in names if n.startswith("lib/") and WEB_LIBS.search(n.rsplit("/", 1)[1])]
        for n in (n for n in names if re.fullmatch(r"classes\d*\.dex", n)):
            f = Path(tmp) / n
            f.write_bytes(z.read(n))
            text = subprocess.run([dexdump, "-d", f], capture_output=True, text=True, errors="replace", check=True).stdout
            for m in sorted({m.group(0) for m in FORBIDDEN.finditer(text)} - ALLOWED):
                users = sorted({c for c in re.findall(r"Class descriptor\s+: '([^']+)'", text) if m in text.split(f"'{c}'", 1)[1].split("Class descriptor", 1)[0]})
                bad.append(f"{n}: {m} used by {', '.join(users[:5])}")
        libs = {}
        for n in names:
            if n.startswith("lib/"):
                libs.setdefault(n.split("/")[1], []).append(n.split("/")[2])
        print(f"{a.apk.name}: {a.apk.stat().st_size:,} bytes; libraries {libs}")
    for b in bad:
        print("FORBIDDEN", b)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
