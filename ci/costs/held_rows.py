#!/usr/bin/env python3
"""Count public jsontext operations under Valgrind Callgrind and gate regressions."""

import argparse
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from profile_guard import guard_reader_profile, valgrind_host_options

CALIBRATION_ORDER = ("cal_short", "cal_long", "cal_short_again", "cal_alloc_canary")
DEFAULT_PR_LIMIT = 1.0
DEFAULT_RELEASE_LIMIT = 2.0
VALID_ARCHES = {"x86_64", "x86_64-v3", "aarch64", "*"}
ARCH_ALIASES = {
    "x86-64": "x86_64",
    "x86_64": "x86_64",
    "x86-64-v3": "x86_64-v3",
    "x86_64-v3": "x86_64-v3",
    "arm64": "aarch64",
    "aarch64": "aarch64",
    "*": "*",
}
ALLOC_EXACT = {
    "malloc",
    "calloc",
    "realloc",
    "posix_memalign",
    "aligned_alloc",
    "memalign",
    "valloc",
    "pvalloc",
    "__libc_malloc",
    "__libc_calloc",
    "__libc_realloc",
    "__rust_alloc",
    "__rust_alloc_zeroed",
    "__rust_realloc",
    "__rdl_alloc",
    "__rdl_alloc_zeroed",
    "__rdl_realloc",
}
ALLOC_SUBSTRINGS = (
    "alloc::alloc::alloc",
    "alloc::alloc::alloc_zeroed",
    "alloc::alloc::realloc",
    "alloc::alloc::exchange_malloc",
    "std::alloc::System::alloc",
    "std::alloc::System::alloc_zeroed",
    "std::alloc::System::realloc",
)
SYMBOL_RE = re.compile(r"^(?:c?fn)=\((\d+)\)(?:\s+(.+))?$")


def fail(message):
    raise ValueError(message)


def normalize_arch(value):
    key = str(value).strip().lower()
    if key not in ARCH_ALIASES:
        fail(f"unsupported arch {value!r}; expected one of {sorted(VALID_ARCHES)}")
    return ARCH_ALIASES[key]


def callgrind_command(binary, directory, *, arch=None):
    return [
        "valgrind",
        *valgrind_host_options(arch),
        "--tool=callgrind",
        "--collect-atstart=no",
        "--toggle-collect=*jsontext_held_measure*",
        "--dump-before=*jsontext_held_boundary*",
        f"--callgrind-out-file={directory}/callgrind.out.%p",
        str(binary),
    ]


def parse_ir(text):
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


def check_final_profile(path):
    text = path.read_text(encoding="utf-8")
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
    for value in re.findall(rf"^[ \t]*(?:{positions}[ \t]+)+([0-9]+)[ \t]*$", text, re.M):
        if int(value) != 0:
            fail("final Callgrind profile has leftover Ir in cost lines")


def is_alloc_symbol(name):
    stripped = name.strip()
    base = stripped.split("@", 1)[0].split("'", 1)[0]
    if base in ALLOC_EXACT:
        return True
    return any(marker in stripped for marker in ALLOC_SUBSTRINGS)


