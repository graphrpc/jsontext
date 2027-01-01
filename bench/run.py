#!/usr/bin/env python3
"""Run interleaved benchmarks across both builds, keeping every sample."""

import argparse
import hashlib
import json
import os
import platform
import random
import re
import statistics
import subprocess
import sys
import time

NINE_SHAPES = [
    "answer",
    "reading",
    "update",
    "layers",
    "forty-fields",
    "events",
    "request",
    "all-levels",
    "stations",
]

GROWING_READINGS = [
    "reading-73",
    "reading-110",
    "reading-150",
    "reading-200",
    "reading-300-sp",
    "reading-500",
    "reading-1k",
    "reading-2.6k",
    "reading-21k",
    "reading-66k",
]

ALL_MAIN_SHAPES = NINE_SHAPES + GROWING_READINGS
TAPE_SHAPES = ["request", "tape-vars-2k", "tape-list-100k"]


def build_groups():
    """Return list of (group_name, shape, [(row, who), ...]) to interleave in each round."""
    groups = []

    # 1. all-texts (+ all-by-table for jsontext where schema has fixed struct names)
    for shape in ALL_MAIN_SHAPES:
        contenders = [
            ("all-texts", "jsontext"),
            ("all-texts", "serde_json"),
            ("all-texts", "sonic-rs"),
            ("all-texts", "simd-json-copy"),
            ("all-texts", "simd-json-nocopy"),
        ]
        if shape != "all-levels":
            contenders.insert(1, ("all-by-table", "jsontext"))
        groups.append(("all-texts", shape, contenders))

    # 2. all-numbers (every shape with quoted numbers — all except `answer`)
    for shape in ALL_MAIN_SHAPES:
        if shape == "answer":
            continue
        groups.append((
            "all-numbers",
            shape,
            [
                ("all-numbers", "jsontext"),
                ("all-numbers", "serde_json"),
                ("all-numbers", "sonic-rs"),
                ("all-numbers", "simd-json-copy"),
                ("all-numbers", "simd-json-nocopy"),
            ],
        ))

    # 3. few (+ few-100 on all-levels; reading-73 has only 1 field in `now`)
    for shape in ALL_MAIN_SHAPES:
        if shape == "reading-73":
            continue
        contenders = [
            ("few", "jsontext"),
            ("few", "serde_json"),
            ("few", "sonic-rs"),
            ("few", "simd-json-copy"),
            ("few", "simd-json-nocopy"),
        ]
        if shape == "all-levels":
            contenders.insert(1, ("few-100", "jsontext"))
        groups.append(("few", shape, contenders))

    # 4. pass & check (serde_json, sonic-rs, and simd-json run once per round alongside both)
    for shape in ALL_MAIN_SHAPES:
        groups.append((
            "skip-check",
            shape,
            [
                ("pass", "jsontext"),
                ("check", "jsontext"),
                ("check", "serde_json"),
                ("check", "sonic-rs"),
                ("check", "simd-json-copy"),
                ("check", "simd-json-nocopy"),
            ],
        ))

    # 5. tape
    for shape in TAPE_SHAPES:
        groups.append((
            "tape",
            shape,
            [
                ("tape", "jsontext"),
                ("tape", "simd-json-copy"),
                ("tape", "simd-json-nocopy"),
            ],
        ))

    # The broader malformed corpus is measured by ci/costs.
    for mode in ("all", "pass", "find", "each", "field", "early"):
        for kind in ("ordinary", "hostile"):
            groups.append((f"hostile-{mode}", f"hostile-{mode}-{kind}",
                           [(f"hostile-{mode}", "jsontext")]))

    return groups


def _cmd_out(cmd):
    try:
        return subprocess.check_output(cmd, stderr=subprocess.DEVNULL, text=True).strip()
    except Exception:
        return ""


