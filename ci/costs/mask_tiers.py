#!/usr/bin/env python3
"""Prepare and compare paired mask and byte readers on the same runner."""

import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import re
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import time

import check as costs


POLICY_ON = """const POLICY: [[bool; 5]; 6] = [
  [false, false, false, false, false],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
];"""
POLICY_OFF = """const POLICY: [[bool; 5]; 6] = [
  [false, false, false, false, false],
  [false, false, false, false, false],
  [false, false, false, false, false],
  [false, false, false, false, false],
  [false, false, false, false, false],
  [false, false, false, false, false],
];"""
TEXT_CUTOFF_PATTERN = re.compile(r"^const TEXT_CUTOFF: \[usize; 7\] = \[(\d+(?:, \d+){6})\];$", re.M)
MASK_PROBE = r"""

pub(crate) fn __mask_tier_probe() -> (&'static str, [bool; 5]) {
  let tier = Tier::current();
  let name = match tier.kind() {
    TierKind::Scalar => "Scalar",
    TierKind::Sse2 => "Sse2",
    TierKind::Avx2 => "Avx2",
    TierKind::Avx512 => "Avx512",
    TierKind::Neon => "Neon",
    TierKind::Simd128 => "Simd128",
    _ => "Unknown",
  };
  (name, [enabled(tier, Operation::Pass), enabled(tier, Operation::Leave),
    enabled(tier, Operation::Finish), enabled(tier, Operation::Find),
    enabled(tier, Operation::Text)])
}
"""
LIB_PROBE = """
/// Reports the selected tier and policy for measurement.
#[doc(hidden)]
pub fn __mask_tier_probe() -> (&'static str, [bool; 5]) {
  masks::__mask_tier_probe()
}
"""
COST_PROBE = """fn main() {
  let (tier, policy) = jsontext::__mask_tier_probe();
  eprintln!("mask-tier-probe: {}", json!({"tier": tier, "policy": policy}));
"""
SHAPES = [
    "answer", "reading", "update", "layers", "forty-fields", "events", "request",
    "all-levels", "stations", "reading-73", "reading-110", "reading-150",
    "reading-200", "reading-300-sp", "reading-500", "reading-1k", "reading-2.6k",
    "reading-21k", "reading-66k", "tape-vars-2k", "tape-list-100k",
]
SIZES = [73, 110, 150, 200, 300, 500, 1024, 2662, 21504, 67584]
CUTOFF_SIZES = [65, 73, 96, 100, 128, 150, 200, 300]
CUTOFFS = (64, 96, 128, 192)
STARTS = 40
PAIR_FIELDS = ("index", "class", "piece", "reader", "length", "valid", "error", "at", "depth", "digest")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def command(args, **kwargs):
    return subprocess.run([str(a) for a in args], check=True, text=True, **kwargs)


def cutoff_source(original, cutoff):
    matches = list(TEXT_CUTOFF_PATTERN.finditer(original))
    require(cutoff in CUTOFFS and original.count("const TEXT_CUTOFF:") == 1 and len(matches) == 1,
            "text cutoff anchor changed or is ambiguous")
    match = matches[0]
    require(all(int(value) in (0, *CUTOFFS) for value in match.group(1).split(", ")),
            "text cutoff contains an unsupported value")
    replacement = f"const TEXT_CUTOFF: [usize; 7] = [{', '.join([str(cutoff)] * 7)}];"
    start, end = match.span()
    changed = original[:start] + replacement + original[end:]
    require(changed.count(replacement) == 1 and
            changed[:start] + match.group(0) + changed[start + len(replacement):] == original,
            "cutoff replacement changed other text")
    return changed


def source_variants(original):
    require(original.count(POLICY_ON) == 1 and POLICY_OFF not in original,
            "policy anchor changed or is ambiguous")
    mask = cutoff_source(original, 64)
    byte = mask.replace(POLICY_ON, POLICY_OFF)
    require(byte.count(POLICY_OFF) == 1 and byte.replace(POLICY_OFF, POLICY_ON) == mask,
            "policy replacement changed other text")
    return {"mask": mask, "byte": byte, **{f"cutoff{cutoff}": cutoff_source(original, cutoff)
                                            for cutoff in CUTOFFS}}


