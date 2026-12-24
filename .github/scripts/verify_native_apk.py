#!/usr/bin/env python3
"""Verify the native Android release and stage channel A after public byte verification.

Uses only the Python standard library and Android SDK build-tools. Run --self-test
without signing keys. No command here signs, uploads, changes a tag or pushes Git.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path
from zipfile import ZIP_STORED, BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "com.local.inhousenotes"
REPO = "miguelcoxcaballero/inhousenotes"
UPDATER = "com.inhouse.services.updater."
PROVIDER = PACKAGE + ".update-provider"
ABIS = {"arm64-v8a": (2, 183), "armeabi-v7a": (1, 40), "x86_64": (2, 62)}
JNI = b"Java_com_local_inhousenotes_core_NativeCore_"
PAGE = 16 * 1024
VENDOR = ROOT / "vendor/inhouse-services-updater"
FORBIDDEN = re.compile(
    rb"androidx?[./]webkit[./]|com[./]getcapacitor[./]|org[./]apache[./]cordova[./]"
    rb"|org[./]mozilla[./]geckoview[./]|com[./]facebook[./](?:react|hermes)[./]"
    rb"|org[./]liquidplayer[./]|app[./]cash[./]quickjs[./]|com[./]eclipsesource[./]v8[./]"
    rb"|capacitor(?:webview|bridge)|html[-_]runtime", re.I
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def sdk(tool, *args):
    root = os.getenv("ANDROID_HOME") or os.getenv("ANDROID_SDK_ROOT")
    require(root, "Set ANDROID_HOME to the Android SDK")
    exe = Path(root) / "build-tools/36.0.0" / tool
    return subprocess.check_output([exe, *args], text=True, encoding="utf-8", errors="replace")


def certificate(path):
    report = sdk("apksigner", "verify", "--verbose", "--print-certs", path)
    signers = re.findall(r"^Signer #\d+ certificate SHA-256 digest:\s*([a-f0-9]{64})\s*$", report, re.I | re.M)
    require(len(signers) == 1, "Expected exactly one verified APK signer")
    return signers[0].lower()


def identity(badging):
    match = re.search(r"^package: name='([^']+)' versionCode='(\d+)' versionName='([^']+)'", badging, re.M)
    require(match and match[1] == PACKAGE, f"Expected package {PACKAGE}")
    return match[3], int(match[2])


def xml_tree(dump):
    """Use aapt's indentation to keep permissions bound to the correct provider."""
    root = ET.Element("root")
    stack = [(-1, root)]
    for line in dump.splitlines():
        element = re.match(r"^(\s*)E: (\S+)", line)
        if element:
            indent = len(element[1])
            while indent <= stack[-1][0]:
                stack.pop()
            stack.append((indent, ET.SubElement(stack[-1][1], element[2])))
            continue
        attr = re.match(r"^\s*A: (?:android:)?([\w.-]+)(?:\(0x[0-9a-fA-F]+\))?=(.*)$", line)
        if attr:
            raw = attr[2]
            value = raw.split('"', 2)[1] if raw.startswith('"') else raw.split(" (Raw:", 1)[0].strip()
            stack[-1][1].set(attr[1], value)
    require(len(root) == 1, "Invalid binary XML tree")
    return root[0]


def flag(node, attr, expected):
    truth = {"true", "(type 0x12)0xffffffff", "(type 0x12)0x1"}
    false = {"false", "(type 0x12)0x0"}
    require(node.get(attr) in (truth if expected else false), f"{node.tag} {node.get('name')} needs {attr}={expected}")


def component(app, kind, name):
    found = [c for c in app.findall(kind) if c.get("name") == name]
    require(len(found) == 1, f"Missing or duplicated {kind} {name}")
    return found[0]


