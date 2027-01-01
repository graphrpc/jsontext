#!/usr/bin/env python3
"""Validate native timings or count optimized reader instructions."""

import argparse
import json
from pathlib import Path
import platform
import re
import shutil
import statistics
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from profile_guard import guard_reader_profile, valgrind_host_options


READERS = {"all": 1218, "pass": 1518, "find": 366, "each": 1085, "field": 1085, "early": 1085}
LIMIT = 10.0
TIMING_BATCH = 64
MIN_TIMING_NS = 1_000_000


def fail(message):
    raise ValueError(message)


def require_profile_host():
    if platform.machine() in ("aarch64", "arm64"):
        fail("Valgrind collection is disabled on ARM")


def validate_timings(rows):
    expected = [("calibration", reader) for reader in ("short", "long", "short")]
    expected += [("ordinary", reader) for reader in READERS for _ in range(9)]
    expected += [("hostile", reader) for reader, amount in READERS.items() for _ in range(amount)]
    if len(rows) != len(expected):
        fail(f"expected {len(expected)} timed cases, got {len(rows)}")
    for index, (row, (cls, reader)) in enumerate(zip(rows, expected)):
        if not isinstance(row, dict) or type(row.get("index")) is not int or row["index"] != index:
            fail(f"timed case {index} is missing, duplicated, or out of order")
        if (row.get("class"), row.get("reader")) != (cls, reader):
            fail(f"timed case {index} has the wrong shape")
        if (type(row.get("length")) is not int or row["length"] < 0 or
                not isinstance(row.get("piece"), str) or type(row.get("valid")) is not bool):
            fail(f"timed case {index} has invalid input metadata")
        if cls == "calibration":
            if row["length"] != 0 or row["piece"] or row["valid"]:
                fail(f"timed calibration {index} has invalid input metadata")
        elif row["length"] == 0 or not row["piece"]:
            fail(f"timed case {index} has missing input metadata")
        if cls == "ordinary" and (not row["valid"] or row["piece"] != f"ordinary-{(index - 3) % 9}"):
            fail(f"timed ordinary case {index} has the wrong variant")
        if (type(row.get("at")) is not int or not 0 <= row["at"] <= row["length"] or
                type(row.get("depth")) is not int or row["depth"] < 0 or
                type(row.get("digest")) is not int or row["digest"] < 0 or
                "error" not in row or not (row["error"] is None or isinstance(row["error"], str))):
            fail(f"timed case {index} has an invalid outcome")
        if row["valid"] and (row["at"] != row["length"] or row["depth"] != 0 or row["error"] is not None):
            fail(f"timed case {index} did not consume valid input")
        if (type(row.get("elapsed_ns")) is not int or row["elapsed_ns"] < MIN_TIMING_NS or
                type(row.get("calls")) is not int or row["calls"] < TIMING_BATCH or
                row["calls"] % TIMING_BATCH != 0):
            fail(f"timed case {index} has a missing or short sample")


def run_timing(binary, output):
    output.mkdir(parents=True, exist_ok=True)
    case_output = output / "cases.jsonl"
    with case_output.open("w") as stdout, (output / "timing.log").open("w") as stderr:
        subprocess.run([str(binary), "--time"], stdout=stdout, stderr=stderr, check=True, timeout=2400)
    rows = [json.loads(line) for line in case_output.read_text().splitlines()]
    validate_timings(rows)
    with (output / "timings.jsonl").open("w") as stream:
        for row in rows:
            row["ns_per_call"] = row["elapsed_ns"] / row["calls"]
            stream.write(json.dumps(row, sort_keys=True) + "\n")
    (output / "timing-summary.json").write_text(json.dumps({"status": "complete", "cases": len(rows),
        "minimum_sample_ns": MIN_TIMING_NS, "batch_calls": TIMING_BATCH}, indent=2) + "\n")
    print(f"validated native timing for {len(rows)} cases")


def count(text):
    events = re.findall(r"^events:\s*(.*?)\s*$", text, re.M)
    summary = re.findall(r"^summary:\s*(.*?)\s*$", text, re.M)
    totals = re.findall(r"^totals:\s*(.*?)\s*$", text, re.M)
    if len(events) != 1 or len(summary) != 1 or len(totals) != 1 or events[0].split() != ["Ir"]:
        fail("missing or ambiguous Callgrind event header")
    if not re.fullmatch(r"[0-9]+", summary[0]) or not re.fullmatch(r"[0-9]+", totals[0]):
        fail("garbled Callgrind count")
    n = int(summary[0])
    if n <= 0 or int(totals[0]) <= 0:
        fail("zero Callgrind count")
    if text.rstrip().splitlines()[-1].strip() != f"totals: {totals[0]}":
        fail("Callgrind total is not the last line")
    return n