def count_allocations(lines, label):
    """Count top-level heap allocation calls entered from non-allocator functions."""
    names = {}
    for line in lines:
        match = SYMBOL_RE.match(line)
        if match and match.group(2):
            ident, name = match.groups()
            if ident in names and names[ident] != name:
                fail(f"{label}: ambiguous Callgrind function id {ident}")
            names[ident] = name

    current = None
    callee = None
    allocs = 0
    for line in lines:
        if line.startswith(("fn=", "cfn=")):
            match = SYMBOL_RE.match(line)
            name = names.get(match.group(1)) if match else line.split("=", 1)[1]
            if name is None:
                fail(f"{label}: unresolved Callgrind function id {match.group(1)}")
            if line.startswith("fn="):
                current, callee = name, None
            else:
                callee = name
        elif line.startswith("calls="):
            if callee is None:
                fail(f"{label}: Callgrind call without a callee")
            fields = line.split("=", 1)[1].split()
            if not fields or not fields[0].isdecimal():
                fail(f"{label}: malformed Callgrind calls line: {line}")
            call_count = int(fields[0])
            if call_count > 0 and is_alloc_symbol(callee) and (
                current is None or not is_alloc_symbol(current)
            ):
                allocs += call_count
            callee = None
    return allocs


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
        fail(
            f"expected {len(rows)} ordered dumps and one final file; "
            f"got {len(parts)} and {len(finals)}"
        )
    if any(pid != finals[0][0] for pid, _ in parts.values()):
        fail("profile dumps and final file have different process IDs")
    check_final_profile(finals[0][1])

    for i, row in enumerate(rows):
        if row.get("index") != i:
            fail("row output is missing, duplicated, or out of order")
        dump_path = parts[i + 1][1]
        text = dump_path.read_text(encoding="utf-8")
        lines = text.splitlines()
        ir = parse_ir(text)
        guard_reader_profile(lines, f"{row.get('name', i)} ({dump_path.name})")
        allocs = count_allocations(lines, f"{row.get('name', i)} ({dump_path.name})")
        row["ir"] = ir
        row["allocs"] = allocs


def validate_calibration_and_extract(rows):
    if len(rows) <= len(CALIBRATION_ORDER):
        fail("missing held rows behind calibration rows")
    cal = rows[: len(CALIBRATION_ORDER)]
    names = tuple(row.get("name") for row in cal)
    if names != CALIBRATION_ORDER or any(row.get("class") != "calibration" for row in cal):
        fail(f"calibration rows are missing or out of order: {names}")
    short_a, long_run, short_b, canary = cal
    if short_a["ir"] != short_b["ir"] or long_run["ir"] <= 3 * short_a["ir"]:
        fail(
            "calibration counts are cumulative, missing, or indistinguishable: "
            f"{short_a['ir']}, {long_run['ir']}, {short_b['ir']}"
        )
    if canary["allocs"] < 1:
        fail("allocation canary observed 0 heap allocations in Callgrind")

    held = {}
    for row in rows[len(CALIBRATION_ORDER) :]:
        if row.get("class") != "held":
            fail(f"unexpected row class {row.get('class')!r} for {row.get('name')!r}")
        name = row.get("name")
        if not isinstance(name, str) or not name or name in held:
            fail(f"missing or duplicate row name {name!r}")
        if not isinstance(row.get("ir"), int) or row["ir"] <= 0:
            fail(f"invalid instruction count for {name}")
        if not isinstance(row.get("allocs"), int) or row["allocs"] < 0:
            fail(f"invalid allocation count for {name}")
        held[name] = {
            "ir": row["ir"],
            "allocs": row["allocs"],
            "bytes": row.get("bytes", 0),
            "items": row.get("items", 0),
            "digest": row.get("digest", 0),
        }
    return {
        "calibration": {
            row["name"]: {"ir": row["ir"], "allocs": row["allocs"]} for row in cal
        },
        "rows": held,
    }


def measure_binary(binary, output, *, target_label=None, git_sha=""):
    output.mkdir(parents=True, exist_ok=True)
    host_arch = platform.machine()
    label = normalize_arch(target_label or host_arch)
    with tempfile.TemporaryDirectory(prefix="jsontext-held-cg-") as temp:
        directory = Path(temp)
        try:
            case_output = output / "cases.jsonl"
            log = output / "callgrind.log"
            cmd = callgrind_command(binary, directory, arch=host_arch)
            with case_output.open("w", encoding="utf-8") as stdout, log.open(
                "w", encoding="utf-8"
            ) as stderr:
                subprocess.run(cmd, stdout=stdout, stderr=stderr, check=True, timeout=2400)
            rows = [
                json.loads(line)
                for line in case_output.read_text(encoding="utf-8").splitlines()
                if line.strip()
            ]
            read_profiles(directory, rows)
            extracted = validate_calibration_and_extract(rows)
            result = {
                "target": label,
                "host_arch": host_arch,
                "git_sha": git_sha,
                **extracted,
            }
            (output / "held-counts.json").write_text(
                json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8"
            )
            return result
        except Exception:
            try:
                destination = Path(
                    tempfile.mkdtemp(prefix="callgrind-failure-profiles-", dir=output)
                )
                shutil.copytree(directory, destination, dirs_exist_ok=True)
                print(f"preserved Callgrind profiles in {destination}", file=sys.stderr)
            except OSError as error:
                print(f"could not preserve Callgrind profiles: {error}", file=sys.stderr)
            raise


