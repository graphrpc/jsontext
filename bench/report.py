#!/usr/bin/env python3
"""Build a report from complete, independent job artifacts."""

import argparse
import json
import math
import sys
from collections import Counter
from pathlib import Path

from run import build_groups, quantiles

def expected_cells():
    return {f"{row}|{shape}|{who}" for _, shape, contenders in build_groups()
            for row, who in contenders}


def read_results(raw):
    timings, counts = [], []
    errors = []
    for path in sorted(raw.rglob("*.json")):
        try:
            value = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError) as error:
            errors.append(f"cannot read {path}: {error}")
            continue
        if not isinstance(value, dict):
            errors.append(f"{path}: expected a JSON object")
            continue
        if value.get("kind") in ("timing", "callgrind"):
            value["_path"] = path
            (timings if value["kind"] == "timing" else counts).append(value)
    return timings, counts, errors


def baseline(cells, row, shape, who="jsontext"):
    if row.startswith("hostile-"):
        base_shape = f"{row}-ordinary"
        return cells.get(f"{row}|{base_shape}|jsontext"), "ordinary input"
    if row == "tape":
        label = "simd-json-copy tape (no duplicate-name check, in-place strings, reused tape)"
        return cells.get(f"tape|{shape}|simd-json-copy"), label
    base_who = "serde_json"
    base_row = {"all-by-table": "all-texts", "few-100": "few", "pass": "check"}.get(row, row)
    label = f"{base_who} IgnoredAny (different validation)" if row in ("check", "pass") else base_who
    return cells.get(f"{base_row}|{shape}|{base_who}"), label


def different_validation(row, competitor):
    return row in ("check", "pass", "tape") and competitor in (
        "serde_json",
        "sonic-rs",
        "simd-json-copy",
        "simd-json-nocopy",
    )


def competitors(cells, row, shape):
    if row == "tape":
        return [
            (who, cells.get(f"tape|{shape}|{who}"))
            for who in ("simd-json-copy", "simd-json-nocopy")
        ]
    base_row = {"all-by-table": "all-texts", "few-100": "few", "pass": "check"}.get(row, row)
    return [
        (who, cells.get(f"{base_row}|{shape}|{who}"))
        for who in ("serde_json", "sonic-rs", "simd-json-copy", "simd-json-nocopy")
    ]


def valid_machine(machine, expected_head, errors, label):
    for key in ("arch", "build", "slot", "cpu_model", "vector_features", "l2_per_core", "git_sha"):
        if key not in machine:
            errors.append(f"{label}: missing machine field {key}")
    sha = machine.get("git_sha", "")
    if not sha or not expected_head.startswith(sha):
        errors.append(f"{label}: head {sha!r} does not match {expected_head}")