def manifest_checks(badging, dump):
    require(not FORBIDDEN.search(dump.encode()), "Web runtime registered in AndroidManifest.xml")
    for perm in ("INTERNET", "REQUEST_INSTALL_PACKAGES", "CAMERA", "RECORD_AUDIO"):
        require(f"uses-permission: name='android.permission.{perm}'" in badging, f"Missing {perm}")
    require("uses-feature: name='android.hardware.camera" not in badging, "Camera must be optional")
    require("uses-feature: name='android.hardware.microphone" not in badging, "Microphone must be optional")
    app = xml_tree(dump).find("application")
    require(app is not None, "Missing application")
    flag(app, "hardwareAccelerated", True)
    require(app.get("debuggable", "(type 0x12)0x0") in ("(type 0x12)0x0", "false"), "Debuggable release")
    for kind, name in (("activity", "InstallActivity"), ("receiver", "InstallReceiver")):
        flag(component(app, kind, UPDATER + name), "exported", False)
    update = component(app, "provider", UPDATER + "UpdateFileProvider")
    owners = [p for p in app.findall("provider") if PROVIDER in p.get("authorities", "").split(";")]
    require(owners == [update] and update.get("authorities") == PROVIDER, "Wrong .update-provider owner")
    flag(update, "exported", False)
    flag(update, "grantUriPermissions", True)
    paths = component(update, "meta-data", "android.support.FILE_PROVIDER_PATHS").get("resource", "")
    require(re.fullmatch(r"@0x[0-9a-fA-F]{8}", paths), "Missing update path resource")
    session = component(app, "provider", "com.inhouse.services.oauth.GoogleSessionProvider")
    require(session.get("authorities") == PACKAGE + ".inhouse-google-session", "Wrong Google session authority")
    flag(session, "exported", True)
    return paths[1:]


def update_paths(apk, resource):
    # Resource shrinking can rename res/xml/inhouse_update_paths.xml to res/xz.xml.
    values = sdk("aapt", "dump", "--values", "resources", apk)
    files = re.findall(
        rf'^\s*resource {re.escape(resource)} \S+:xml/\S+:[^\n]*\n\s*\(string\d*\) "([^"]+)"',
        values, re.M,
    )
    require(files, "Could not resolve frozen provider paths")
    for path in files:
        paths = xml_tree(sdk("aapt", "dump", "xmltree", apk, path))
        require(paths.tag == "paths" and len(paths) == 1 and paths[0].tag == "cache-path"
                and paths[0].get("path") == "updates/" and paths[0].get("name") == "updates",
                "The installer must only expose cacheDir/updates")


def elf(data, abi, name):
    """Check all LOAD segments, including native dependencies, in both ELF classes."""
    cls, machine = ABIS[abi]
    require(len(data) >= 64 and data[:6] == b"\x7fELF" + bytes([cls, 1]), f"Bad ELF header in {name}")
    require(struct.unpack_from("<HH", data, 16) == (3, machine), f"Incorrect ELF architecture in {name}")
    if cls == 2:
        offset, = struct.unpack_from("<Q", data, 32)
        stride, count = struct.unpack_from("<HH", data, 54)
        header = struct.Struct("<IIQQQQQQ")
    else:
        offset, = struct.unpack_from("<I", data, 28)
        stride, count = struct.unpack_from("<HH", data, 42)
        header = struct.Struct("<IIIIIIII")
    require(stride == header.size and offset + stride * count <= len(data), f"Truncated program headers in {name}")
    seen = False
    for i in range(count):
        fields = header.unpack_from(data, offset + i * stride)
        if fields[0] != 1:  # PT_LOAD
            continue
        seen = True
        pos, addr, _, size, mem = fields[2:7] if cls == 2 else fields[1:6]
        align = fields[-1]
        require(align >= PAGE and (align & (align - 1)) == 0 and (pos - addr) % align == 0,
                f"ELF segment not 16 KB aligned in {name}")
        require(pos + size <= len(data) and size <= mem, f"Invalid LOAD extent in {name}")
    require(seen, f"No LOAD segment in {name}")


