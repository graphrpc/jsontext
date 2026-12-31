#!/usr/bin/env python3
"""Report loads spanning recent stores, using a dynamic Lackey memory trace."""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from check import require_profile_host, valgrind_host_options


WINDOW = 150
TRACE_EVIDENCE_BYTES = 16 * 1024
OUTPUT_EVIDENCE_BYTES = 4096
EVENT = re.compile(r"^\s*([ILSM])\s+([0-9a-fA-F]+),(\d+)\s*$")


def trace(lines, start, end):
    stores = {}
    alarms = []
    active = False
    starts = ends = instructions = accesses = store_number = 0
    address = None
    for line in lines:
        match = EVENT.match(line)
        if not match:
            if active and re.match(r"^\s*[ILSM]\s", line):
                raise ValueError(f"malformed trace event: {line.rstrip()}")
            continue
        op, encoded, size = match.groups()
        addr, size = int(encoded, 16), int(size)
        if size <= 0 or size > 65536:
            raise ValueError("invalid trace width")
        if op == "I" and addr == start:
            starts += 1
            if active or ends:
                raise ValueError("duplicate or out-of-order start marker")
            active = True
            instructions += 1
            address = addr
            continue
        if op == "I" and addr == end:
            ends += 1
            if not active:
                raise ValueError("end marker without start")
            active = False
            continue
        if not active:
            continue
        if op == "I":
            instructions += 1
            address = addr
            continue
        if address is None:
            raise ValueError("memory access precedes any instruction")
        accesses += 1
        span = range(addr, addr + size)
        if op in ("L", "M"):
            sources = {stores.get(byte) for byte in span}
            sources = {s if s is not None and instructions - s[0] <= WINDOW else None for s in sources}
            if len(sources) > 1:
                alarms.append({"address": addr, "width": size, "instruction": address,
                               "recent_distances": sorted(instructions - s[0] for s in sources if s is not None),
                               "cache": None in sources})
        if op in ("S", "M"):
            store_number += 1
            stores.update(dict.fromkeys(span, (instructions, store_number)))
    if active or starts != 1 or ends != 1 or not instructions or not accesses:
        raise ValueError(f"missing/duplicate region evidence: starts={starts}, ends={ends}, "
                         f"instructions={instructions}, accesses={accesses}")
    return {"instructions": instructions, "accesses": accesses, "alarms": alarms}


def lackey_command(binary, case, logfile, *, arch=None):
    return ["valgrind", *valgrind_host_options(arch), "--tool=lackey", "--trace-mem=yes", "--basic-counts=no",
            f"--log-file={logfile}", str(binary), case]


def bounded_output(value):
    if value is None:
        return None, False
    raw = value if isinstance(value, bytes) else value.encode("utf-8")
    return raw[:OUTPUT_EVIDENCE_BYTES].decode("utf-8", errors="replace"), len(raw) > OUTPUT_EVIDENCE_BYTES


def preserve_failure(logfile, output, case, error, result):
    trace_size = None
    head = tail = ""
    if logfile.exists():
        with logfile.open("rb") as stream:
            stream.seek(0, 2)
            trace_size = stream.tell()
            stream.seek(0)
            head = stream.read(TRACE_EVIDENCE_BYTES).decode("utf-8", errors="replace")
            stream.seek(max(0, trace_size - TRACE_EVIDENCE_BYTES))
            tail = stream.read(TRACE_EVIDENCE_BYTES).decode("utf-8", errors="replace")
    stdout, stdout_truncated = bounded_output(result.stdout if result is not None else getattr(error, "stdout", None))
    stderr, stderr_truncated = bounded_output(result.stderr if result is not None else getattr(error, "stderr", None))
    evidence = {"case": case, "error": bounded_output(str(error))[0], "trace_size_bytes": trace_size,
                "trace_head": head, "trace_tail": tail, "stdout": stdout, "stderr": stderr,
                "stdout_truncated": stdout_truncated, "stderr_truncated": stderr_truncated}
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=output,
                                     prefix=f"lackey-failure-{case}-", suffix=".json", delete=False) as stream:
        json.dump(evidence, stream, indent=2)
        stream.write("\n")


