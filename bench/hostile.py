#!/usr/bin/env python3
"""Generate representative valid inputs for six cursor access patterns."""

import argparse
import json
from pathlib import Path

MODES = ("all", "pass", "find", "each", "field", "early")


def count_values(value):
    if isinstance(value, dict):
        return 1 + len(value) + sum(count_values(v) for v in value.values())
    if isinstance(value, list):
        return 1 + sum(count_values(v) for v in value)
    return 1


def make_case(mode, difficult, variant):
    if mode == "find":
        # Duplicate names are valid JSON. The sought name is absent in both sets.
        piece = r'"\/":0' if difficult else r'"sensor":123'
        count = max(1, (4094 // (len(piece) + 1)) - variant)
        text = "{" + ",".join([piece] * count) + "}"
        expected = 0
    else:
        bad = {
            "all": "0",
            "pass": "[]",
            "each": "[0]",
            "field": r'{"\/":0,"a":1}',
            "early": "[[[0,0],0],0]",
        }[mode]
        piece = bad if difficult else r'{"a":1,"sensor":"north","samples":[1,2,3]}'
        count = max(1, (4094 // (len(piece) + 1)) - variant)
        text = "[" + ",".join([piece] * count) + "]"
        parsed = json.loads(text)
        if mode == "all":
            expected = count_values(parsed)
        elif mode == "pass":
            expected = 1
        elif mode == "field":
            expected = sum(isinstance(item, dict) and "a" in item for item in parsed)
        else:
            expected = len(parsed)
    json.loads(text)
    return text, expected


def generate(out):
    out.mkdir(parents=True, exist_ok=True)
    for mode in MODES:
        for label, difficult in (("ordinary", False), ("hostile", True)):
            cases = [make_case(mode, difficult, i) for i in range(16)]
            stem = f"hostile-{mode}-{label}"
            (out / f"{stem}.jsonl").write_text(
                "".join(text + "\n" for text, _ in cases), encoding="utf-8"
            )
            (out / f"{stem}.chk").write_text(
                "".join(str(expected) + "\n" for _, expected in cases), encoding="utf-8"
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    generate(parser.parse_args().out)