def load_allowed(path):
    if path is None or not path.exists():
        return {}
    with path.open("rb") as stream:
        data = tomllib.load(stream)
    entries = data.get("allow", [])
    if not isinstance(entries, list):
        fail("allowed.toml: 'allow' must be an array of tables")
    table = {}
    for index, entry in enumerate(entries):
        if not isinstance(entry, dict):
            fail(f"allowed.toml: allow[{index}] must be a table")
        row = entry.get("row")
        arch = entry.get("arch")
        percent = entry.get("percent")
        reason = entry.get("reason")
        if not isinstance(row, str) or not row.strip():
            fail(f"allowed.toml: allow[{index}] has missing row")
        if not isinstance(arch, str) or not arch.strip():
            fail(f"allowed.toml: allow[{index}] has missing arch")
        norm_arch = normalize_arch(arch)
        if (
            isinstance(percent, bool)
            or not isinstance(percent, (int, float))
            or not math.isfinite(percent)
            or percent <= 0
        ):
            fail(f"allowed.toml: allow[{index}] percent must be a finite positive number")
        if not isinstance(reason, str) or len(reason.strip()) < 8:
            fail(f"allowed.toml: allow[{index}] reason must be a clear sentence")
        key = (row.strip(), norm_arch)
        if key in table:
            fail(f"allowed.toml: duplicate entry for {key}")
        table[key] = {"percent": float(percent), "reason": reason.strip()}
    return table


def allowed_entry(row, target, allowed):
    return allowed.get((row, target)) or allowed.get((row, "*"))