def prepare(head, scratch, output):
    actual = command(["git", "rev-parse", "HEAD"], capture_output=True).stdout.strip()
    require(actual == head, f"checkout {actual} differs from requested commit {head}")
    require(not scratch.exists(), f"scratch path already exists: {scratch}")
    scratch.mkdir(parents=True)
    output.mkdir(parents=True, exist_ok=True)
    archive = output / "head.tar"
    command(["git", "archive", "--format=tar", f"--output={archive}", head])
    names = ("mask", "byte", *(f"cutoff{cutoff}" for cutoff in CUTOFFS))
    for name in names:
        destination = scratch / name
        destination.mkdir()
        command(["tar", "-xf", archive, "-C", destination])
    mask = scratch / "mask"
    mask_file = mask / "src/masks.rs"
    byte_file = scratch / "byte" / "src/masks.rs"
    original = mask_file.read_text()
    require(all(original == (scratch / name / "src/masks.rs").read_text() for name in names),
            "archive copies differ")
    sources = source_variants(original)
    for name in names:
        root = scratch / name
        (root / "src/masks.rs").write_text(sources[name] + MASK_PROBE)
        lib = root / "src/lib.rs"
        source = lib.read_text()
        require("__mask_tier_probe" not in source, "library probe already exists")
        lib.write_text(source + LIB_PROBE)
        main = root / "ci/costs/src/main.rs"
        source = main.read_text()
        require(source.count("fn main() {\n") == 1, "cost probe anchor changed or is ambiguous")
        main.write_text(source.replace("fn main() {\n", COST_PROBE))
    paths = sorted(p.relative_to(mask) for p in mask.rglob("*") if p.is_file())
    for name in names:
        root = scratch / name
        require(paths == sorted(p.relative_to(root) for p in root.rglob("*") if p.is_file()),
                f"archive file sets differ: {name}")
        for path in paths:
            if path.as_posix() == "src/masks.rs":
                require((root / path).read_text() == sources[name] + MASK_PROBE,
                        f"mask file differs beyond its verified replacement: {name}")
            else:
                require((root / path).read_bytes() == (mask / path).read_bytes(),
                        f"unexpected archive difference: {name}/{path}")
    put(output / "source-proof.json", {"head": head, "archive_sha256": sha(archive),
        "archived_mask_source_sha256": hashlib.sha256(original.encode()).hexdigest(),
        "archived_text_cutoffs": [int(value) for value in TEXT_CUTOFF_PATTERN.search(original).group(1).split(", ")],
        "mask_and_byte_text_cutoffs": [64] * 7,
        "mask_source_sha256": sha(mask_file), "byte_source_sha256": sha(byte_file),
        "cutoff_source_sha256": {str(cutoff): sha(scratch / f"cutoff{cutoff}" / "src/masks.rs")
                                  for cutoff in CUTOFFS},
        "files_compared": len(paths), "only_difference": "src/masks.rs POLICY",
        "cutoff_differences": "src/masks.rs TEXT_CUTOFF; each replacement reverses to the archive"})


def probe(binary, expected, masked):
    data = json.loads(command([binary, "probe"], capture_output=True).stdout)
    require(data == {"tier": expected, "policy": [masked] * 5}, f"wrong tier or policy: {binary}: {data}")
    return data