def collect_machine_info(build_label: str, slot: str):
    info = {
        "build": build_label,
        "slot": slot,
        "arch": platform.machine(),
        "kernel": platform.release(),
        "rustc": _cmd_out(["rustc", "--version"]),
        "git_sha": _cmd_out(["git", "rev-parse", "--short", "HEAD"]),
        "cpu_model": "unknown",
        "vendor": "",
        "cpus": os.cpu_count() or 0,
        "l1d_cache": "",
        "l2_cache": "",
        "l3_cache": "",
        "l2_per_core": "",
        "vector_features": [],
        "raw_flags": "",
    }

    lscpu = _cmd_out(["lscpu"])
    for line in lscpu.splitlines():
        if ":" not in line:
            continue
        k, v = (part.strip() for part in line.split(":", 1))
        if k == "Model name" and v:
            info["cpu_model"] = v
        elif k == "Vendor ID":
            info["vendor"] = v
        elif k == "L1d cache":
            info["l1d_cache"] = v
        elif k == "L2 cache":
            info["l2_cache"] = v
        elif k == "L3 cache":
            info["l3_cache"] = v
        elif k in ("Flags", "Features") and v:
            info["raw_flags"] = v

    if os.path.exists("/proc/cpuinfo"):
        try:
            with open("/proc/cpuinfo", "r", encoding="utf-8", errors="replace") as f:
                txt = f.read()
            if info["cpu_model"] == "unknown":
                m = re.search(r"^model name\s*:\s*(.+)$", txt, re.M)
                if m:
                    info["cpu_model"] = m.group(1).strip()
            if not info["raw_flags"]:
                m = re.search(r"^(?:flags|Features)\s*:\s*(.+)$", txt, re.M)
                if m:
                    info["raw_flags"] = m.group(1).strip()
        except OSError:
            pass

    # Check per-core L2 size from sysfs on Linux.
    cache_root = "/sys/devices/system/cpu/cpu0/cache"
    if os.path.isdir(cache_root):
        for entry in sorted(os.listdir(cache_root)):
            idx_dir = os.path.join(cache_root, entry)
            try:
                lvl = open(os.path.join(idx_dir, "level")).read().strip()
                ctype = open(os.path.join(idx_dir, "type")).read().strip()
                size = open(os.path.join(idx_dir, "size")).read().strip()
                if lvl == "2":
                    info["l2_per_core"] = f"{size} ({ctype})"
            except OSError:
                pass

    flags_set = set(info["raw_flags"].split())
    interesting = [
        "sse2", "sse4_2", "avx", "avx2", "bmi1", "bmi2", "popcnt", "pclmulqdq",
        "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl",
        "avx512vbmi", "avx512_vbmi2", "avx512vbmi2",
        "avx512_bitalg", "avx512bitalg",
        "avx512_vpopcntdq", "avx512vpopcntdq",
        "avx512_vnni", "avx512vnni",
        "gfni", "vpclmulqdq",
        "asimd", "neon", "pmull", "sve", "sve2", "crc32", "dotprod",
    ]
    info["vector_features"] = [f for f in interesting if f in flags_set]
    return info


def parse_bench_line(line: str) -> dict:
    out = {}
    for tok in line.strip().split():
        if "=" in tok:
            k, v = tok.split("=", 1)
            if k in ("ns_per_msg", "bytes_per_msg"):
                out[k] = float(v)
            else:
                out[k] = int(v)
    if "ns_per_msg" not in out or "bytes_per_msg" not in out:
        raise RuntimeError(f"unexpected bench output: {line!r}")
    return out


def quantiles(xs: list[float]) -> tuple[float, float, float]:
    s = sorted(xs)
    n = len(s)
    med = statistics.median(s)
    mid = n // 2
    q1 = statistics.median(s[:mid]) if mid > 0 else s[0]
    q3 = statistics.median(s[mid + (n % 2):]) if mid > 0 else s[-1]
    return q1, med, q3


