#!/usr/bin/env python3
"""Check that incomplete measurement artifacts do not pass the report gate."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import report


class ReportValidation(unittest.TestCase):
    def test_x86_count_jobs_and_arm_timing_are_required(self):
        head = "a" * 40
        machine = {"arch": "x86_64", "build": "default", "slot": "x86-default",
                   "cpu_model": "test", "vector_features": [], "l2_per_core": "test", "git_sha": head}
        with tempfile.TemporaryDirectory(prefix="jsontext-report-test-") as temp:
            path = Path(temp)
            default = {"machine": machine, "_path": path / "default.json", "cells": {}}
            v3 = {"machine": {**machine, "build": "x86-64-v3", "slot": "x86-v3"},
                  "_path": path / "v3.json", "cells": {}}
            with patch.object(report, "expected_cells", return_value=set()):
                errors = report.validate([], [default, v3], path, head)
                self.assertFalse(any("missing Callgrind job" in error for error in errors))
                self.assertTrue(any("missing timing job: ('aarch64', 'a1', 'default')" in e for e in errors))
                errors = report.validate([], [default], path, head)
                self.assertTrue(any("missing Callgrind job: ('x86_64', 'x86-64-v3')" in e for e in errors))

    def test_different_validation_is_marked(self):
        self.assertTrue(report.different_validation("check", "serde_json"))
        self.assertTrue(report.different_validation("pass", "sonic-rs"))
        self.assertTrue(report.different_validation("check", "simd-json-copy"))
        self.assertTrue(report.different_validation("pass", "simd-json-nocopy"))
        self.assertTrue(report.different_validation("tape", "simd-json-copy"))
        self.assertTrue(report.different_validation("tape", "simd-json-nocopy"))
        self.assertFalse(report.different_validation("few", "serde_json"))
        self.assertFalse(report.different_validation("few", "simd-json-copy"))
        self.assertFalse(report.different_validation("all-texts", "simd-json-nocopy"))
        _, label = report.baseline({}, "pass", "answer")
        self.assertIn("IgnoredAny", label)
        _, tape_label = report.baseline({}, "tape", "request")
        self.assertIn("no duplicate-name check", tape_label)


if __name__ == "__main__":
    unittest.main()
