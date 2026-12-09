#!/usr/bin/env python3
"""Describe the machine and the tools a benchmark run uses, as JSON.

    python3 scripts/machine_info.py                 # print
    python3 scripts/machine_info.py --out FILE      # and write to FILE
    python3 scripts/machine_info.py --check pir e2e # also report what those parts are missing

scripts/run_all.sh calls it before a run and stores the result in results/machine-info.json, so
every set of numbers comes with the hardware and versions it was measured on. --check exits 1 if
a required tool is missing; a version that differs from the pinned one is a warning.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The versions the stored results were produced with; see README, "Environment".
PINNED = {"nargo": "1.0.0-beta.5", "wasm-pack": "0.15.0"}
MIN_NODE = 22

# Peak resident memory of the full-protocol benchmark at height 28 on the c8i.96xlarge was
# 326 GB (results/server/c8i-96x-full-protocol/README.md); the paper's machine had 512 GB.
# The databases grow with 2^h, so smaller heights are scaled from that measurement: an
# estimate, used only to warn.
PEAK_GB_AT_28 = 326


def estimated_gb(height: int) -> int:
    return max(4, round(PEAK_GB_AT_28 / 2 ** (28 - height) * 1.25))


def run(*cmd: str) -> str | None:
    try:
        out = subprocess.run(cmd, capture_output=True, text=True, timeout=20)
    except (OSError, subprocess.TimeoutExpired):
        return None
    text = (out.stdout or out.stderr).strip()
    return text.splitlines()[0] if out.returncode == 0 and text else None


def version(text: str | None) -> str | None:
    m = re.search(r"\d+\.\d+(?:\.\d+)?(?:-[A-Za-z0-9.]+)?", text or "")
    return m.group(0) if m else None


def find_chrome() -> str | None:
    candidates = [
        os.environ.get("CHROME_PATH"),
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser",
    ]
    return next((c for c in candidates if c and Path(c).exists()), None)


def cpu() -> dict:
    info = {"model": None, "cores": os.cpu_count(), "avx512": False, "flags": []}
    if sys.platform == "darwin":
        info["model"] = run("sysctl", "-n", "machdep.cpu.brand_string")
        features = (run("sysctl", "-n", "machdep.cpu.leaf7_features") or "").lower().split()
    else:
        features = []
        try:
            for line in Path("/proc/cpuinfo").read_text().splitlines():
                if line.startswith("model name") and not info["model"]:
                    info["model"] = line.split(":", 1)[1].strip()
                if line.startswith("flags") and not features:
                    features = line.split(":", 1)[1].split()
        except OSError:
            pass
        if not info["model"]:  # arm64 Linux has no "model name" line
            info["model"] = platform.machine() or None
    info["flags"] = sorted(f for f in features if f.startswith(("avx2", "avx512")))
    info["avx512"] = any(f.startswith("avx512f") for f in features)
    return info


def memory_gb() -> int | None:
    try:
        if sys.platform == "darwin":
            return round(int(run("sysctl", "-n", "hw.memsize")) / 2**30)
        return round(os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 2**30)
    except (TypeError, ValueError, OSError):
        return None


def collect() -> dict:
    chrome = find_chrome()
    return {
        "date": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "commit": run("git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"),
        "vega": run("git", "-C", str(ROOT / "vega"), "rev-parse", "--short", "HEAD"),
        "os": f"{platform.system()} {platform.release()}",
        "arch": platform.machine(),
        "cpu": cpu(),
        "memoryGB": memory_gb(),
        "tools": {
            "rustc": version(run("rustc", "--version")),
            "cargo": version(run("cargo", "--version")),
            "node": version(run("node", "--version")),
            "wasm-pack": version(run("wasm-pack", "--version")),
            "nargo": version(run("nargo", "--version")),
            "python": platform.python_version(),
            "chrome": run(chrome, "--version") if chrome else None,
            "latexmk": version(run("latexmk", "--version")),
        },
    }


NEEDS = {
    "pir": ["cargo"], "database": ["cargo"], "zcash": ["cargo"], "vega": ["cargo"], "test": ["cargo", "node"],
    "e2e": ["cargo", "node", "wasm-pack", "chrome"], "tables": [], "check": [], "figures": ["latexmk"],
}


def check(info: dict, parts: list[str], heights: list[int], fresh_tables: bool) -> tuple[list[str], list[str]]:
    errors, warnings = [], []
    tools = info["tools"]
    needed = {tool for part in parts for tool in NEEDS.get(part, [])}
    if "tables" in parts and fresh_tables:
        needed |= {"nargo", "node"}  # the Noir proof benchmark runs with the PIR tables
    for tool in sorted(needed):
        if not tools.get(tool):
            errors.append(f"'{tool}' not found" + (" (set CHROME_PATH)" if tool == "chrome" else ""))
    for tool, pinned in PINNED.items():
        if tool in needed and tools.get(tool) and tools[tool] != pinned:
            warnings.append(f"{tool} is {tools[tool]}; the stored results used {pinned}")
    node = tools.get("node")
    if "node" in needed and node and int(node.split(".")[0]) < MIN_NODE:
        errors.append(f"node is {node}; {MIN_NODE} or later is needed")
    if ("linuxkit" in info["os"] and info["arch"] in ("aarch64", "arm64") and not os.environ.get("RAYON_NUM_THREADS")
            and {"pir", "database", "zcash", "vega"} & set(parts)):
        warnings.append("Docker Desktop on Apple silicon presents performance and efficiency cores alike: pass --threads with the "
                        "number of performance cores (sysctl -n hw.perflevel0.physicalcpu on the host), or the timings are 2-4x slower")
    if {"pir", "database", "zcash"} & set(parts):
        if not info["cpu"]["avx512"]:
            warnings.append("no AVX512: the PIR benchmarks run, but their timings are not comparable with the paper's (c8i.96xlarge)")
        top = max(heights) if heights else 28
        need, have = estimated_gb(top), info["memoryGB"]
        if have is not None and have < need:
            warnings.append(f"{have} GB of memory; height {top} is estimated to need about {need} GB (pass --heights to run smaller trees)")
    return errors, warnings


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--out", type=Path)
    p.add_argument("--check", nargs="*", metavar="PART", help="parts of run_all.sh that are about to run")
    p.add_argument("--heights", type=int, nargs="*", default=[])
    p.add_argument("--fresh-tables", action="store_true", help="the tables part will run the Noir proof benchmark")
    a = p.parse_args()
    info = collect()
    if a.out:
        a.out.parent.mkdir(parents=True, exist_ok=True)
        a.out.write_text(json.dumps(info, indent=2) + "\n")
    if a.check is None:
        print(json.dumps(info, indent=2))
        return 0
    c, t = info["cpu"], info["tools"]
    print(f"machine: {c['model']}, {c['cores']} cores, {info['memoryGB']} GB, {info['os']} {info['arch']}, AVX512 {'yes' if c['avx512'] else 'no'}")
    print("tools:   " + ", ".join(f"{k} {v or 'missing'}" for k, v in t.items()))
    errors, warnings = check(info, a.check, a.heights, a.fresh_tables)
    for w in warnings:
        print(f"warning: {w}")
    for e in errors:
        print(f"error:   {e}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