def validate(timings, counts, raw, expected_head):
    errors = []
    expected = expected_cells()
    expected_jobs = {(arch, f"{prefix}{i}", build)
                     for arch, prefix, size in (("x86_64", "x", 8), ("aarch64", "a", 4))
                     for i in range(1, size + 1)
                     for build in ("default", "native")}
    seen_jobs = set()
    for job in timings:
        machine = job.get("machine", {})
        label = str(job["_path"])
        valid_machine(machine, expected_head, errors, label)
        job_id = (machine.get("arch"), machine.get("slot"), machine.get("build"))
        if job_id in seen_jobs:
            errors.append(f"{label}: duplicate timing job {job_id}")
        seen_jobs.add(job_id)
        cells = job.get("cells", {})
        if set(cells) != expected:
            errors.append(f"{label}: missing {len(expected - set(cells))} and extra "
                          f"{len(set(cells) - expected)} cells")
        if job.get("runs_per_cell", 0) < 40 or job.get("warmup_ms", 0) < 15 or job.get("measure_ms", 0) < 30:
            errors.append(f"{label}: insufficient starts, warmup, or timing")
        if len(job.get("check_probes", [])) != 5:
            errors.append(f"{label}: missing check probes")
        for key, cell in cells.items():
            samples = cell.get("samples_ns", [])
            if len(samples) < 40 or cell.get("runs") != len(samples) or len(cell.get("sums", [])) != len(samples):
                errors.append(f"{label}: {key} has incomplete samples")
                continue
            if any(not isinstance(x, (int, float)) or not math.isfinite(x) or x <= 0 for x in samples):
                errors.append(f"{label}: {key} has invalid timing")
                continue
            q1, median, q3 = quantiles(samples)
            if any(abs(cell.get(field, -1) - actual) > 0.00011 for field, actual in
                   (("q1_ns", q1), ("median_ns", median), ("q3_ns", q3))):
                errors.append(f"{label}: {key} summary differs from raw samples")
            if cell.get("bytes_per_msg", 0) <= 0:
                errors.append(f"{label}: {key} has no bytes")
        starts = job.get("starts", [])
        if len(starts) != len(expected) * job.get("runs_per_cell", 0):
            errors.append(f"{label}: missing start records")
        start_counts = Counter(f"{s.get('row')}|{s.get('shape')}|{s.get('who')}" for s in starts)
        if any(start_counts.get(key) != job.get("runs_per_cell") for key in expected):
            errors.append(f"{label}: incomplete start records by cell")
        if len({s.get("index") for s in starts}) != len(starts):
            errors.append(f"{label}: duplicate start index")
    for job_id in sorted(expected_jobs - seen_jobs):
        errors.append(f"missing timing job: {job_id}")
    for job_id in sorted(seen_jobs - expected_jobs):
        errors.append(f"unexpected timing job: {job_id}")

    seen_counts = set()
    for job in counts:
        machine = job.get("machine", {})
        label = str(job["_path"])
        valid_machine(machine, expected_head, errors, label)
        job_id = (machine.get("arch"), machine.get("build"))
        if job_id in seen_counts:
            errors.append(f"{label}: duplicate Callgrind job {job_id}")
        seen_counts.add(job_id)
        cells = job.get("cells", {})
        if set(cells) != expected:
            errors.append(f"{label}: missing {len(expected - set(cells))} and extra "
                          f"{len(set(cells) - expected)} instruction cells")
        for key, cell in cells.items():
            if cell.get("total_ir", 0) <= 0 or cell.get("total_bytes", 0) <= 0 or not cell.get("top_self"):
                errors.append(f"{label}: {key} has no count or function costs")
                continue
            raw_file = job["_path"].parent / f"profiles-{machine['build']}" / cell.get("raw", "")
            if not raw_file.is_file():
                errors.append(f"{label}: {key} lacks raw Callgrind profile")
    expected_counts = {("x86_64", "default"), ("x86_64", "x86-64-v3")}
    for job_id in sorted(expected_counts - seen_counts):
        errors.append(f"missing Callgrind job: {job_id}")
    for job_id in sorted(seen_counts - expected_counts):
        errors.append(f"unexpected Callgrind job: {job_id}")
    return errors


def cpu(machine):
    features = set(machine.get("vector_features", []))
    tier = "AVX-512" if "avx512f" in features else (
        "AVX2" if "avx2" in features else ("NEON" if machine.get("arch") == "aarch64" else "baseline")
    )
    return f"{machine.get('cpu_model', 'unknown')} ({tier})"


def cpu_missing(timings):
    amd512 = amd_no512 = neoverse = False
    xeons = set()
    for job in timings:
        machine = job["machine"]
        model = machine["cpu_model"]
        features = set(machine.get("vector_features", []))
        if "EPYC" in model.upper():
            amd512 |= "avx512f" in features
            amd_no512 |= "avx512f" not in features
        if "XEON" in model.upper():
            xeons.add(model)
        neoverse |= "NEOVERSE" in model.upper() and "N2" in model.upper()
    missing = []
    if not amd512:
        missing.append("EPYC with AVX-512")
    if not amd_no512:
        missing.append("EPYC without AVX-512")
    if len(xeons) < 2:
        missing.append(f"two distinct Xeons (observed {len(xeons)})")
    if not neoverse:
        missing.append("Neoverse N2")
    return missing


def safe(text):
    return str(text).replace("|", "&#124;").replace("\n", " ").replace("`", "'")


def matching_count(counts, machine):
    return next((job for job in counts if
                 job["machine"]["arch"] == machine["arch"] and
                 job["machine"]["build"] == machine["build"]), None)