def calibration(rows):
    if [r["reader"] for r in rows] != ["short", "long", "short"]:
        fail("calibration samples are missing or out of order")
    a, b, c = (r["instructions"] for r in rows)
    if a != c or b <= 3 * a:
        fail(f"samples are cumulative, missing, or indistinguishable: {a}, {b}, {c}")


def check_ratio(rate, base):
    if not (rate > 0 and base > 0):
        fail("a rate is missing or zero")
    return rate <= LIMIT * base


def analyze(rows):
    calibration(rows[:3])
    ordinary = [r for r in rows if r["class"] == "ordinary"]
    hostile = [r for r in rows if r["class"] == "hostile"]
    for name, amount in READERS.items():
        if sum(r["reader"] == name for r in ordinary) != 9:
            fail(f"missing ordinary samples for {name}")
        if sum(r["reader"] == name for r in hostile) != amount:
            fail(f"missing hostile samples for {name}")
    if len(rows) != 3 + len(READERS) * 9 + sum(READERS.values()):
        fail("unexpected extra sample")
    for r in ordinary + hostile:
        if not isinstance(r["length"], int) or r["length"] <= 0:
            fail("missing or zero input length")
        r["per_byte"] = r["instructions"] / r["length"]
    full = statistics.median(r["per_byte"] for r in ordinary if r["reader"] == "all")
    own = {name: statistics.median(r["per_byte"] for r in ordinary if r["reader"] == name) for name in READERS}
    worst = max(hostile, key=lambda r: r["per_byte"])
    print(f"ordinary full-read median: {full:.3f} instructions/byte")
    failures = []
    for name in READERS:
        samples = [r for r in hostile if r["reader"] == name]
        maximum = max(samples, key=lambda r: r["per_byte"])
        refused = sum(r["error"] is not None for r in samples)
        partial = sum(r["error"] is None and r["at"] != r["length"] for r in samples)
        valid = sum(r["valid"] for r in samples)
        print(f"{name}: worst {maximum['per_byte']:.3f} instructions/byte, "
              f"{maximum['per_byte'] / full:.3f}x full, "
              f"{maximum['per_byte'] / own[name]:.3f}x own, "
              f"{valid} valid, {refused} errors, {partial} partial; {maximum['piece']!r}")
        for r in samples:
            r["against_full"] = r["per_byte"] / full
            r["against_own"] = r["per_byte"] / own[name]
            if not check_ratio(r["per_byte"], full):
                failures.append(r)
    print(f"worst overall: {worst['reader']} {worst['piece']!r}, "
          f"{worst['per_byte'] / full:.3f}x full")
    return full, failures


def check_final_profile(path):
    text = path.read_text()
    events = re.findall(r"^events:[ \t]*(.*?)[ \t]*$", text, re.M)
    if len(events) != 1 or events[0].split() != ["Ir"]:
        fail("missing or ambiguous final Callgrind events")
    for field in ("summary", "totals"):
        values = re.findall(rf"^{field}:[ \t]*(.*?)[ \t]*$", text, re.M)
        if len(values) > 1 or any(not re.fullmatch(r"[0-9]+", value) for value in values):
            fail(f"invalid final Callgrind {field}")
        if values and int(values[0]) != 0:
            fail(f"final Callgrind profile has leftover Ir in {field}: {values[0]}")
    positions = r"(?:0x[0-9a-fA-F]+|[+-]?[0-9]+|\*)"
    for match in re.finditer(rf"^[ \t]*(?:{positions}[ \t]+)+([0-9]+)[ \t]*$", text, re.M):
        if int(match.group(1)) != 0:
            fail("final Callgrind profile has leftover Ir in cost lines")


