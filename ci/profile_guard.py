"""Validate Callgrind reader-only profiles and select host options."""

import platform
import re


class ContaminatedProfile(RuntimeError):
    """The profile contains instruction costs from publishing output."""


def valgrind_host_options(arch=None):
    if arch is None:
        arch = platform.machine()
    return ["--sim-hints=fallback-llsc"] if arch in ("aarch64", "arm64") else []


def stdout_function(name):
    return any(marker in name for marker in ("std::io::stdio::Stdout", "std::io::stdio::stdout",
                                               "std::io::stdio::_print",
                                               "std::io::stdio::print_to_buffer_if_capture_used"))


def guard_reader_profile(lines, label):
    events = [line.split(":", 1)[1].strip() for line in lines if line.startswith("events:")]
    if events != ["Ir"]:
        raise RuntimeError(f"{label}: expected exactly one Ir event")
    symbol = re.compile(r"^(?:c?fn)=\((\d+)\)(?:\s+(.+))?$")
    names = {}
    for line in lines:
        match = symbol.match(line)
        if match and match.group(2):
            ident, name = match.groups()
            if ident in names and names[ident] != name:
                raise RuntimeError(f"{label}: ambiguous Callgrind function id {ident}")
            names[ident] = name
    current = None
    callee = None
    self_ir = 0
    write_all_ir = 0
    for line in lines:
        if line.startswith(("fn=", "cfn=")):
            match = symbol.match(line)
            name = (names.get(match.group(1)) if match else line.split("=", 1)[1])
            if name is None:
                raise RuntimeError(f"{label}: unresolved Callgrind function id {match.group(1)}")
            if line.startswith("fn="):
                current, callee = name, None
            else:
                callee = name
        elif line.startswith("calls="):
            if callee is None:
                raise RuntimeError(f"{label}: Callgrind call without a callee")
        elif line and (line[0].isdigit() or line[0] in "+-*"):
            fields = line.split()
            if len(fields) < 2 or not fields[-1].isdecimal():
                raise RuntimeError(f"{label}: malformed Callgrind cost line")
            ir = int(fields[-1])
            if callee is not None:
                if stdout_function(callee) and "write_all" in callee:
                    write_all_ir += ir
                callee = None
            elif current is not None and stdout_function(current):
                self_ir += ir
    if self_ir or write_all_ir:
        raise ContaminatedProfile(f"{label}: stdout in reader-only profile "
                                  f"(self Ir {self_ir}, write_all call Ir {write_all_ir})")


def selftest():
    assert valgrind_host_options("x86_64") == []
    for arch in ("aarch64", "arm64"):
        assert valgrind_host_options(arch) == ["--sim-hints=fallback-llsc"]
    name = "<std::io::stdio::StdoutLock as core::io::write::Write>::write_all"
    clean = ["events: Ir", "fn=(1) reader", "1 4", f"cfn=(2) {name}", "calls=0 1", "1 0",
             "fn=(2)", "1 0"]
    guard_reader_profile(clean, "clean")
    for lines in (["events: Ir", "fn=(2)", "1 4", f"cfn=(2) {name}"],
                  ["events: Ir", "fn=(1) reader", f"cfn=(2) {name}", "calls=1 1", "1 9"]):
        try:
            guard_reader_profile(lines, "contaminated")
        except ContaminatedProfile:
            pass
        else:
            raise AssertionError("accepted a contaminated profile")
    try:
        guard_reader_profile(["events: Ir", "fn=(1)", "1 1"], "unresolved")
    except RuntimeError:
        pass
    else:
        raise AssertionError("accepted an unresolved function")
    print("Callgrind profile guard self-test passed")


if __name__ == "__main__":
    selftest()