def native_path(path):
    name = path.lower()
    require("\\" not in name and not name.startswith("/") and ".." not in name.split("/"), "Invalid ZIP path")
    require(not re.search(r"\.(?:[cm]?js|wasm|x?html?|webmanifest|css|jsbundle|hbc)(?:[./]|$)", name)
            and not name.startswith(("assets/www/", "assets/public/", "assets/inhouse-native/"))
            and not any(part in name for part in ("capacitor", "html-runtime", "html_runtime", "libwebview")),
            f"Web runtime asset in APK: {path}")
    if name.startswith("lib/") and name.endswith(".so"):
        # ABI arm64-v8a is a directory, not the V8 JavaScript library.
        require(not re.search(r"webview|chromium|cronet|hermes|jsc|v8|quickjs|geckoview",
                              name.rsplit("/", 1)[-1]), f"Web runtime library in APK: {path}")


def runtime_check(data, name):
    # The frozen installer delegates URI serving to AndroidX FileProvider.
    # getType uses this exact framework lookup-table descriptor. Allow no
    # other android.webkit reference, reflected class name or nested type.
    if name.endswith(".dex"):
        data = data.replace(b"Landroid/webkit/MimeTypeMap;\x00", b"\x00")
    hit = FORBIDDEN.search(data)
    if hit:
        raise ValueError(f"Forbidden web runtime in {name}: {hit[0].decode('ascii')}")


REQUIRED_SYMBOLS = {
    b"Lcom/local/inhousenotes/core/NativeCore;",
    b"Lcom/inhouse/services/updater/UpdateFileProvider;",
    b"Lcom/inhouse/services/updater/InstallActivity;",
    b"Lcom/inhouse/services/updater/InstallReceiver;",
    b"Lcom/inhouse/services/oauth/GoogleSessionProvider;",
    b"android.intent.action.VIEW",
    b"application/vnd.android.package-archive",
    b".update-provider",
}


def shared_library(data, abi, name):
    elf(data, abi, name)
    runtime_check(data, name)
    if name.endswith("/libihn.so"):
        for method in (b"create", b"frame", b"pointer", b"destroy"):
            require(JNI + method + b"\0" in data, f"Missing {method.decode()} in {name}")


def dex_symbols(data, name, missing):
    require(re.fullmatch(r"classes(?:[2-9]|[1-9]\d+)?\.dex", name), f"Unexpected DEX location {name}")
    require(data.startswith(b"dex\n"), f"Invalid {name}")
    runtime_check(data, name)
    return {symbol for symbol in missing if symbol not in data}


def components(build):
    """Check Gradle intermediates on a machine without signing keys or an APK."""
    intermediates = build / "intermediates"
    folder = intermediates / "dex/release/minifyReleaseWithR8"
    missing = REQUIRED_SYMBOLS
    for dex in folder.glob("classes*.dex"):
        missing = dex_symbols(dex.read_bytes(), dex.name, missing)
    require(not missing and (folder / "classes.dex").is_file(), f"Missing DEX symbols: {sorted(missing)}")
    for abi in ABIS:
        data = (build / "jniLibs" / abi / "libihn.so").read_bytes()
        shared_library(data, abi, f"lib/{abi}/libihn.so")
    resources = list((intermediates / "shrunk_resources_proto_format/release").rglob("*.ap_"))
    require(len(resources) == 1, "Expected shrunk release resources")
    with tempfile.TemporaryDirectory() as work:
        pack = Path(work) / "resources.ap_"
        sdk("aapt2", "convert", "--output-format", "binary", "-o", pack, resources[0])
        badging = sdk("aapt", "dump", "badging", pack)
        identity(badging)
        resource = manifest_checks(badging, sdk("aapt", "dump", "xmltree", pack, "AndroidManifest.xml"))
        update_paths(pack, resource)
    print("Release components passed: manifest, frozen provider, DEX and JNI for " + ", ".join(ABIS))
    print("Not checked in components mode: packaged APK, ZIP alignment, certificate, version or release catalog")


