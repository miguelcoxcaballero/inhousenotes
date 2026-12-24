#!/usr/bin/env python3
"""Compare live allocation sites at the two Home checkpoints. Host diagnostics only."""
import argparse
import bisect
from collections import Counter
import ctypes.util
import json
import math
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "native/stress/Cargo.toml"


def run(*args, **opts):
    return subprocess.check_output(args, cwd=ROOT, text=True, **opts)


def symbol_table(executable):
    symbols = []
    for line in run("nm", "-nC", executable).splitlines():
        if re.match(r"[0-9a-f]+ [tT] ", line):
            address, _, label = line.split(" ", 2)
            symbols.append((int(address, 16), re.sub(r"::h[0-9a-f]{16}$", "", label)))
    if not symbols:
        raise RuntimeError("The stress executable has no symbols")
    return sorted(symbols)


def read_profile(path, executable, symbols):
    lines = path.read_text().splitlines()
    if not lines[0].startswith("heap_v2/"):
        raise ValueError("unrecognized jemalloc profile")
    rate = int(lines[0].split("/")[1])
    # Linux PIE, with the offset-zero mapping at the ELF load base.
    mapping = next(line for line in lines if line.endswith(str(executable))
                   and " 00000000 " in line)
    base = int(mapping.split("-", 1)[0], 16)

    def first_owner(pcs):
        for pc in pcs:
            offset = int(pc, 16) - base - 1
            if symbols[0][0] <= offset < symbols[-1][0]:
                idx = bisect.bisect_right(symbols, (offset, "\uffff")) - 1
                label = symbols[idx][1]
                if label.startswith("ihn_"):
                    return label
        return "(other)"

    estimates = Counter()
    for i, stack in enumerate(lines):
        if not stack.startswith("@ "):
            continue
        row = lines[i + 1].split()
        if row[0] != "t*:":
            raise ValueError("expected combined sample count")
        count, size = int(row[1].rstrip(":")), int(row[2])
        if count and size:
            # heap_v2 stores sampled objects. Correct by their probability
            # of selection assuming the mean object size at this site.
            weight = -math.expm1(-size / count / rate)
            estimates[first_owner(stack.split()[1:])] += size / weight
    if not estimates or not any(k.startswith("ihn_") for k in estimates):
        raise RuntimeError("no application allocation samples")
    return estimates


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cycles", type=int, nargs="?", default=100)
    opts = parser.parse_args()
    if not 1 <= opts.cycles <= 1000:
        parser.error("choose between 1 and 1000 cycles")
    lib = ctypes.util.find_library("jemalloc")
    if not lib:
        parser.error("libjemalloc with profiling support is required")
    run("cargo", "build", "--release", "--locked", "--manifest-path", MANIFEST)
    meta = json.loads(run("cargo", "metadata", "--locked", "--manifest-path", MANIFEST,
                          "--format-version", "1", "--no-deps"))
    executable = (Path(meta["target_directory"]) / "release/ihn-stress").resolve()
    symbols = symbol_table(executable)
    with tempfile.TemporaryDirectory(prefix="ihn-heap-") as tmp:
        env = dict(os.environ, LD_PRELOAD=lib, IHN_STRESS_PROFILE=tmp,
                   MALLOC_CONF="prof:true,prof_active:true,lg_prof_sample:14,prof_accum:false")
        run(executable, "cycles-settled", str(opts.cycles), env=env)
        initial, final = [
            read_profile(Path(tmp) / (label + ".heap"), executable, symbols)
            for label in ["first", "last"]
        ]
    delta = final.copy()
    delta.subtract(initial)
    print(json.dumps({
        "scope": "Sampled live allocations with jemalloc, first application frame per stack. Diagnostic only.",
        "commit": run("git", "rev-parse", "HEAD").strip(),
        "dirty": bool(run("git", "status", "--porcelain", "--", "native", "rust").strip()),
        "cycles": opts.cycles,
        "estimatedInitialKiB": round(initial.total() / 1024),
        "estimatedFinalKiB": round(final.total() / 1024),
        "estimatedGrowthKiB": {k: round(v / 1024) for k, v in delta.most_common(10) if v > 0},
    }, indent=2))


if __name__ == "__main__":
    main()