def evaluate(
    head,
    base,
    *,
    release=None,
    allowed=None,
    pr_limit=DEFAULT_PR_LIMIT,
    release_limit=DEFAULT_RELEASE_LIMIT,
    base_note="",
    release_note="",
):
    allowed = allowed or {}
    target = normalize_arch(head["target"])
    head_rows = head["rows"]
    base_rows = base["rows"] if base else None
    rel_rows = release["rows"] if release else None

    failures = []
    if base_rows is not None:
        for name in sorted(set(base_rows) - set(head_rows)):
            failures.append(f"{name}: row disappeared relative to base")
    if rel_rows is not None:
        for name in sorted(set(rel_rows) - set(head_rows)):
            failures.append(f"{name}: row disappeared relative to release")

    all_names = sorted(
        set(head_rows)
        | (set(base_rows) if base_rows is not None else set())
        | (set(rel_rows) if rel_rows is not None else set())
    )

    table_rows = []
    for name in all_names:
        h = head_rows.get(name)
        b = base_rows.get(name) if base_rows is not None else None
        r = rel_rows.get(name) if rel_rows is not None else None
        allow = allowed_entry(name, target, allowed)
        row_pr_limit = allow["percent"] if allow else float(pr_limit)
        row_rel_limit = max(float(release_limit), allow["percent"]) if allow else float(release_limit)
        row_errors = []

        if h is None:
            row_errors.append("disappeared")
            table_rows.append(
                {
                    "row": name,
                    "base_ir": b["ir"] if b else None,
                    "head_ir": None,
                    "pr_pct": None,
                    "release_ir": r["ir"] if r else None,
                    "release_pct": None,
                    "allocs": None,
                    "pr_limit": row_pr_limit,
                    "release_limit": row_rel_limit,
                    "allowed_reason": allow["reason"] if allow else None,
                    "status": "FAIL (disappeared)",
                }
            )
            continue

        if h["allocs"] > 0:
            msg = f"{name}: observed {h['allocs']} heap allocation(s) (limit 0)"
            failures.append(msg)
            row_errors.append(f"{h['allocs']} alloc")

        pr_pct = None
        if b is not None:
            pr_pct = (h["ir"] - b["ir"]) / b["ir"] * 100.0
            if pr_pct > row_pr_limit:
                msg = f"{name}: PR delta {pr_pct:+.2f}% exceeds +{row_pr_limit:.2f}%"
                failures.append(msg)
                row_errors.append(f"PR {pr_pct:+.2f}%")

        rel_pct = None
        if r is not None:
            rel_pct = (h["ir"] - r["ir"]) / r["ir"] * 100.0
            if rel_pct > row_rel_limit:
                msg = f"{name}: release delta {rel_pct:+.2f}% exceeds +{row_rel_limit:.2f}%"
                failures.append(msg)
                row_errors.append(f"rel {rel_pct:+.2f}%")

        if row_errors:
            status = "FAIL (" + ", ".join(row_errors) + ")"
        elif allow:
            status = f"OK (allowed +{row_pr_limit:.2f}%)"
        else:
            status = "OK"

        table_rows.append(
            {
                "row": name,
                "base_ir": b["ir"] if b else None,
                "head_ir": h["ir"],
                "pr_pct": pr_pct,
                "release_ir": r["ir"] if r else None,
                "release_pct": rel_pct,
                "allocs": h["allocs"],
                "pr_limit": row_pr_limit,
                "release_limit": row_rel_limit,
                "allowed_reason": allow["reason"] if allow else None,
                "status": status,
            }
        )

    return {
        "ok": not failures,
        "target": target,
        "head_sha": head.get("git_sha", ""),
        "base_sha": base.get("git_sha", "") if base else "",
        "release_sha": release.get("git_sha", "") if release else "",
        "base_note": base_note,
        "release_note": release_note,
        "pr_limit": float(pr_limit),
        "release_limit": float(release_limit),
        "failures": failures,
        "rows": table_rows,
    }


def format_markdown(verdict):
    lines = [
        f"## Counted-row regression gate (`{verdict['target']}`)",
        "",
        f"- **Result:** {'PASS' if verdict['ok'] else 'FAIL'}",
        f"- **Head:** `{verdict['head_sha'] or 'local'}`",
    ]
    if verdict["base_sha"]:
        lines.append(
            f"- **Base:** `{verdict['base_sha']}` (PR limit `+{verdict['pr_limit']:.2f}%`)"
        )
    elif verdict["base_note"]:
        lines.append(f"- **Base:** {verdict['base_note']}")
    if verdict["release_sha"]:
        lines.append(
            f"- **Release:** `{verdict['release_sha']}` (release limit `+{verdict['release_limit']:.2f}%`)"
        )
    elif verdict["release_note"]:
        lines.append(f"- **Release:** {verdict['release_note']}")
    lines += [
        "",
        "| Row | Base Ir | Head Ir | PR % | Release Ir | Rel % | Allocs | Limit | Status |",
        "|---|---:|---:|---:|---:|---:|---:|---:|---|",
    ]

    def fmt_int(value):
        return "-" if value is None else f"{value:,}"

    def fmt_pct(value):
        return "-" if value is None else f"{value:+.2f}%"

    for row in verdict["rows"]:
        lines.append(
            f"| `{row['row']}` | {fmt_int(row['base_ir'])} | {fmt_int(row['head_ir'])} | "
            f"{fmt_pct(row['pr_pct'])} | {fmt_int(row['release_ir'])} | "
            f"{fmt_pct(row['release_pct'])} | {fmt_int(row['allocs'])} | "
            f"+{row['pr_limit']:.2f}% | {row['status']} |"
        )
    if verdict["failures"]:
        lines += ["", "### Failures", ""]
        for item in verdict["failures"]:
            lines.append(f"- {item}")
    return "\n".join(lines) + "\n"


def git(repo, *args, check=True):
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=check
    )