def read_profiles(directory, rows):
    files = list(directory.glob("callgrind.out.*"))
    parts = {}
    finals = []
    for path in files:
        match = re.fullmatch(r"callgrind\.out\.(\d+)(?:\.(\d+))?", path.name)
        if not match:
            fail(f"unexpected profile name {path.name}")
        if match[2] is None:
            finals.append((match[1], path))
        else:
            n = int(match[2])
            if n in parts:
                fail(f"duplicate profile {n}")
            parts[n] = (match[1], path)
    surplus = sorted(n for n in parts if n < 1 or n > len(rows))
    if surplus:
        fail(f"unexpected numbered profile parts: {surplus}")
    if len(finals) != 1 or set(parts) != set(range(1, len(rows) + 1)):
        fail(f"expected {len(rows)} ordered dumps and one final file; got {len(parts)} and {len(finals)}")
    if any(pid != finals[0][0] for pid, _ in parts.values()):
        fail("profile dumps and final file have different process IDs")
    check_final_profile(finals[0][1])
    for i, row in enumerate(rows):
        if row.get("index") != i:
            fail("case output is missing, duplicated, or out of order")
        row["instructions"] = count(parts[i + 1][1].read_text())


def read_single_profile(directory):
    files = list(directory.glob("callgrind.out.*"))
    if len(files) != 1 or not re.fullmatch(r"callgrind\.out\.\d+", files[0].name):
        fail("expected one final Callgrind profile and no numbered dumps")
    text = files[0].read_text()
    instructions = count(text)
    guard_reader_profile(text.splitlines(), str(files[0]))
    return instructions


def callgrind_command(binary, directory, *, arch=None):
    return ["valgrind", *valgrind_host_options(arch), "--tool=callgrind", "--collect-atstart=no",
            "--toggle-collect=*jsontext_costs*measure*", "--dump-before=*jsontext_case_boundary*",
            f"--callgrind-out-file={directory}/callgrind.out.%p", str(binary)]


def run(binary, output):
    require_profile_host()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="jsontext-callgrind-") as temp:
        directory = Path(temp)
        try:
            case_output = output / "cases.jsonl"
            log = output / "callgrind.log"
            cmd = callgrind_command(binary, directory)
            with case_output.open("w") as stdout, log.open("w") as stderr:
                subprocess.run(cmd, stdout=stdout, stderr=stderr, check=True, timeout=2400)
            rows = [json.loads(line) for line in case_output.read_text().splitlines()]
            read_profiles(directory, rows)
            with (output / "counts.jsonl").open("w") as stream:
                for row in rows:
                    stream.write(json.dumps(row, sort_keys=True) + "\n")
            full, failures = analyze(rows)
            with (output / "counts.jsonl").open("w") as stream:
                for row in rows:
                    stream.write(json.dumps(row, sort_keys=True) + "\n")
            (output / "summary.json").write_text(json.dumps({"ordinary_full_median": full,
                                                             "failures": len(failures)}, indent=2) + "\n")
            if failures:
                fail(f"{len(failures)} hostile cases exceed {LIMIT:g}x the ordinary full read")
        except Exception:
            try:
                destination = Path(tempfile.mkdtemp(prefix="callgrind-failure-profiles-", dir=output))
                shutil.copytree(directory, destination, dirs_exist_ok=True)
                print(f"preserved Callgrind profiles in {destination}", file=sys.stderr)
            except OSError as error:
                print(f"could not preserve Callgrind profiles: {error}", file=sys.stderr)
            raise