def payload(apk):
    libraries, names = set(), set()
    symbols = REQUIRED_SYMBOLS
    with ZipFile(apk) as archive:
        for entry in archive.infolist():
            name = entry.filename
            native_path(name)
            require(name not in names, f"Duplicate ZIP entry {name}")
            names.add(name)
            if name.endswith(".so"):
                parts = name.split("/")
                require(len(parts) == 3 and parts[0] == "lib" and parts[1] in ABIS, f"Wrong ABI or path: {name}")
                require(entry.compress_type == ZIP_STORED, f"Compressed native library {name}")
                shared_library(archive.read(entry), parts[1], name)
                if parts[2] == "libihn.so":
                    libraries.add(parts[1])
            elif name.lower().endswith(".dex"):
                symbols = dex_symbols(archive.read(entry), name, symbols)
            elif name.startswith("assets/") and not entry.is_dir():
                with archive.open(entry) as asset:
                    header = asset.read(256).lstrip()
                require(not header.lower().startswith((b"\0asm", b"<html", b"<!doctype html", b"dex\n")),
                        f"Disguised web or executable asset {name}")
    require("classes.dex" in names and not symbols, f"Missing DEX symbols: {sorted(symbols)}")
    require(libraries == set(ABIS), f"Missing libihn.so ABI(s): {sorted(set(ABIS) - libraries)}")
    sdk("zipalign", "-c", "-P", "16", "4", apk)


def apk_name(version):
    return f"inhouse-notes-release-v{version}.apk"


def apk_url(version):
    return f"https://github.com/{REPO}/releases/download/android-v{version}/{apk_name(version)}"


def baseline(root=ROOT):
    """Both catalogs must agree on immutable identities. Never use GitHub latest."""
    catalog = runpy.run_path(str(VENDOR / "catalog.py"))
    histories = {}
    for channel in ("A", "B"):
        meta, records = catalog["read_catalog"](root / "updates" / f"{channel}.json", channel)
        require(not records or meta["latest"] == records[max(records)], f"Stale {channel} catalog")
        histories[channel] = records
    require(histories["A"], "Empty A catalog")
    for code, record in histories["B"].items():
        require(histories["A"].get(code) == record, "B history is not mirrored in A")
    latest = histories["A"][max(histories["A"])]
    require(latest["apkUrl"] == apk_url(latest["version"]), "Unexpected previous APK origin")
    return latest, histories["A"]


def check_inputs(version, code, note, latest, history):
    require(re.fullmatch(r"\d+\.\d+\.\d+(?:-[A-Za-z0-9]+(?:[.-][A-Za-z0-9]+)*)?", version, re.ASCII)
            and len(version) <= 64, "Expected a safe Android versionName")
    require(latest["versionCode"] < code <= 2_100_000_000, "versionCode must advance globally across A and B")
    require(all(r["version"] != version for r in history.values()), "Published versionName is immutable")
    require(1 <= len(note.strip()) <= 120 and note.isprintable(), "Use a one-line changelog, 1 to 120 characters")


def check_previous(previous, latest):
    require(previous.stat().st_size == latest["apkSizeBytes"] and digest(previous) == latest["apkSha256"],
            "Previous APK does not match the catalog")
    signer = certificate(previous)
    badging = sdk("aapt", "dump", "badging", previous)
    require(identity(badging) == (latest["version"], latest["versionCode"]), "Previous APK identity mismatch")
    return signer


def check_contents(apk, version, code):
    badging = sdk("aapt", "dump", "badging", apk)
    require(identity(badging) == (version, code), "Version differs from requested versionName/versionCode")
    resource = manifest_checks(badging, sdk("aapt", "dump", "xmltree", apk, "AndroidManifest.xml"))
    update_paths(apk, resource)
    payload(apk)


def verify(apk, previous, version, code, latest):
    signer = check_previous(previous, latest)
    require(certificate(apk) == signer, "Signing certificate changed")
    check_contents(apk, version, code)
    print(f"Verified {PACKAGE} {version} ({code}), unchanged signer, 16 KB and native runtime. SHA-256 {digest(apk)}")