def has_held_rows(repo, ref):
    return git(repo, "cat-file", "-e", f"{ref}:ci/costs/src/bin/held_rows.rs", check=False).returncode == 0


def latest_release_tag(repo, ref):
    res = git(repo, "tag", "--merged", ref, "--sort=-v:refname", "v*", check=False)
    if res.returncode != 0:
        return None
    tags = [line.strip() for line in res.stdout.splitlines() if line.strip()]
    return tags[0] if tags else None


def archive_and_build(repo, ref, workdir, target_dir, *, seed_lock=None):
    src = workdir / "src"
    src.mkdir(parents=True, exist_ok=True)
    archive = subprocess.run(
        ["git", "-C", str(repo), "archive", "--format=tar", ref],
        capture_output=True,
        check=True,
    ).stdout
    subprocess.run(["tar", "-xf", "-", "-C", str(src)], input=archive, check=True)
    lock_dst = src / "ci" / "costs" / "Cargo.lock"
    if seed_lock is not None and seed_lock.is_file():
        shutil.copy2(seed_lock, lock_dst)
    env = dict(os.environ)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--manifest-path",
            str(src / "ci" / "costs" / "Cargo.toml"),
            "--bin",
            "held-rows",
        ],
        env=env,
        check=True,
    )
    binary = target_dir / "release" / "held-rows"
    if not binary.is_file():
        fail(f"expected built binary at {binary}")
    return binary, lock_dst