def run(binary, output):
    require_profile_host()
    output.mkdir(parents=True, exist_ok=True)
    results = {}
    for case in ("canary", "short", "nested", "writer"):
        with tempfile.TemporaryDirectory(prefix="jsontext-lackey-") as temp:
            logfile = Path(temp) / "trace"
            command = lackey_command(binary, case, logfile)
            result = None
            try:
                result = subprocess.run(command, check=True, capture_output=True, text=True, timeout=300)
                markers = result.stdout.split()
                if len(markers) != 3 or any(not re.fullmatch(r"[0-9a-f]+", m) for m in markers):
                    raise ValueError(f"{case}: missing marker addresses")
                start, end, source = (int(m, 16) for m in markers)
                if len({start, end, source}) != 3:
                    raise ValueError(f"{case}: marker addresses overlap")
                with logfile.open() as lines:
                    measured = trace(lines, start, end)
                if case == "canary":
                    source_alarms = [a for a in measured["alarms"]
                                     if source <= a["address"] and a["address"] + a["width"] <= source + 8
                                     and len(a["recent_distances"]) >= 2]
                    if not source_alarms:
                        raise ValueError("the split-store canary did not produce a detected load")
                results[case] = measured
                print(f"{case}: {measured['instructions']} instructions, {measured['accesses']} accesses, "
                      f"{len(measured['alarms'])} loads span recent sources")
                for alarm in measured["alarms"][:30]:
                    print(f"  instruction {alarm['instruction']:#x}: {alarm['width']} bytes, "
                          f"store distances {alarm['recent_distances']}, cache={alarm['cache']}")
                if case != "canary" and measured["alarms"]:
                    print(f"::warning::{case}: loads span recent stores; see blocked-loads.json")
            except Exception as error:
                try:
                    preserve_failure(logfile, output, case, error, result)
                except OSError as save_error:
                    print(f"could not preserve Lackey evidence: {save_error}", file=sys.stderr)
                raise
    (output / "blocked-loads.json").write_text(json.dumps(results, indent=2) + "\n")


def selftest():
    expected = ["valgrind", "--tool=lackey", "--trace-mem=yes", "--basic-counts=no",
                "--log-file=trace", "reader", "canary"]
    assert lackey_command("reader", "canary", Path("trace"), arch="x86_64") == expected
    for arch in ("aarch64", "arm64"):
        assert lackey_command("reader", "canary", Path("trace"), arch=arch) == [
            expected[0], "--sim-hints=fallback-llsc", *expected[1:]
        ]
    prefix = [" I 100,1\n"]
    suffix = [" I 200,1\n"]
    def alarms(events):
        return trace(prefix + events + suffix, 0x100, 0x200)["alarms"]
    split = [" I 11,1\n", " S 300,4\n", " I 12,1\n", " S 304,4\n", " I 13,1\n", " L 300,8\n"]
    assert len(alarms(split)) == 1
    assert len(alarms([" I 11,1\n", " S 300,4\n", " S 304,4\n", " I 12,1\n", " L 300,8\n"])) == 1
    assert len(alarms([" I 11,1\n", " S 300,4\n", " I 12,1\n", " L 300,8\n"])) == 1
    assert not alarms([" I 11,1\n", " S 300,8\n", " I 12,1\n", " L 300,8\n"])
    assert not alarms([" I 11,1\n", " S 300,4\n"] + [" I 12,1\n"] * 151 + [" L 300,8\n"])
    assert not alarms([" S 300,8\n", " I 12,1\n", " L 300,8\n"]), "the marker may store"
    modified = [" I 11,1\n", " S 300,4\n", " I 12,1\n", " M 300,8\n", " I 13,1\n", " L 300,8\n"]
    assert len(alarms(modified)) == 1, "a modify loads before it stores"
    try:
        trace(prefix + [" I 11,1\n", " L 300,8\n"], 0x100, 0x200)
    except ValueError:
        pass
    else:
        raise ValueError("accepted a missing end marker")
    from unittest.mock import patch

    with tempfile.TemporaryDirectory(prefix="jsontext-lackey-test-") as temp:
        output = Path(temp) / "results"
        data = b"h" * TRACE_EVIDENCE_BYTES + b"middle" + b"t" * TRACE_EVIDENCE_BYTES

        def timeout(cmd, *, timeout, **kwargs):
            assert timeout == 300
            logfile = Path(next(arg.split("=", 1)[1] for arg in cmd if arg.startswith("--log-file=")))
            logfile.write_bytes(data)
            raise subprocess.TimeoutExpired(cmd, timeout, output=b"100 200 300\n", stderr=b"timeout")

        with patch("platform.machine", return_value="x86_64"), patch.object(subprocess, "run", timeout):
            try:
                run(Path("reader"), output)
            except subprocess.TimeoutExpired:
                pass
            else:
                raise ValueError("accepted a timed-out trace")
        failures = list(output.glob("lackey-failure-canary-*.json"))
        assert len(failures) == 1
        evidence = json.loads(failures[0].read_text())
        assert evidence["trace_size_bytes"] == len(data)
        assert evidence["trace_head"] == "h" * TRACE_EVIDENCE_BYTES
        assert evidence["trace_tail"] == "t" * TRACE_EVIDENCE_BYTES
        assert evidence["stdout"] == "100 200 300\n" and evidence["stderr"] == "timeout"
    print("blocked-load checker self-test passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--output", type=Path, default=Path("cost-results"))
    args = parser.parse_args()
    try:
        if args.selftest:
            selftest()
        elif args.binary:
            run(args.binary.resolve(), args.output.resolve())
        else:
            parser.error("give --selftest or --binary")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"blocked loads: {error}")