def stage_catalog(out, apk, version, code, note):
    """Build the web-release artifact away from Git. Only called for verified public bytes."""
    source = (ROOT / "index.html").read_text(encoding="utf-8")
    app = re.search(r"const APP_VERSION = '([^']+)'", source)
    require(app, "Missing shared APP_VERSION")
    manifest = {
        "version": version, "versionCode": code, "required": True,  # legacy clients only
        "apkSizeBytes": apk.stat().st_size, "apkSha256": digest(apk), "apkUrl": apk_url(version),
        "publishedAppVersion": app[1], "releaseNotes": note.strip(),
    }
    with tempfile.TemporaryDirectory() as work:
        staging = Path(work)
        shutil.copytree(ROOT / "updates", staging / "updates")
        runpy.run_path(str(VENDOR / "catalog.py"))["write_release"](staging, manifest, note, channel="A")
        require((ROOT / "updates/B.json").read_bytes() == (staging / "updates/B.json").read_bytes(),
                "Refusing an update to B")
        current, _ = baseline(staging)
        require(current["versionCode"] == code and current["apkSha256"] == digest(apk), "A staging failed")
        out.mkdir(parents=True, exist_ok=False)
        (out / "updates").mkdir()
        shutil.copyfile(staging / "updates/A.json", out / "updates/A.json")
        (out / "android-update.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


def self_test(previous):
    def rejects(fn, *args):
        try:
            fn(*args)
        except ValueError:
            return
        raise RuntimeError(f"Guard accepted invalid input: {fn.__name__}")

    for name in ("assets/INDEX.HTML", "assets/app.js.br", "assets/runtime.mjs", "any/ink.wasm",
                 "assets/public/file", "assets/capacitor.config.json", "../bad/name", "lib/x86_64/libv8.so"):
        rejects(native_path, name)
    native_path("assets/fonts/Roboto.ttf")
    native_path("lib/arm64-v8a/libihn.so")
    for value in (b"Landroid/webkit/WebView;", b"android.webkit.CookieManager",
                  b"Landroidx/webkit/WebSettingsCompat;", b"Lcom/getcapacitor/Bridge;", b"html-runtime"):
        rejects(runtime_check, value, "classes2.dex")
    runtime_check(b"Landroidx/browser/customtabs/CustomTabsIntent;", "classes.dex")
    mime = b"Landroid/webkit/MimeTypeMap;\x00"
    runtime_check(mime, "classes.dex")
    for value in (b"android.webkit.MimeTypeMap", b"Landroid/webkit/MimeTypeMapExtra;\x00",
                  b"Landroid/webkit/MimeTypeMap$Nested;\x00", mime + b"Landroid/webkit/WebView;\x00"):
        rejects(runtime_check, value, "classes.dex")
    rejects(runtime_check, mime, "libihn.so")
    for abi, (cls, machine) in ABIS.items():
        data = bytearray(128)
        data[:6] = b"\x7fELF" + bytes([cls, 1])
        struct.pack_into("<HH", data, 16, 3, machine)
        def segment(alignment):
            if cls == 2:
                struct.pack_into("<Q", data, 32, 64)
                struct.pack_into("<HH", data, 54, 56, 1)
                struct.pack_into("<IIQQQQQQ", data, 64, 1, 5, 0, 0, 0, 128, 128, alignment)
            else:
                struct.pack_into("<I", data, 28, 64)
                struct.pack_into("<HH", data, 42, 32, 1)
                struct.pack_into("<IIIIIIII", data, 64, 1, 0, 0, 0, 128, 128, 5, alignment)
        segment(PAGE)
        elf(data, abi, "libihn.so")
        rejects(elf, data[:-1], abi, "libihn.so")
        segment(4096)
        rejects(elf, data, abi, "libihn.so")
    latest, history = baseline()
    for version, code, note in (("9.0.0", latest["versionCode"], "Same code"),
                                (latest["version"], latest["versionCode"] + 1, "Reused name"),
                                ("../unsafe", latest["versionCode"] + 1, "Bad name"),
                                ("9.0.0", latest["versionCode"] + 1, "Injected\nnote")):
        rejects(check_inputs, version, code, note, latest, history)
    if previous:
        check_previous(previous, latest)
        badging = sdk("aapt", "dump", "badging", previous)
        dump = sdk("aapt", "dump", "xmltree", previous, "AndroidManifest.xml")
        update_paths(previous, manifest_checks(badging, dump))
        rejects(manifest_checks, badging, dump.replace(UPDATER + "UpdateFileProvider", "androidx.core.content.FileProvider"))
        rejects(manifest_checks, badging, dump.replace(PROVIDER, PACKAGE + ".fileprovider"))
        print("Verified published APK signature, catalog digest, manifest and frozen provider")
    print("Native verifier self-test passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, help="Last catalogued APK")
    binary = parser.add_mutually_exclusive_group()
    binary.add_argument("--self-test", action="store_true")
    binary.add_argument("--components", type=Path, help="Local Gradle app/build directory, no packaging or signing")
    binary.add_argument("--unsigned", type=Path, help="Screen a release before exposing the signing key")
    binary.add_argument("--apk", type=Path, help="Candidate signed APK")
    parser.add_argument("--version-name", default=os.environ.get("VERSION_NAME"))
    parser.add_argument("--version-code", default=os.environ.get("VERSION_CODE"))
    parser.add_argument("--changelog", default=os.environ.get("CHANGELOG"))
    parser.add_argument("--github-output", type=Path, help="Write validated build inputs to this output file")
    parser.add_argument("--public-copy", type=Path, help="Downloaded immutable public APK")
    parser.add_argument("--catalog-dir", type=Path, help="New artifact directory for verified public bytes")
    args = parser.parse_args()
    if args.self_test or args.components:
        require(not (args.catalog_dir or args.public_copy or args.github_output), "Local checks cannot publish metadata")
        if args.components:
            components(args.components)
        else:
            self_test(args.previous)
        return
    version = args.version_name or ""
    require(re.fullmatch(r"[1-9][0-9]{0,9}", args.version_code or ""), "Expected a positive decimal versionCode")
    code = int(args.version_code)
    note = args.changelog or ""
    latest, history = baseline()
    check_inputs(version, code, note, latest, history)
    if args.unsigned:
        require(not (args.catalog_dir or args.public_copy or args.github_output), "Unsigned input cannot stage metadata")
        check_contents(args.unsigned, version, code)
        print("Unsigned release passed the native content checks")
        return
    if args.github_output:
        with args.github_output.open("a", encoding="utf-8") as out:
            print(f"previous_tag=android-v{latest['version']}", file=out)
            print(f"previous_file={apk_name(latest['version'])}", file=out)
            print(f"tag=android-v{version}", file=out)
            print(f"file={apk_name(version)}", file=out)
            print(f"url={apk_url(version)}", file=out)
    require(args.apk or args.github_output, "Expected --apk or --github-output")
    require(bool(args.public_copy) == bool(args.catalog_dir), "Catalog staging requires a downloaded public copy")
    if args.apk:
        require(args.previous, "Missing --previous APK")
        require(args.apk.name == apk_name(version), "Wrong release asset filename")
        verify(args.apk, args.previous, version, code, latest)
        if args.public_copy:
            require(args.public_copy.resolve() != args.apk.resolve(), "Use a separate public download")
            require(args.public_copy.name == args.apk.name and digest(args.public_copy) == digest(args.apk),
                    "Public APK differs from the signed candidate")
            stage_catalog(args.catalog_dir, args.public_copy, version, code, note)
    else:
        require(not args.public_copy, "Cannot stage unverified bytes")
        print(f"Validated Android {version} ({code}) against {latest['version']} ({latest['versionCode']})")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, BadZipFile, subprocess.CalledProcessError) as error:
        sys.exit(f"Native APK verification failed: {error}")