def main():
    ap = argparse.ArgumentParser(description="Run interleaved jsontext comparisons.")
    ap.add_argument("--bin-default", default="")
    ap.add_argument("--bin-native", default="")
    ap.add_argument("--data", default="")
    ap.add_argument("--out-dir", default="")
    ap.add_argument("--slot", default="1")
    ap.add_argument("--runs", type=int, default=40)
    ap.add_argument("--warmup-ms", type=int, default=15)
    ap.add_argument("--measure-ms", type=int, default=30)
    ap.add_argument("--seed", type=int, default=101)
    ap.add_argument("--check-log-default", default="")
    ap.add_argument("--check-log-native", default="")
    ap.add_argument("--only-check-plan", action="store_true")
    args = ap.parse_args()

    groups = build_groups()
    total_cells = sum(len(contenders) for _, _, contenders in groups)
    hostile_cells = sum(len(contenders) for g, _, contenders in groups if g.startswith("hostile-"))
    if args.only_check_plan:
        print(f"groups={len(groups)} cells_per_build={total_cells} "
              f"main_cells={total_cells - hostile_cells} hostile_cells={hostile_cells} "
              f"runs={args.runs} total_starts={2 * total_cells * args.runs}")
        return
    if not all((args.bin_default, args.bin_native, args.data, args.out_dir,
                args.check_log_default, args.check_log_native)):
        ap.error("both binaries, --data, --out-dir, and both check logs are required")
    if args.runs < 40 or args.warmup_ms < 15 or args.measure_ms < 30:
        ap.error("at least 40 starts, 15 ms warmup, and 30 ms measurement are required")

    probes = {}
    for build, check_path in (("default", args.check_log_default),
                              ("native", args.check_log_native)):
        with open(check_path, encoding="utf-8") as file:
            check = file.read()
        if "check: OK" not in check:
            raise RuntimeError(f"{build}: verification did not complete")
        probes[build] = [line for line in check.splitlines() if line.startswith("probe:")]
        if len(probes[build]) != 5:
            raise RuntimeError(f"{build}: missing IgnoredAny probes")

    start_time = time.monotonic()
    machines = {build: collect_machine_info(build, args.slot) for build in ("default", "native")}
    print(f"CPU: {machines['default']['cpu_model']} ({machines['default']['arch']}) | "
          f"L2: {machines['default']['l2_per_core']} | "
          f"features: {' '.join(machines['default']['vector_features'])}", flush=True)
    # Python's hash() is deliberately randomized between processes.
    seed_bytes = f"{args.seed}:{args.slot}".encode("utf-8")
    rng = random.Random(int.from_bytes(hashlib.sha256(seed_bytes).digest()[:8], "big"))
    binaries = {"default": args.bin_default, "native": args.bin_native}
    cells = {build: {} for build in binaries}
    starts = {build: [] for build in binaries}
    start_index = 0
    os.makedirs(args.out_dir, exist_ok=True)

    def write_results():
        for build in binaries:
            payload = {
                "kind": "timing",
                "elapsed_s": round(time.monotonic() - start_time, 2),
                "runs_per_cell": args.runs,
                "warmup_ms": args.warmup_ms,
                "measure_ms": args.measure_ms,
                "machine": machines[build],
                "check_probes": probes[build],
                "cells": cells[build],
                "starts": starts[build],
            }
            name = f"timing-{machines[build]['arch']}-{args.slot}-{build}.json"
            path = os.path.join(args.out_dir, name)
            temporary = path + ".tmp"
            with open(temporary, "w", encoding="utf-8") as file:
                json.dump(payload, file, indent=2)
                file.write("\n")
            os.replace(temporary, path)

    for done, (group_name, shape, contenders) in enumerate(groups, 1):
        samples = {(build, row, who): [] for build in binaries for row, who in contenders}
        byte_sizes = {}
        for round_index in range(args.runs):
            order = [(build, row, who) for build in binaries for row, who in contenders]
            rng.shuffle(order)
            # Identical permutations for every contender in a round.
            run_seed = rng.getrandbits(63) or 1
            for build, row, who in order:
                cmd = [
                    binaries[build], "--row", row, "--shape", shape, "--who", who,
                    "--data", args.data, "--warmup-ms", str(args.warmup_ms),
                    "--measure-ms", str(args.measure_ms), "--seed", str(run_seed),
                ]
                proc = subprocess.run(cmd, capture_output=True, text=True, check=True)
                result = parse_bench_line(proc.stdout.strip().splitlines()[-1])
                if result.get("total_msgs", 0) <= 0 or result.get("elapsed_ns", 0) < args.measure_ms * 1_000_000:
                    raise RuntimeError(f"short or empty sample: {build}/{row}/{shape}/{who}")
                if result["ns_per_msg"] <= 0:
                    raise RuntimeError(f"invalid time: {build}/{row}/{shape}/{who}")
                key = (build, row, who)
                if key in byte_sizes and byte_sizes[key] != result["bytes_per_msg"]:
                    raise RuntimeError(f"message size changed: {build}/{row}/{shape}/{who}")
                byte_sizes[key] = result["bytes_per_msg"]
                samples[key].append(result)
                starts[build].append({
                    "index": start_index, "round": round_index, "seed": run_seed,
                    "row": row, "shape": shape, "who": who,
                    **result,
                })
                start_index += 1

        if len(set(byte_sizes.values())) != 1:
            raise RuntimeError(f"contenders received different input sizes for {shape}")
        for (build, row, who), values in samples.items():
            xs = [value["ns_per_msg"] for value in values]
            q1, median, q3 = quantiles(xs)
            b = byte_sizes[(build, row, who)]
            cells[build][f"{row}|{shape}|{who}"] = {
                "group": group_name, "row": row, "shape": shape, "who": who,
                "bytes_per_msg": b, "runs": len(xs), "median_ns": median,
                "q1_ns": q1, "q3_ns": q3, "min_ns": min(xs), "max_ns": max(xs),
                "gb_per_s": b / median, "samples_ns": xs,
                "sums": [value["sum"] for value in values],
            }
        write_results()
        if done % 10 == 0 or done == len(groups):
            print(f"{done}/{len(groups)} groups, {time.monotonic() - start_time:.1f}s", flush=True)

    print(f"Saved {total_cells} cells per build in {args.out_dir}", flush=True)


if __name__ == "__main__":
    main()