def selftest():
    expected = [
        "valgrind", "--tool=callgrind", "--collect-atstart=no",
        "--toggle-collect=*jsontext_costs*measure*", "--dump-before=*jsontext_case_boundary*",
        "--callgrind-out-file=profiles/callgrind.out.%p", "reader",
    ]
    assert callgrind_command(Path("reader"), Path("profiles"), arch="x86_64") == expected
    for arch in ("aarch64", "arm64"):
        assert callgrind_command(Path("reader"), Path("profiles"), arch=arch) == [
            expected[0], "--sim-hints=fallback-llsc", *expected[1:]
        ]
    assert count("events: Ir\nsummary: 123\ntotals: 1000\n") == 123
    for bad in ("", "events: Ir\nsummary: 1\n", "events: Ir\nsummary: 0\ntotals: 0\n",
                "events: Ir\nsummary: broken\ntotals: 1\n",
                "events: Ir\nsummary: 1\nsummary: 2\ntotals: 2\n",
                "events: Ir Dr\nsummary: 1 2\ntotals: 1 2\n",
                "events: Ir\nsummary: 100\ntotals: 0\n",
                "events: Ir\nsummary: 100\ntotals: 100\nunfinished\n"):
        try:
            count(bad)
        except ValueError:
            pass
        else:
            fail(f"accepted malformed count {bad!r}")
    calibration([{"reader": "short", "instructions": 100},
                 {"reader": "long", "instructions": 900},
                 {"reader": "short", "instructions": 100}])
    try:
        calibration([{"reader": "short", "instructions": 100},
                     {"reader": "long", "instructions": 1000},
                     {"reader": "short", "instructions": 1100}])
    except ValueError:
        pass
    else:
        fail("accepted cumulative samples")

    def rejected(action, description):
        try:
            action()
        except ValueError:
            return
        fail(f"accepted {description}")

    shapes = [("calibration", reader) for reader in ("short", "long", "short")]
    shapes += [("ordinary", reader) for reader in READERS for _ in range(9)]
    shapes += [("hostile", reader) for reader, amount in READERS.items() for _ in range(amount)]
    timed = []
    for i, (cls, reader) in enumerate(shapes):
        length = 0 if cls == "calibration" else 100
        piece = "" if cls == "calibration" else f"ordinary-{(i - 3) % 9}" if cls == "ordinary" else "p"
        timed.append({"index": i, "class": cls, "reader": reader, "length": length, "piece": piece,
                      "valid": cls == "ordinary", "at": length, "depth": 0, "digest": 0, "error": None,
                      "elapsed_ns": MIN_TIMING_NS, "calls": TIMING_BATCH})
    validate_timings(timed)
    rejected(lambda: validate_timings(timed[:-1]), "a missing timed case")
    for key, bad in (("index", 0), ("class", "ordinary"), ("reader", "pass"), ("elapsed_ns", 0),
                     ("elapsed_ns", MIN_TIMING_NS - 1), ("calls", 0), ("calls", TIMING_BATCH + 1)):
        changed = timed.copy()
        changed[57] = dict(changed[57], **{key: bad})
        rejected(lambda: validate_timings(changed), f"invalid timed {key}")
    changed = timed.copy()
    changed[57] = dict(changed[57])
    del changed[57]["elapsed_ns"]
    rejected(lambda: validate_timings(changed), "a missing timing")
    changed = timed.copy()
    changed[3] = dict(changed[3], piece="ordinary-1")
    rejected(lambda: validate_timings(changed), "an incorrect ordinary variant")
    changed[3] = dict(timed[3], at=0)
    rejected(lambda: validate_timings(changed), "an incomplete valid outcome")

    def profile(amount):
        return f"events: Ir\nsummary: {amount}\ntotals: {amount}\n"

    with tempfile.TemporaryDirectory(prefix="jsontext-profile-test-") as temp:
        root = Path(temp)

        def fixture(name, files):
            directory = root / name
            directory.mkdir()
            for filename, data in files.items():
                (directory / filename).write_text(data)
            return directory

        valid = {"callgrind.out.123": profile(0), "callgrind.out.123.1": profile(100),
                 "callgrind.out.123.2": profile(900), "callgrind.out.123.3": profile(100)}
        rows = [{"index": i, "reader": reader} for i, reader in enumerate(("short", "long", "short"))]
        read_profiles(fixture("valid", valid), rows)
        calibration(rows)
        assert [row["instructions"] for row in rows] == [100, 900, 100]
        no_summary = dict(valid, **{"callgrind.out.123": "events: Ir\n"})
        read_profiles(fixture("empty-final", no_summary), rows)
        for name, final in (("positive-summary", "events: Ir\nsummary: 1\n"),
                            ("positive-total", "events: Ir\ntotals: 1\n"),
                            ("positive-cost", "events: Ir\n1 2\n"),
                            ("bad-final", "events: Ir\nsummary: bad\n")):
            files = dict(valid, **{"callgrind.out.123": final})
            rejected(lambda: read_profiles(fixture(name, files), rows), f"{name} final profile")

        no_dumps = fixture("no-dumps", {"callgrind.out.123": profile(999)})
        rejected(lambda: read_profiles(no_dumps, rows), "a final total without numbered dumps")
        missing = dict(valid)
        del missing["callgrind.out.123.2"]
        rejected(lambda: read_profiles(fixture("missing", missing), rows), "a missing dump")
        surplus = dict(valid, **{"callgrind.out.123.4": profile(100)})
        rejected(lambda: read_profiles(fixture("surplus", surplus), rows), "a surplus numbered dump")
        shifted = dict(surplus)
        del shifted["callgrind.out.123.2"]
        rejected(lambda: read_profiles(fixture("shifted", shifted), rows), "a missing and surplus dump")
        wrong_pid = dict(valid)
        wrong_pid["callgrind.out.456.2"] = wrong_pid.pop("callgrind.out.123.2")
        rejected(lambda: read_profiles(fixture("wrong-pid", wrong_pid), rows), "a dump from another process")
        duplicate = dict(valid, **{"callgrind.out.456.2": profile(900)})
        rejected(lambda: read_profiles(fixture("duplicate", duplicate), rows), "a duplicate dump")
        zero = dict(valid, **{"callgrind.out.123.2": profile(0)})
        rejected(lambda: read_profiles(fixture("zero", zero), rows), "a zero-count dump")
        out_of_order = [dict(row, index=i) for row, i in zip(rows, (0, 2, 1))]
        rejected(lambda: read_profiles(fixture("order", valid), out_of_order), "out-of-order cases")

        single = fixture("single", {"callgrind.out.321": profile(123)})
        assert read_single_profile(single) == 123
        contaminated = fixture("contaminated", {"callgrind.out.321":
            "events: Ir\nsummary: 123\nfn=(1) std::io::stdio::StdoutLock::write_all\n"
            "1 1\ntotals: 123\n"})
        try:
            read_single_profile(contaminated)
        except RuntimeError:
            pass
        else:
            fail("accepted stdout in a one-shot profile")
        numbered = fixture("numbered", {"callgrind.out.321.1": profile(123)})
        rejected(lambda: read_single_profile(numbered), "a numbered one-shot profile")
        extra = fixture("extra", {"callgrind.out.321": profile(123), "callgrind.out.321.1": profile(123)})
        rejected(lambda: read_single_profile(extra), "an extra one-shot profile")
        empty = fixture("empty", {"callgrind.out.321": profile(0)})
        rejected(lambda: read_single_profile(empty), "a zero-count one-shot profile")

        from unittest.mock import patch

        failed_profiles = {"callgrind.out.123": "creator: synthetic\n" + profile(0),
                           "callgrind.out.123.1": "creator: synthetic\n" + profile(100),
                           "callgrind.out.123.2": "creator: synthetic\n" + profile(200)}

        def simulated_run(cmd, *, stdout, stderr, **kwargs):
            pattern = next(arg.split("=", 1)[1] for arg in cmd if arg.startswith("--callgrind-out-file="))
            directory = Path(pattern).parent
            for name, contents in failed_profiles.items():
                (directory / name).write_text(contents)
            stdout.write(json.dumps({"index": 0}) + "\n")
            stderr.write("synthetic callgrind log\n")

        output = root / "failed-run"
        with patch.object(platform, "machine", return_value="x86_64"), patch.object(subprocess, "run", simulated_run):
            rejected(lambda: run(Path("reader"), output), "a run with a surplus profile")
        preserved = list(output.glob("callgrind-failure-profiles-*"))
        assert len(preserved) == 1
        assert {p.name: p.read_text() for p in preserved[0].iterdir()} == failed_profiles

        def simulated_timing(cmd, *, stdout, **kwargs):
            assert cmd == ["reader", "--time"]
            for row in timed:
                stdout.write(json.dumps(row) + "\n")

        native_output = root / "native"
        with patch.object(subprocess, "run", simulated_timing):
            run_timing(Path("reader"), native_output)
        assert json.loads((native_output / "timing-summary.json").read_text())["cases"] == len(timed)
        assert len((native_output / "timings.jsonl").read_text().splitlines()) == len(timed)
        with patch.object(platform, "machine", return_value="aarch64"):
            rejected(lambda: run(Path("reader"), root / "arm-profile"), "ARM profiling")

    assert check_ratio(100, 10)
    assert not check_ratio(101, 10), "a ratio above ten must fail"
    print("cost checker self-test passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--time", action="store_true", help="collect native timings without Valgrind")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--output", type=Path, default=Path("cost-results"))
    args = parser.parse_args()
    try:
        if args.selftest:
            selftest()
        elif args.binary:
            (run_timing if args.time else run)(args.binary.resolve(), args.output.resolve())
        else:
            parser.error("give --selftest or --binary")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"costs: {error}")