def run_ci(args):
    repo = args.repo.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    allowed = load_allowed(args.allowed.resolve() if args.allowed else None)
    target = normalize_arch(args.target_label or platform.machine())

    head_sha = git(repo, "rev-parse", args.head_ref).stdout.strip()
    base_sha = None
    base_note = ""
    if args.base_ref and set(args.base_ref) != {"0"}:
        res = git(repo, "rev-parse", "--verify", f"{args.base_ref}^{{commit}}", check=False)
        if res.returncode == 0:
            candidate = res.stdout.strip()
            if candidate == head_sha:
                base_note = f"base equals head ({head_sha[:12]}); running head-only check"
            elif has_held_rows(repo, candidate):
                base_sha = candidate
            else:
                base_note = f"base {candidate[:12]} has no held-rows binary yet; running head-only check"
        else:
            base_note = f"base ref {args.base_ref!r} is not present locally; running head-only check"
    else:
        base_note = "no base ref provided; running head-only check"

    rel_tag = args.release_tag or latest_release_tag(repo, base_sha or head_sha)
    rel_sha = None
    release_note = ""
    if not rel_tag:
        release_note = "no release tag yet"
    else:
        res = git(repo, "rev-parse", "--verify", f"{rel_tag}^{{commit}}", check=False)
        if res.returncode != 0:
            release_note = f"release tag {rel_tag} could not be resolved"
        elif has_held_rows(repo, rel_tag):
            rel_sha = res.stdout.strip()
        else:
            release_note = f"release tag {rel_tag} has no held-rows binary yet"

    if base_note:
        print(f"held-rows: {base_note}")
    if release_note:
        print(f"held-rows: {release_note}")

    with tempfile.TemporaryDirectory(prefix="jsontext-held-build-") as temp:
        root = Path(temp)
        head_bin, head_lock = archive_and_build(repo, head_sha, root / "head", root / "target-head")
        head_data = measure_binary(
            head_bin, output / "head", target_label=target, git_sha=head_sha
        )

        base_data = None
        if base_sha:
            base_bin, _ = archive_and_build(
                repo, base_sha, root / "base", root / "target-base", seed_lock=head_lock
            )
            base_data = measure_binary(
                base_bin, output / "base", target_label=target, git_sha=base_sha
            )

        rel_data = None
        if rel_sha:
            rel_bin, _ = archive_and_build(
                repo, rel_sha, root / "release", root / "target-release", seed_lock=head_lock
            )
            rel_data = measure_binary(
                rel_bin,
                output / "release",
                target_label=target,
                git_sha=f"{rel_tag} ({rel_sha[:12]})",
            )

    verdict = evaluate(
        head_data,
        base_data,
        release=rel_data,
        allowed=allowed,
        pr_limit=args.pr_limit,
        release_limit=args.release_limit,
        base_note=base_note,
        release_note=release_note,
    )
    md = format_markdown(verdict)
    (output / "summary.md").write_text(md, encoding="utf-8")
    (output / "verdict.json").write_text(
        json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(md)
    if not verdict["ok"]:
        fail("; ".join(verdict["failures"]))


def selftest():
    # 1. Command generation on x86_64 and aarch64
    x86_cmd = callgrind_command(Path("held-rows"), Path("prof"), arch="x86_64")
    assert x86_cmd[0] == "valgrind" and "--sim-hints=fallback-llsc" not in x86_cmd
    for arm in ("aarch64", "arm64"):
        arm_cmd = callgrind_command(Path("held-rows"), Path("prof"), arch=arm)
        assert arm_cmd[1] == "--sim-hints=fallback-llsc"

    # 2. Allocation counter: direct, wrapped (no double count), versioned, and zero
    clean_lines = [
        "events: Ir",
        "fn=(1) held_rows::run_workload",
        "10 500",
        "cfn=(2) jsontext::Cursor::text",
        "calls=10 1",
        "10 400",
        "summary: 900",
        "totals: 900",
    ]
    assert count_allocations(clean_lines, "clean") == 0

    wrapped_alloc = [
        "events: Ir",
        "fn=(1) held_rows::run_workload",
        "cfn=(2) __rust_alloc",
        "calls=1 10",
        "10 50",
        "fn=(2)",
        "cfn=(3) malloc@GLIBC_2.2.5",
        "calls=1 20",
        "20 40",
        "summary: 90",
        "totals: 90",
    ]
    assert count_allocations(wrapped_alloc, "wrapped") == 1

    inlined_alloc = [
        "events: Ir",
        "fn=(1) alloc::raw_vec::RawVec::grow_one",
        "cob=(2) /usr/lib/libc.so.6",
        "cfi=(3) malloc.c",
        "cfn=(2) posix_memalign",
        "cob=(2)",
        "calls=2 15",
        "15 80",
        "summary: 80",
        "totals: 80",
    ]
    assert count_allocations(inlined_alloc, "inlined") == 2

    # 3. Profile reading + calibration + canary checks
    def profile(ir, extra=""):
        return f"events: Ir\n{extra}summary: {ir}\ntotals: {ir}\n"

    def rejected(action, label):
        try:
            action()
        except ValueError:
            return
        fail(f"accepted {label}")

    with tempfile.TemporaryDirectory(prefix="jsontext-held-test-") as temp:
        root = Path(temp)
        good_dir = root / "good"
        good_dir.mkdir()
        (good_dir / "callgrind.out.77").write_text(profile(0), encoding="utf-8")
        (good_dir / "callgrind.out.77.1").write_text(profile(100), encoding="utf-8")
        (good_dir / "callgrind.out.77.2").write_text(profile(900), encoding="utf-8")
        (good_dir / "callgrind.out.77.3").write_text(profile(100), encoding="utf-8")
        (good_dir / "callgrind.out.77.4").write_text(
            profile(250, "fn=(1) canary\ncfn=(2) malloc\ncalls=1 1\n1 100\n"),
            encoding="utf-8",
        )
        (good_dir / "callgrind.out.77.5").write_text(profile(10000), encoding="utf-8")
        rows = [
            {"index": 0, "name": "cal_short", "class": "calibration"},
            {"index": 1, "name": "cal_long", "class": "calibration"},
            {"index": 2, "name": "cal_short_again", "class": "calibration"},
            {"index": 3, "name": "cal_alloc_canary", "class": "calibration"},
            {"index": 4, "name": "read_pass", "class": "held", "bytes": 1000, "items": 4, "digest": 1},
        ]
        read_profiles(good_dir, rows)
        extracted = validate_calibration_and_extract(rows)
        assert extracted["calibration"]["cal_alloc_canary"]["allocs"] == 1
        assert extracted["rows"]["read_pass"] == {
            "ir": 10000,
            "allocs": 0,
            "bytes": 1000,
            "items": 4,
            "digest": 1,
        }

        # Reject silent allocation canary
        bad_canary = [dict(r) for r in rows]
        bad_canary[3]["allocs"] = 0
        rejected(lambda: validate_calibration_and_extract(bad_canary), "0-alloc canary")

        # 4. Gate tests: PR +1%, release +2%, allocs > 0, disappearing row, allowed.toml
        base = {
            "target": "x86_64",
            "git_sha": "base1111",
            "rows": {
                "read_pass": {"ir": 10000, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        release = {
            "target": "x86_64",
            "git_sha": "v0.1.0",
            "rows": {
                "read_pass": {"ir": 10000, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }

        # Exact +1.00% passes
        head_ok = {
            "target": "x86_64",
            "git_sha": "head2222",
            "rows": {
                "read_pass": {"ir": 10100, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        v_ok = evaluate(head_ok, base, release=release)
        assert v_ok["ok"], v_ok

        # Red test 1a: +1.01% vs base fails
        head_slow = {
            "target": "x86_64",
            "git_sha": "head2222",
            "rows": {
                "read_pass": {"ir": 10101, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        v_slow = evaluate(head_slow, base, release=release)
        assert not v_slow["ok"] and any("PR delta +1.01%" in f for f in v_slow["failures"]), v_slow

        # Red test 1b: +0.5% vs base but +2.01% vs release fails
        base_drifted = {
            "target": "x86_64",
            "git_sha": "base1111",
            "rows": {
                "read_pass": {"ir": 10160, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        head_drifted = {
            "target": "x86_64",
            "git_sha": "head2222",
            "rows": {
                "read_pass": {"ir": 10201, "allocs": 0},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        v_rel = evaluate(head_drifted, base_drifted, release=release)
        assert not v_rel["ok"] and any("release delta +2.01%" in f for f in v_rel["failures"]), v_rel

        # allowed.toml permits deliberate +1.5% on matching arch only
        allow_path = root / "allowed.toml"
        allow_path.write_text(
            '[[allow]]\nrow = "read_pass"\narch = "x86_64"\npercent = 2.5\n'
            'reason = "Intentional validation check added for strict UTF-8 handling."\n',
            encoding="utf-8",
        )
        allowed = load_allowed(allow_path)
        assert evaluate(head_drifted, base_drifted, release=release, allowed=allowed)["ok"]
        head_arm = dict(head_slow, target="aarch64")
        assert not evaluate(head_arm, base, release=release, allowed=allowed)["ok"]

        # Red test 2: 1 heap allocation fails even with allowed.toml
        head_alloc = {
            "target": "x86_64",
            "git_sha": "head2222",
            "rows": {
                "read_pass": {"ir": 10000, "allocs": 1},
                "write_plain": {"ir": 5000, "allocs": 0},
            },
        }
        v_alloc = evaluate(head_alloc, base, release=release, allowed=allowed)
        assert not v_alloc["ok"] and any("1 heap allocation" in f for f in v_alloc["failures"]), v_alloc

        # Red test 3: disappearing row fails (vs base and vs release) even with allowed.toml
        head_missing = {
            "target": "x86_64",
            "git_sha": "head2222",
            "rows": {"write_plain": {"ir": 5000, "allocs": 0}},
        }
        v_missing = evaluate(head_missing, base, release=release, allowed=allowed)
        assert not v_missing["ok"] and any("disappeared" in f for f in v_missing["failures"]), v_missing

        # Graceful missing release note
        v_no_rel = evaluate(head_ok, base, release=None, release_note="no release tag yet")
        assert v_no_rel["ok"] and "no release tag yet" in format_markdown(v_no_rel)

        # Malformed allowed.toml entries rejected
        for bad_toml in (
            '[[allow]]\nrow = ""\narch = "x86_64"\npercent = 1.5\nreason = "Valid reason here."\n',
            '[[allow]]\nrow = "r"\narch = "mips"\npercent = 1.5\nreason = "Valid reason here."\n',
            '[[allow]]\nrow = "r"\narch = "x86_64"\npercent = 0\nreason = "Valid reason here."\n',
            '[[allow]]\nrow = "r"\narch = "x86_64"\npercent = 1.5\nreason = "short"\n',
        ):
            bad_path = root / "bad.toml"
            bad_path.write_text(bad_toml, encoding="utf-8")
            rejected(lambda: load_allowed(bad_path), f"malformed allowed.toml: {bad_toml!r}")

        # Checked-in allowed.toml parses cleanly
        checked_in = Path(__file__).resolve().parent / "allowed.toml"
        assert load_allowed(checked_in) == {}

    print("held-rows gate self-test passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--selftest", action="store_true")
    sub = parser.add_subparsers(dest="command")

    p_meas = sub.add_parser("measure")
    p_meas.add_argument("--binary", type=Path, required=True)
    p_meas.add_argument("--output", type=Path, required=True)
    p_meas.add_argument("--target-label", default=None)
    p_meas.add_argument("--git-sha", default="")

    p_cmp = sub.add_parser("compare")
    p_cmp.add_argument("--head", type=Path, required=True)
    p_cmp.add_argument("--base", type=Path, default=None)
    p_cmp.add_argument("--release", type=Path, default=None)
    p_cmp.add_argument("--allowed", type=Path, default=None)
    p_cmp.add_argument("--pr-limit", type=float, default=DEFAULT_PR_LIMIT)
    p_cmp.add_argument("--release-limit", type=float, default=DEFAULT_RELEASE_LIMIT)
    p_cmp.add_argument("--base-note", default="")
    p_cmp.add_argument("--release-note", default="")
    p_cmp.add_argument("--out-md", type=Path, required=True)
    p_cmp.add_argument("--out-json", type=Path, required=True)

    p_ci = sub.add_parser("run-ci")
    p_ci.add_argument("--repo", type=Path, required=True)
    p_ci.add_argument("--head-ref", default="HEAD")
    p_ci.add_argument("--base-ref", default="")
    p_ci.add_argument("--release-tag", default="")
    p_ci.add_argument("--target-label", default=None)
    p_ci.add_argument("--allowed", type=Path, default=None)
    p_ci.add_argument("--pr-limit", type=float, default=DEFAULT_PR_LIMIT)
    p_ci.add_argument("--release-limit", type=float, default=DEFAULT_RELEASE_LIMIT)
    p_ci.add_argument("--output", type=Path, required=True)

    args = parser.parse_args()
    try:
        if args.selftest:
            selftest()
        elif args.command == "measure":
            measure_binary(
                args.binary.resolve(),
                args.output.resolve(),
                target_label=args.target_label,
                git_sha=args.git_sha,
            )
        elif args.command == "compare":
            head = json.loads(args.head.read_text(encoding="utf-8"))
            base = json.loads(args.base.read_text(encoding="utf-8")) if args.base else None
            rel = json.loads(args.release.read_text(encoding="utf-8")) if args.release else None
            allowed = load_allowed(args.allowed.resolve() if args.allowed else None)
            verdict = evaluate(
                head,
                base,
                release=rel,
                allowed=allowed,
                pr_limit=args.pr_limit,
                release_limit=args.release_limit,
                base_note=args.base_note,
                release_note=args.release_note,
            )
            args.out_md.parent.mkdir(parents=True, exist_ok=True)
            args.out_md.write_text(format_markdown(verdict), encoding="utf-8")
            args.out_json.parent.mkdir(parents=True, exist_ok=True)
            args.out_json.write_text(
                json.dumps(verdict, indent=2, sort_keys=True) + "\n", encoding="utf-8"
            )
            if not verdict["ok"]:
                fail("; ".join(verdict["failures"]))
        elif args.command == "run-ci":
            run_ci(args)
        else:
            parser.error("give --selftest, measure, compare, or run-ci")
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(f"held-rows: {error}")


if __name__ == "__main__":
    main()