def make_text_inputs(data, sizes=SIZES):
    data.mkdir(parents=True, exist_ok=True)
    for size in sizes:
        for escaped in (False, True):
            lines = []
            for variant in range(16 if size > 16384 else 64):
                if escaped:
                    count = max(1, (size - 2) // 6 - variant % 5)
                    payload = "\\u0061" * count + "a" * (size - 2 - count * 6)
                else:
                    payload = chr(ord("a") + variant % 26) * (size - 2)
                lines.append('"' + payload + '"')
            name = f"text-{'escaped' if escaped else 'plain'}-{size}.jsonl"
            (data / name).write_text("\n".join(lines) + "\n")


def cells(data):
    result = [(row, shape, data / f"{shape}.jsonl")
              for shape in SHAPES for row in ("pass", "leave", "finish", "find")]
    result += [(f"text-{kind}", f"text-{kind}-{size}", data / f"text-{kind}-{size}.jsonl")
               for size in SIZES for kind in ("plain", "escaped")]
    for _, _, path in result:
        require(path.is_file(), f"input missing: {path}")
    return result


def quantiles(samples):
    require(len(samples) == 40 and all(x > 0 for x in samples), "missing timing samples")
    q1, _, q3 = statistics.quantiles(samples, n=4, method="inclusive")
    return {"q1": q1, "median": statistics.median(samples), "q3": q3,
            "min": min(samples), "max": max(samples)}


def metadata(tier, flags, head):
    info = Path("/proc/cpuinfo").read_text() if Path("/proc/cpuinfo").exists() else ""
    def optional_output(args):
        try:
            result = subprocess.run(args, capture_output=True, text=True, check=False)
            return result.stdout.strip() if result.returncode == 0 else ""
        except OSError:
            return ""
    lscpu = optional_output(["lscpu"])
    mac_cpu = optional_output(["sysctl", "-n", "machdep.cpu.brand_string"]) if platform.system() == "Darwin" else ""
    cpu = next((line.split(":", 1)[1].strip() for line in info.splitlines()
                if line.startswith(("model name", "Hardware")) and ":" in line),
               next((line.split(":", 1)[1].strip() for line in lscpu.splitlines()
                     if line.startswith("Model name:") and ":" in line), mac_cpu or platform.processor()))
    return {"head": head, "tier": tier, "flags": flags, "cpu": cpu, "arch": platform.machine(),
            "kernel": platform.release(), "rustc": command(["rustc", "-Vv"], capture_output=True).stdout,
            "lscpu": lscpu,
            "started_utc": datetime.now(timezone.utc).isoformat(), "starts_per_policy": 40,
            "warmup_ms": 15, "timed_ms": 30}


def cutoff_orders(rng, names):
    require(STARTS % len(names) == 0, "unbalanced start count")
    orders = []
    for _ in range(STARTS // len(names)):
        block = list(names)
        rng.shuffle(block)
        orders.extend(block[offset:] + block[:offset] for offset in range(len(block)))
    return orders


def cutoff_verdict(rows):
    require(len(rows) == len(CUTOFF_SIZES) * 2, "missing cutoff timing rows")
    require({(row["kind"], row["size"]) for row in rows} ==
            {(kind, size) for size in CUTOFF_SIZES for kind in ("plain", "escaped")},
            "cutoff timing rows differ from the requested matrix")
    decisions = []
    for cutoff in CUTOFFS:
        name = f"cutoff{cutoff}"
        lagging = [{"kind": row["kind"], "size": row["size"], "ratio": row["ratios"][name]}
                   for row in rows if row["ratios"][name] > 1.02]
        decisions.append({"cutoff": cutoff, "passes": not lagging, "lagging_rows": lagging})
    return {"cutoffs": decisions,
            "selected_cutoff": next((item["cutoff"] for item in decisions if item["passes"]), None)}


def cutoff_sample(binary, name, tier, row, path, seed, expected):
    result = json.loads(command([binary, "time", row, path, str(seed)], capture_output=True).stdout)
    require(result.get("tier") == tier and result.get("policy") == [name != "byte"] * 5,
            f"measured process used wrong tier or policy: {name}: {result}")
    require(result.get("elapsed_ns", 0) >= 30_000_000 and result.get("calls", 0) > 0,
            f"short timing sample: {name}")
    require(result.get("inputs") == expected["inputs"] and
            result.get("bytes_per_call") == expected["bytes_per_call"] and
            result["calls"] % expected["inputs"] == 0, f"input or full-pass mismatch: {name}")
    passes = result["calls"] // expected["inputs"]
    require(result.get("digest") == expected["digest"] * passes % (1 << (8 * struct.calcsize("P"))),
            f"timed outcome mismatch: {name}")
    result["ns_per_call"] = result["elapsed_ns"] / result["calls"]
    return result


def timing_expectation(path, results):
    lines = path.read_text().splitlines()
    require(lines and len(results) == len(lines), f"missing checked outcomes: {path}")
    require(all(result.get("index") == index and type(result.get("length")) is int and result["length"] > 0 and
                result.get("at") == result["length"] and result.get("depth") == 0 and
                result.get("error") is None and type(result.get("digest")) is int and result["digest"] >= 0
                for index, result in enumerate(results)), f"incorrect checked outcomes: {path}")
    return {"inputs": len(lines), "bytes_per_call": sum(result["length"] for result in results) / len(lines),
            "digest": sum(result["digest"] + result["at"] for result in results)}


def compare_cutoffs(binaries, output, tier, flags, head, optional):
    output.mkdir(parents=True, exist_ok=False)
    expected_names = {"byte", *(f"cutoff{cutoff}" for cutoff in CUTOFFS)}
    require(set(binaries) == expected_names, "wrong cutoff binaries")
    probes = {name: json.loads(command([binary, "probe"], capture_output=True).stdout)
              for name, binary in binaries.items()}
    observed_tiers = {value.get("tier") for value in probes.values()}
    require(len(observed_tiers) == 1 and all(value.get("policy") == [name != "byte"] * 5
                                               for name, value in probes.items()),
            f"cutoff probes differ: {probes}")
    machine = metadata(tier, flags, head)
    machine.update({"probes": probes, "binary_sha256": {name: sha(path) for name, path in binaries.items()}})
    put(output / "machine.json", machine)
    if optional and observed_tiers != {tier}:
        put(output / "cutoff-summary.json", {"status": "unavailable", "requested": tier,
                                             "observed": probes, "selected_cutoff": None})
        return
    require(observed_tiers == {tier}, f"requested {tier}, observed {probes}")
    data = output / "inputs"
    make_text_inputs(data, CUTOFF_SIZES)
    checks = output / "checks"
    checks.mkdir()
    cells = []
    for size in CUTOFF_SIZES:
        for kind in ("plain", "escaped"):
            row = f"text-{kind}"
            shape = f"{row}-{size}"
            path = data / f"{shape}.jsonl"
            lines = path.read_text().splitlines()
            require(len(lines) == 64 and all(len(line.encode()) == size for line in lines),
                    f"incorrect quoted text sizes: {shape}")
            results = {}
            for name, binary in binaries.items():
                out = command([binary, "check", row, path], capture_output=True).stdout
                (checks / f"{shape}-{name}.jsonl").write_text(out)
                results[name] = [json.loads(line) for line in out.splitlines()]
            baseline = results["byte"]
            require(len(baseline) == len(lines) and all(
                result.get("index") == index and result.get("length") == size and
                result.get("at") == size and result.get("depth") == 0 and result.get("error") is None
                for index, result in enumerate(baseline)), f"missing or incorrect outcome: {shape}")
            require(all(result == baseline for result in results.values()), f"outcomes differ: {shape}")
            expected = {"inputs": len(lines), "bytes_per_call": size,
                        "digest": sum(item["digest"] + item["at"] for item in baseline)}
            cells.append((kind, size, row, shape, path, expected))
    put(output / "inputs.json", {path.name: {"sha256": sha(path), "bytes": path.stat().st_size}
                                 for path in sorted(data.iterdir())})
    summaries = []
    with (output / "cutoff-starts.jsonl").open("w") as stream:
        for kind, size, row, shape, path, expected in cells:
            rng = random.Random(f"706127:{shape}")
            rounds = []
            samples = {name: [] for name in binaries}
            for round_no, order in enumerate(cutoff_orders(rng, sorted(binaries))):
                seed = rng.getrandbits(63) or 1
                paired = {}
                for name in order:
                    result = cutoff_sample(binaries[name], name, tier, row, path, seed, expected)
                    samples[name].append(result["ns_per_call"])
                    paired[name] = result
                rounds.append({"round": round_no, "seed": seed, "order": order, "samples": paired})
            stats = {name: quantiles(values) for name, values in samples.items()}
            ratios = {name: stats[name]["median"] / stats["byte"]["median"]
                      for name in binaries if name != "byte"}
            paired_ratios = {name: statistics.median(
                r["samples"][name]["ns_per_call"] / r["samples"]["byte"]["ns_per_call"] for r in rounds)
                for name in ratios}
            summary = {"kind": kind, "size": size, "input_sha256": sha(path), "timings_ns": stats,
                       "ratios": ratios, "median_paired_ratios": paired_ratios}
            summaries.append(summary)
            stream.write(json.dumps({**summary, "starts": rounds}, sort_keys=True) + "\n")
            stream.flush()
            print(f"{len(summaries)}/16 {shape}: {ratios}", flush=True)
    put(output / "cutoff-summary.json", {"status": "complete", "tier": tier, "rows": summaries,
                                         **cutoff_verdict(summaries)})


def compare_timing(mask, byte, data, output, tier, flags, head, optional):
    output.mkdir(parents=True, exist_ok=True)
    reported = json.loads(command([mask, "probe"], capture_output=True).stdout)
    byte_reported = json.loads(command([byte, "probe"], capture_output=True).stdout)
    require(reported.get("tier") == byte_reported.get("tier") and
            reported.get("policy") == [True] * 5 and byte_reported.get("policy") == [False] * 5,
            f"paired probes differ: {reported}, {byte_reported}")
    put(output / "machine.json", metadata(tier, flags, head))
    if optional and reported.get("tier") != tier:
        put(output / "timing-summary.json", {"status": "unavailable", "requested": tier, "observed": reported,
            "note": "AVX-512 timing was not measured; no AVX-512 Valgrind result is claimed."})
        print(f"{tier} unavailable: {reported}")
        return
    probe(mask, tier, True)
    probe(byte, tier, False)
    make_text_inputs(data)
    comparisons = cells(data)
    expectations = {}
    checks = output / "checks"
    checks.mkdir(exist_ok=True)
    # Check every item and its outcome before measuring any cell.
    for row, shape, path in comparisons:
        results = {}
        for name, binary in (("mask", mask), ("byte", byte)):
            out = command([binary, "check", row, path], capture_output=True).stdout
            (checks / f"{row}-{shape}-{name}.jsonl").write_text(out)
            results[name] = [json.loads(line) for line in out.splitlines()]
        require(results["mask"] and results["mask"] == results["byte"], f"outcomes differ: {row}/{shape}")
        if tier == "Neon":
            expectations[(row, shape)] = timing_expectation(path, results["mask"])
    rng = random.Random(706127)
    started = time.monotonic()
    summaries = []
    raw = output / "timing.jsonl"
    with raw.open("w") as stream:
        for row, shape, path in comparisons:
            samples = {"mask": [], "byte": []}
            rounds = []
            for round_no in range(40):
                seed = rng.getrandbits(63) or 1
                order = ["mask", "byte"]
                rng.shuffle(order)
                paired = {}
                for name in order:
                    binary = mask if name == "mask" else byte
                    if tier == "Neon":
                        result = cutoff_sample(binary, name, tier, row, path, seed, expectations[(row, shape)])
                    else:
                        result = json.loads(command([binary, "time", row, path, str(seed)], capture_output=True).stdout)
                    require(result["tier"] == tier and result["policy"] == [name == "mask"] * 5,
                            f"measured process used wrong tier or policy: {result}")
                    require(result["elapsed_ns"] >= 30_000_000 and result["calls"] > 0, "short timing sample")
                    require(result["inputs"] > 0 and result["calls"] % result["inputs"] == 0,
                            "timing ended in a partial input pass")
                    result["ns_per_call"] = result["elapsed_ns"] / result["calls"]
                    samples[name].append(result["ns_per_call"])
                    paired[name] = result
                require(paired["mask"]["bytes_per_call"] == paired["byte"]["bytes_per_call"] and
                        paired["mask"]["inputs"] == paired["byte"]["inputs"], "input sets differ")
                rounds.append({"round": round_no, "seed": seed, "order": order, **paired})
            stats = {name: quantiles(values) for name, values in samples.items()}
            ratio = stats["mask"]["median"] / stats["byte"]["median"]
            paired_ratio = statistics.median(r["mask"]["ns_per_call"] / r["byte"]["ns_per_call"] for r in rounds)
            summary = {"row": row, "shape": shape, "bytes_per_call": rounds[0]["mask"]["bytes_per_call"],
                       "mask_ns": stats["mask"], "byte_ns": stats["byte"], "median_ratio": ratio,
                       "median_paired_ratio": paired_ratio, "loss": ratio > 1, "at_most_0_75": ratio <= 0.75}
            summaries.append(summary)
            stream.write(json.dumps({**summary, "starts": rounds}, sort_keys=True) + "\n")
            stream.flush()
            print(f"{len(summaries)}/{len(comparisons)} {row}/{shape}: {ratio:.3f}x", flush=True)
    put(output / "timing-summary.json", {"status": "complete", "elapsed_seconds": time.monotonic() - started,
        "cells": summaries, "losses": [x for x in summaries if x["loss"]],
        "at_most_0_75": [x for x in summaries if x["at_most_0_75"]],
        "valgrind": ("unavailable for AVX-512" if tier == "Avx512" else
                     "not measured on ARM" if tier == "Neon" else "see instruction results")})


def parse_cost_probe(log, expected, masked):
    lines = [line.partition("mask-tier-probe: ")[2] for line in log.splitlines() if "mask-tier-probe: " in line]
    require(len(lines) == 1, "missing or repeated Valgrind tier probe")
    value = json.loads(lines[0])
    require(value == {"tier": expected, "policy": [masked] * 5}, f"Valgrind used wrong tier: {value}")
    return value


def paired_costs(mask_rows, byte_rows):
    require(len(mask_rows) == len(byte_rows) == 3 + 54 + 6357, "missing cost cases")
    for i, (masked, byte) in enumerate(zip(mask_rows, byte_rows)):
        require(all(key in masked and key in byte and masked[key] == byte[key] for key in PAIR_FIELDS),
                f"cost case mismatch at {i}")
        require(masked["index"] == i, "cost case order changed")
    for rows in (mask_rows, byte_rows):
        costs.calibration(rows[:3])
    full = {name: statistics.median(r["instructions"] / r["length"] for r in rows
                                    if r["class"] == "ordinary" and r["reader"] == "all")
            for name, rows in (("mask", mask_rows), ("byte", byte_rows))}
    pairs = []
    for masked, byte in zip(mask_rows, byte_rows):
        if masked["class"] != "hostile":
            continue
        m = masked["instructions"] / masked["length"]
        b = byte["instructions"] / byte["length"]
        require(m > 0 and b > 0, "invalid instruction count")
        pairs.append({**{key: masked[key] for key in PAIR_FIELDS}, "mask_ir": masked["instructions"],
                      "byte_ir": byte["instructions"], "mask_ir_per_byte": m, "byte_ir_per_byte": b,
                      "mask_vs_byte": m / b, "mask_vs_full": m / full["mask"], "byte_vs_full": b / full["byte"]})
    require(len(pairs) == 6357, "hostile case count changed")
    return full, pairs


def collect_costs(binary, directory, tier, masked):
    directory.mkdir(parents=True, exist_ok=True)
    profiles = directory / "profiles"
    profiles.mkdir()
    cmd = costs.callgrind_command(binary, profiles)
    with (directory / "cases.jsonl").open("w") as stdout, (directory / "callgrind.log").open("w") as stderr:
        subprocess.run([str(x) for x in cmd], stdout=stdout, stderr=stderr, check=True, timeout=2400)
    parse_cost_probe((directory / "callgrind.log").read_text(), tier, masked)
    rows = [json.loads(line) for line in (directory / "cases.jsonl").read_text().splitlines()]
    costs.read_profiles(profiles, rows)
    with (directory / "checker.log").open("w") as log, redirect_stdout(log):
        full, failures = costs.analyze(rows)
    with (directory / "counts.jsonl").open("w") as stream:
        for row in rows:
            stream.write(json.dumps(row, sort_keys=True) + "\n")
    put(directory / "summary.json", {"ordinary_full_median": full, "failures": len(failures)})
    return rows


def isolated_command(binary, row, path, directory, *, arch=None):
    return ["valgrind", *costs.valgrind_host_options(arch), "--tool=callgrind", "--collect-atstart=no",
            "--toggle-collect=*measured_read_*",
            f"--callgrind-out-file={directory}/callgrind.out.%p", binary, "count", row, path]


def isolated(binary, row, path, directory, tier, masked):
    directory.mkdir(parents=True, exist_ok=True)
    cmd = isolated_command(binary, row, path, directory)
    result = subprocess.run([str(x) for x in cmd], capture_output=True, text=True, check=True, timeout=300)
    (directory / "callgrind.log").write_text(result.stderr)
    (directory / "case.jsonl").write_text(result.stdout)
    rows = [json.loads(line) for line in result.stdout.splitlines()]
    require(len(rows) == 1 and rows[0].get("index") == 0 and rows[0]["tier"] == tier and
            rows[0]["policy"] == [masked] * 5,
            f"isolated reader used wrong tier: {rows}")
    rows[0]["instructions"] = costs.read_single_profile(directory)
    return rows[0]


def compare_costs(mask_cost, byte_cost, mask_bench, byte_bench, data, output, tier):
    costs.require_profile_host()
    require(tier != "Avx512", "AVX-512 Valgrind counts are not supported")
    output.mkdir(parents=True, exist_ok=True)
    runs = {}
    for name, binary in (("mask", mask_cost), ("byte", byte_cost)):
        directory = output / name
        runs[name] = collect_costs(binary, directory, tier, name == "mask")
    full, pairs = paired_costs(runs["mask"], runs["byte"])
    with (output / "paired-costs.jsonl").open("w") as stream:
        for pair in pairs:
            stream.write(json.dumps(pair, sort_keys=True) + "\n")
    breaches = [p for p in pairs if p["mask_vs_byte"] > 2 or p["mask_vs_full"] > 10 or p["byte_vs_full"] > 10]
    with (output / "breaches.jsonl").open("w") as stream:
        for pair in breaches:
            stream.write(json.dumps(pair, sort_keys=True) + "\n")
    targeted = []
    for row in ("pass", "leave", "finish", "find", "text-plain", "text-escaped"):
        shapes = ["reading", "reading-2.6k"] if not row.startswith("text-") else [f"{row}-500", f"{row}-2662"]
        for shape in shapes:
            path = data / f"{shape}.jsonl"
            pair = {}
            for name, binary in (("mask", mask_bench), ("byte", byte_bench)):
                pair[name] = isolated(binary, row, path, output / "isolated" / f"{row}-{shape}-{name}", tier, name == "mask")
            require(all(pair["mask"][k] == pair["byte"][k] for k in ("index", "length", "at", "depth", "digest", "error")),
                    f"isolated outcomes differ: {row}/{shape}")
            targeted.append({"row": row, "shape": shape, **pair,
                             "mask_vs_byte": pair["mask"]["instructions"] / pair["byte"]["instructions"]})
    summary = {"ordinary_full_ir_per_byte": full, "hostile_cases": len(pairs),
               "worst_mask_vs_byte": max(pairs, key=lambda p: p["mask_vs_byte"]),
               "worst_mask_vs_full": max(pairs, key=lambda p: p["mask_vs_full"]),
               "worst_byte_vs_full": max(pairs, key=lambda p: p["byte_vs_full"]),
               "breach_count": len(breaches), "isolated": targeted}
    put(output / "cost-summary.json", summary)
    # Dumps are retained if any earlier step fails; validated per-case counts are retained on success.
    for name in ("mask", "byte"):
        shutil.rmtree(output / name / "profiles")
    print(f"{tier}: {len(pairs)} paired hostile cases, {len(breaches)} breaches; see cost-summary.json")


def selftest():
    require(POLICY_ON.count("[true") == 5 and POLICY_OFF.count("[true") == 0, "policy anchors")
    original = "const TEXT_CUTOFF: [usize; 7] = [64, 96, 128, 192, 64, 96, 128];"
    for cutoff in CUTOFFS:
        changed = cutoff_source(original, cutoff)
        require(changed == f"const TEXT_CUTOFF: [usize; 7] = [{', '.join([str(cutoff)] * 7)}];",
                "cutoff source replacement")
    for malformed in (original + "\n" + original, original.replace("192", "65"),
                      original.replace(", 192", "")):
        try:
            cutoff_source(malformed, 96)
        except ValueError:
            pass
        else:
            raise ValueError("accepted an ambiguous or invalid cutoff anchor")
    disabled = POLICY_ON + "\nconst TEXT_CUTOFF: [usize; 7] = [64, 96, 128, 192, 64, 96, 0];\n"
    variants = source_variants(disabled)
    require(variants["mask"] == cutoff_source(disabled, 64) == variants["cutoff64"],
            "mask control did not normalize the disabled cutoff")
    require(variants["mask"].replace(POLICY_ON, POLICY_OFF) == variants["byte"] and
            variants["byte"].replace(POLICY_OFF, POLICY_ON) == variants["mask"],
            "paired controls differ beyond policy")
    require(all(variants[f"cutoff{cutoff}"] == cutoff_source(disabled, cutoff) for cutoff in CUTOFFS),
            "trial cutoff differs from its requested value")
    all_disabled = disabled.replace("[64, 96, 128, 192, 64, 96, 0]", "[0, 0, 0, 0, 0, 0, 0]")
    variants = source_variants(all_disabled)
    require(variants["mask"] == variants["cutoff64"] == cutoff_source(all_disabled, 64) and
            variants["byte"] == variants["mask"].replace(POLICY_ON, POLICY_OFF) and
            all(variants[f"cutoff{cutoff}"] == cutoff_source(all_disabled, cutoff) for cutoff in CUTOFFS),
            "fully disabled source does not produce enabled controls and trials")
    for invalid in (disabled.replace(POLICY_ON, POLICY_OFF), disabled + POLICY_ON):
        try:
            source_variants(invalid)
        except ValueError:
            pass
        else:
            raise ValueError("accepted an ambiguous or invalid policy anchor")
    try:
        cutoff_source(disabled, 0)
    except ValueError:
        pass
    else:
        raise ValueError("accepted the disabled value as a trial cutoff")
    names = ["byte", *(f"cutoff{cutoff}" for cutoff in CUTOFFS)]
    orders = cutoff_orders(random.Random(7), names)
    require(len(orders) == STARTS and all(sorted(order) == sorted(names) for order in orders),
            "cutoff orders do not contain every variant")
    require(all(sum(order[position] == name for order in orders) == STARTS // len(names)
                for name in names for position in range(len(names))), "cutoff order is unbalanced")
    rows = [{"kind": kind, "size": size, "ratios": {name: 1.02 for name in names[1:]}}
            for size in CUTOFF_SIZES for kind in ("plain", "escaped")]
    require(cutoff_verdict(rows)["selected_cutoff"] == 64, "two-percent boundary")
    rows[0]["ratios"]["cutoff64"] = 1.02001
    require(cutoff_verdict(rows)["selected_cutoff"] == 96, "smallest passing cutoff")
    for name in names[1:]:
        rows[0]["ratios"][name] = 1.03
    require(cutoff_verdict(rows)["selected_cutoff"] is None, "no cutoff should pass")
    isolated_x86 = [
        "valgrind", "--tool=callgrind", "--collect-atstart=no", "--toggle-collect=*measured_read_*",
        "--callgrind-out-file=profiles/callgrind.out.%p", "reader", "count", "pass", "input",
    ]
    require(isolated_command("reader", "pass", "input", Path("profiles"), arch="x86_64") == isolated_x86,
            "isolated x86 Callgrind setup")
    for arch in ("aarch64", "arm64"):
        require(isolated_command("reader", "pass", "input", Path("profiles"), arch=arch) ==
                [isolated_x86[0], "--sim-hints=fallback-llsc", *isolated_x86[1:]],
                "isolated ARM Callgrind setup")
    q = quantiles(list(range(1, 41)))
    require(q["median"] == 20.5 and q["q1"] < q["median"] < q["q3"], "quantiles")
    for samples in ([], [1] * 39, [0] * 40):
        try:
            quantiles(samples)
        except ValueError:
            pass
        else:
            raise ValueError("accepted incomplete timing samples")
    from types import SimpleNamespace
    from unittest.mock import patch

    with tempfile.TemporaryDirectory(prefix="jsontext-mask-timing-test-") as temp:
        path = Path(temp) / "inputs.jsonl"
        path.write_text("a\nb\n")
        checked = [{"index": i, "length": 3, "at": 3, "depth": 0, "digest": 1, "error": None}
                   for i in range(2)]
        expected = timing_expectation(path, checked)
        sample = {"tier": "Neon", "policy": [True] * 5, "elapsed_ns": 30_000_000,
                  "calls": 2, "inputs": 2, "bytes_per_call": 3, "digest": 8}

        def verify(value):
            with patch.object(sys.modules[__name__], "command", return_value=SimpleNamespace(stdout=json.dumps(value))):
                return cutoff_sample("reader", "mask", "Neon", "pass", path, 1, expected)

        require(verify(sample)["ns_per_call"] > 0, "valid timing sample")
        for key, value in (("elapsed_ns", 29_999_999), ("calls", 0), ("inputs", 1), ("digest", 0)):
            try:
                verify({**sample, key: value})
            except ValueError:
                pass
            else:
                raise ValueError(f"accepted invalid timing {key}")
        missing = dict(sample)
        del missing["elapsed_ns"]
        try:
            verify(missing)
        except ValueError:
            pass
        else:
            raise ValueError("accepted missing timing")
        for invalid in (checked[:-1], [checked[0], dict(checked[1], index=0)]):
            try:
                timing_expectation(path, invalid)
            except ValueError:
                pass
            else:
                raise ValueError("accepted incomplete checked outcomes")
    parse_cost_probe('mask-tier-probe: {"tier":"Sse2","policy":[true,true,true,true,true]}', "Sse2", True)
    try:
        parse_cost_probe('mask-tier-probe: {"tier":"Avx2","policy":[true,true,true,true,true]}', "Sse2", True)
    except ValueError:
        pass
    else:
        raise ValueError("accepted a mislabeled tier")
    def row(index, cls, reader, instructions):
        return {"index": index, "class": cls, "piece": "p", "reader": reader,
                "length": 100, "valid": True, "error": None, "at": 100, "depth": 0,
                "digest": 7, "instructions": instructions}
    rows = [row(i, "calibration", name, count) for i, (name, count) in
            enumerate((("short", 100), ("long", 900), ("short", 100)))]
    rows += [row(i, "ordinary", "all", 100) for i in range(3, 57)]
    rows += [row(i, "hostile", "pass", 100) for i in range(57, 57 + 6357)]
    changed = [dict(r) for r in rows]
    changed[57]["instructions"] = 200
    changed[58]["instructions"] = 1000
    changed[59]["instructions"] = 1001
    full, pairs = paired_costs(changed, rows)
    require(full == {"mask": 1, "byte": 1} and pairs[0]["mask_vs_byte"] == 2,
            "incorrect instruction ratio")
    require(pairs[1]["mask_vs_full"] == 10 and pairs[2]["mask_vs_full"] > 10,
            "incorrect ten-times boundary")
    for key in PAIR_FIELDS:
        bad = rows.copy()
        bad[0] = dict(rows[0], **{key: "different"})
        try:
            paired_costs(changed, bad)
        except ValueError:
            pass
        else:
            raise ValueError(f"accepted mismatched {key}")
    print("mask tier checker self-test passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="mode", required=True)
    p = sub.add_parser("prepare")
    for flag in ("head", "scratch", "output"):
        p.add_argument(f"--{flag}", required=True)
    p = sub.add_parser("time")
    for flag in ("mask", "byte", "data", "output", "tier", "flags", "head"):
        p.add_argument(f"--{flag}", required=True)
    p.add_argument("--optional", action="store_true")
    p = sub.add_parser("cutoffs")
    for flag in ("byte", "cutoff-64", "cutoff-96", "cutoff-128", "cutoff-192",
                 "output", "tier", "flags", "head"):
        p.add_argument(f"--{flag}", required=True)
    p.add_argument("--optional", action="store_true")
    p = sub.add_parser("cost")
    for flag in ("mask-cost", "byte-cost", "mask-bench", "byte-bench", "data", "output", "tier"):
        p.add_argument(f"--{flag}", required=True)
    sub.add_parser("selftest")
    a = parser.parse_args()
    if a.mode == "prepare":
        prepare(a.head, Path(a.scratch).resolve(), Path(a.output).resolve())
    elif a.mode == "time":
        compare_timing(Path(a.mask).resolve(), Path(a.byte).resolve(), Path(a.data).resolve(),
                       Path(a.output).resolve(), a.tier, a.flags, a.head, a.optional)
    elif a.mode == "cost":
        compare_costs(Path(a.mask_cost).resolve(), Path(a.byte_cost).resolve(), Path(a.mask_bench).resolve(),
                      Path(a.byte_bench).resolve(), Path(a.data).resolve(), Path(a.output).resolve(), a.tier)
    elif a.mode == "cutoffs":
        binaries = {"byte": Path(a.byte).resolve(), **{f"cutoff{cutoff}":
                    Path(getattr(a, f"cutoff_{cutoff}")).resolve() for cutoff in CUTOFFS}}
        compare_cutoffs(binaries, Path(a.output).resolve(), a.tier, a.flags, a.head, a.optional)
    else:
        selftest()


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError, json.JSONDecodeError) as error:
        sys.exit(f"mask tiers: {error}")