def report(raw, out, expected_head):
    timings, counts, errors = read_results(raw)
    errors += validate(timings, counts, raw, expected_head)
    lines = ["# jsontext comparison measurements", "",
             f"Head: `{expected_head}`. All timing ratios use measurements from the same job and build. "
             "Each cell has 40 independent process starts; the table reports the median and quartiles. "
             "A difference below 3% is marked as a tie.", ""]
    if errors:
        lines += ["**Incomplete: this report does not pass the artifact checks.**", ""]
        lines += [f"- {safe(error)}" for error in errors]
        lines.append("")
    losses, unequal_work = [], []
    for job in timings:
        machine = job.get("machine", {})
        for cell in job.get("cells", {}).values():
            row, shape, who = cell.get("row"), cell.get("shape"), cell.get("who")
            if who != "jsontext" or row.startswith("hostile-"):
                continue
            for name, other in competitors(job["cells"], row, shape):
                if other and other.get("median_ns", 0) > 0:
                    ratio = cell["median_ns"] / other["median_ns"]
                    if different_validation(row, name):
                        unequal_work.append((job, cell, other, name, ratio))
                    elif ratio > 1:
                        losses.append((job, cell, other, name, ratio))
    lines += ["## Every slower timing", "",
              "All ratios above 1 against serde_json, sonic-rs, and simd-json (copy and no-copy) "
              "on equal-work tasks are listed, including differences below 3%. "
              "Comparisons for check, pass, and tape (different validation or arena/duplicate-name work) "
              "are shown separately below.", "",
              "| CPU | Slot | Build | Row | Shape | Baseline | jsontext ns | Baseline ns | Ratio |",
              "|---|---|---|---|---|---|---:|---:|---:|"]
    for job, cell, other, name, ratio in losses:
        m = job["machine"]
        tie = " (=)" if ratio <= 1.03 else ""
        lines.append(f"| {safe(cpu(m))} | {safe(m['slot'])} | {m['build']} | {cell['row']} | "
                     f"{cell['shape']} | {name} | {cell['median_ns']:.2f} | "
                     f"{other['median_ns']:.2f} | {ratio:.3f}{tie} |")
    if not losses:
        lines.append("| None observed | | | | | | | | |")
    lines += ["", "## check, pass, and tape compared with IgnoredAny and simd-json tape", "",
              "These comparisons have different validation or allocation guarantees and are listed separately: "
              "for check and pass, the recorded probes appear under Correctness and work; for tape, jsontext "
              "rejects duplicate member names and copies unescaped strings into an owned arena per call, "
              "whereas simd-json tape skips duplicate-name checks, mutates strings in place, and reuses "
              "tape buffers. Ratios include wins and losses.", "",
              "| CPU | Slot | Build | Row | Shape | Reader | jsontext ns | Reader ns | Ratio |",
              "|---|---|---|---|---|---|---:|---:|---:|"]
    for job, cell, other, name, ratio in unequal_work:
        m = job["machine"]
        tie = " (=)" if abs(ratio - 1) <= .03 else ""
        if cell["row"] == "tape":
            reader_label = f"{name} tape (no duplicate-name check, in-place strings, reused tape)"
        elif name in ("serde_json", "sonic-rs"):
            reader_label = f"{name} IgnoredAny"
        else:
            reader_label = f"{name} tape"
        lines.append(f"| {safe(cpu(m))} | {safe(m['slot'])} | {m['build']} | {cell['row']} | "
                     f"{cell['shape']} | {reader_label} | {cell['median_ns']:.2f} | "
                     f"{other['median_ns']:.2f} | {ratio:.3f}{tie} |")
    lines += ["", "## Instruction diagnostics for slower timings", "",
              "These counts come from separate Callgrind jobs, matched by architecture and build; "
              "they are diagnostics, not timings from that job. The actual Callgrind CPU and ISA are "
              "listed below. ARM is time only; unmatched x86 builds are marked unsupported. Five highest self-cost "
              "functions are shown where available.", "",
              "| Timing slot | Build | Row | Shape | Count CPU | Ir/byte | Five highest self-cost functions |",
              "|---|---|---|---|---|---:|---|"]
    for job, cell, _, _, _ in losses + [item for item in unequal_work if item[4] > 1]:
        m = job["machine"]
        cg = matching_count(counts, m)
        key = f"{cell['row']}|{cell['shape']}|jsontext"
        count = cg.get("cells", {}).get(key) if cg else None
        if not count:
            reason = "time only" if m.get("arch") in ("aarch64", "arm64") else "unsupported"
            lines.append(f"| {safe(m['slot'])} | {m['build']} | {cell['row']} | {cell['shape']} | "
                         f"{reason} | - | - |")
        else:
            functions = "; ".join(f"`{safe(f['fn'])}` ({f['pct']:.1f}%)" for f in count["top_self"][:5])
            lines.append(f"| {safe(m['slot'])} | {m['build']} | {cell['row']} | {cell['shape']} | "
                         f"{safe(cpu(cg['machine']))} | {count['ir_per_byte']:.3f} | {functions} |")

    lines += ["", "## Machines and coverage", "",
              "| Kind | Slot | Build | CPU | Architecture | L2/core | Vector features |",
              "|---|---|---|---|---|---|---|"]
    for job in timings + counts:
        m = job["machine"]
        lines.append(f"| {job['kind']} | {safe(m['slot'])} | {m['build']} | {safe(m['cpu_model'])} | "
                     f"{m['arch']} | {safe(m.get('l2_per_core') or 'unknown')} | "
                     f"{safe(', '.join(m.get('vector_features', [])) or 'unknown')} |")
    missing = cpu_missing(timings)
    lines += ["", "Named CPU classes absent or not identifiable: " +
              (", ".join(missing) if missing else "none") + ".", "",
              "ARM jobs measure time without instruction counts. Callgrind cannot count AVX-512. "
              "The x86-64-v3 build is an AVX2 diagnostic, "
              "not a substitute for a native timing build. Missing matching instruction builds "
              "and unidentifiable CPU models are reported rather than inferred. CPU flags describe "
              "the host; Valgrind may expose a smaller ISA to the program.", "",
              "Byte-walk, stored-index, and per-tier variants are not included in these results; "
              "this harness measures the current crate.", "",
              "## Correctness and work", "",
              "Each build verifies all generated messages, decoded values, independent checksums, "
              "and expected borrowed and owned strings before timing. The jsontext tape reader checks "
              "duplicate names and copies unescaped strings into an owned arena; simd-json's tape "
              "skips duplicate-name checks, unescapes in place, and reuses buffers. The same fold "
              "consumes each comparable result. "
              "Escaped strings allocate in serde_json and sonic-rs; jsontext (via Text::unescape) "
              "and simd-json decode them into a reused buffer, and the tape arena allocates; "
              "unescaped strings are borrowed. "
              "The representative hostile inputs are valid; the larger malformed corpus is in "
              "`ci/costs`.", "",
              "Validation checks differ across readers on some probes. Observed probes: "]
    for job in timings[:1]:
        lines += [f"- `{safe(probe)}`" for probe in job.get("check_probes", [])]

    lines += ["", "## All timing measurements", ""]
    for job in sorted(timings, key=lambda j: (j["machine"]["arch"], j["machine"]["slot"], j["machine"]["build"])):
        m = job["machine"]
        lines += [f"### {safe(cpu(m))}, {safe(m['slot'])}, {m['build']}", "",
                  "| Row | Shape | Reader | Bytes/message | Median ns (Q1–Q3) | GB/s | Baseline | Ratio |",
                  "|---|---|---|---:|---:|---:|---|---:|"]
        for _, shape, contenders in build_groups():
            for row, who in contenders:
                cell = job["cells"].get(f"{row}|{shape}|{who}")
                if not cell:
                    continue
                other, name = baseline(job["cells"], row, shape, who)
                ratio = cell["median_ns"] / other["median_ns"] if other else None
                ratio_text = f"{ratio:.3f}" + (" (=)" if abs(ratio - 1) <= .03 else "") if ratio else "unsupported"
                lines.append(f"| {row} | {shape} | {who} | {cell['bytes_per_msg']:.2f} | "
                             f"{cell['median_ns']:.2f} ({cell['q1_ns']:.2f}–{cell['q3_ns']:.2f}) | "
                             f"{cell['gb_per_s']:.3f} | {name} | {ratio_text} |")
        lines.append("")

    lines += ["## All instruction measurements", ""]
    for job in counts:
        m = job["machine"]
        lines += [f"### {safe(cpu(m))}, {m['arch']}, {m['build']}", "",
                  "| Row | Shape | Reader | Bytes/message | Instructions/byte |",
                  "|---|---|---|---:|---:|"]
        for _, shape, contenders in build_groups():
            for row, who in contenders:
                cell = job["cells"].get(f"{row}|{shape}|{who}")
                if cell:
                    lines.append(f"| {row} | {shape} | {who} | {cell['total_bytes']/cell['msgs']:.2f} | "
                                 f"{cell['ir_per_byte']:.3f} |")
        lines.append("")

    lines += ["## Representative hostile instruction ratios", "",
              "Each ratio uses that Callgrind job's ordinary full read as the reference. "
              "The ordinary and hostile inputs are approximately 4 KiB; the larger hostile "
              "corpus is measured separately.", "",
              "| Count CPU | Build | Access | Ordinary Ir/byte | Hostile Ir/byte | Hostile / ordinary full |",
              "|---|---|---|---:|---:|---:|"]
    for job in counts:
        m = job["machine"]
        cells = job["cells"]
        reference = cells.get("hostile-all|hostile-all-ordinary|jsontext")
        for mode in ("all", "pass", "find", "each", "field", "early"):
            row = f"hostile-{mode}"
            ordinary = cells.get(f"{row}|{row}-ordinary|jsontext")
            hostile = cells.get(f"{row}|{row}-hostile|jsontext")
            if reference and ordinary and hostile:
                lines.append(f"| {safe(cpu(m))} | {m['build']} | {mode} | "
                             f"{ordinary['ir_per_byte']:.3f} | {hostile['ir_per_byte']:.3f} | "
                             f"{hostile['ir_per_byte']/reference['ir_per_byte']:.3f} |")
    lines.append("")

    lines += ["## Contrary timing and instruction diagnostics", "",
              "A matching architecture and build can show opposite directions in the separate "
              "timing and Callgrind jobs. These are cross-job diagnostics, not proof of a "
              "same-CPU instruction/time disagreement.", "",
              "| Timing slot | Build | Row | Shape | Baseline | Time ratio | Instruction ratio |",
              "|---|---|---|---|---|---:|---:|"]
    contrary = 0
    for job in timings:
        m = job["machine"]
        cg = matching_count(counts, m)
        if not cg:
            continue
        for cell in job["cells"].values():
            row, shape, who = cell["row"], cell["shape"], cell["who"]
            if who != "jsontext" or row.startswith("hostile-"):
                continue
            key = f"{row}|{shape}|jsontext"
            count = cg["cells"].get(key)
            count_bases = dict(competitors(cg["cells"], row, shape))
            for name, time_base in competitors(job["cells"], row, shape):
                count_base = count_bases.get(name)
                if not (count and time_base and count_base):
                    continue
                tr = cell["median_ns"] / time_base["median_ns"]
                ir = count["ir_per_byte"] / count_base["ir_per_byte"]
                if (tr > 1.03 and ir < .97) or (tr < .97 and ir > 1.03):
                    contrary += 1
                    lines.append(f"| {safe(m['slot'])} | {m['build']} | {row} | {shape} | {name} | "
                                 f"{tr:.3f} | {ir:.3f} |")
    if not contrary:
        lines.append("| None observed in supported comparisons | | | | | | |")
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"Wrote {out}: {len(timings)} timing files, {len(counts)} instruction files, "
          f"{len(losses)} losses, {len(errors)} validation errors")
    return not errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--raw", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--head", required=True)
    args = parser.parse_args()
    try:
        complete = report(args.raw, args.out, args.head)
    except (OSError, KeyError, TypeError, ValueError, ZeroDivisionError) as error:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(f"# jsontext comparison measurements\n\n"
                            f"**Incomplete: invalid or missing artifact data.**\n\n"
                            f"`{safe(error)}`\n", encoding="utf-8")
        raise
    sys.exit(0 if complete else 1)


if __name__ == "__main__":
    main()
