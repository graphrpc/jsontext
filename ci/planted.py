#!/usr/bin/env python3
"""Plant one defect at a time in the sources, and require that the tests find it.

A test that has never failed says little. Each row below changes one line: the text that is there now,
the text that takes its place, and what is wrong then. The tests have to fail with it, or the compiler
has to refuse a constant that they compute.

The workflow `planted.yml` runs it. `--check` compiles nothing: it only looks whether the text of every
row stands in its file exactly once. When a line changes, its row changes with it.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import os
import pathlib
import queue
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
WORKERS = 4
SCANNER_WITNESS = "scan::tests::text_window_finds_the_first_stop"

ROWS = [
    # ── what each operation answers
    ("exact.rs", "if limit != ANY && length as u64 > u64::from(limit) {",
     "if limit != ANY && length as u64 >= u64::from(limit) {", "a limit is one too low"),
    ("exact.rs", "if matches!(unit, 0xDC00..=0xDFFF) {", "if false {",
     "the low half of a surrogate pair stands alone"),
    ("exact.rs", "if byte(bytes, low)? != b'\\\\' || byte(bytes, low + 1)? != b'u' {", "if false {",
     "anything may follow the high half of a pair"),
    ("exact.rs", "0x1_0000 + ((unit & 0x3FF) << 10)", "((unit & 0x3FF) << 10)",
     "a surrogate pair is the wrong character"),
    ("exact.rs", "_ => return Err(Error::new(ErrorKind::ControlCharacter, at)),", "_ => at += 1,",
     "a control byte may stand in a text"),
    ("exact.rs", "if whole > first + 1 && bytes.get(first) == Some(&b'0') {", "if false {",
     "a number begins with a zero too many"),
    ("exact.rs", "if byte(bytes, number.end)? != b'\"' {", "if false {",
     "anything may follow a number between quotes"),
    ("exact.rs", "  if object && found != b'\"' {\n    return Err(unexpected(first));\n  }\n", "",
     "an object begins with something that is no name"),
    ("exact.rs", "        b'}' | b']' => false,\n", "", "a comma stands in front of a closing bracket"),
    ("exact.rs", "  if depth > 0 {\n    if found == closing(object) {",
     "  if true {\n    if found == closing(object) {", "a bracket closes what is not open"),
    # ── passing over
    ("exact.rs", "        escaped = true;\n        at += 2;", "        escaped = true;\n        at += 1;",
     "a backslash does not take the next byte with it"),
    ("exact.rs", "        escaped = true;\n        at += 2;", "        at += 2;",
     "a name that was passed over is not known to be escaped"),
    ("exact.rs", "      b'\"' => at = passed(bytes, at + 1)?.end,\n      b'{' | b'[' => {\n        if left >= most {",
     "      b'\"' => at = passed(bytes, at + 1)?.end,\n      b'{' | b'[' => {\n        if left > most {",
     "one level more than the limit is passed over"),
    ("exact.rs", "close(bytes, at + 1, 1, limits.depth() - depth)", "close(bytes, at + 1, 1, limits.depth())",
     "`pass` forgets how deep it stands"),
    ("cursor.rs", "let most = self.limits.depth() - self.depth + 1;", "let most = self.limits.depth();",
     "`leave` forgets how deep it stands"),
    # ── `find`
    ("exact.rs", "let most = limits.depth() - depth + 1;", "let most = limits.depth();",
     "`find` forgets how deep it stands"),
    ("exact.rs", "        if left == 1\n          && let Some((number, value))",
     "        if let Some((number, value))", "the names of inner objects count"),
    ("exact.rs", "if bytes.get(colon) != Some(&b':') {", "if false {", "a text that is no name counts"),
    ("cursor.rs", "        bytes,\n        value,\n", "        bytes,\n        self.at,\n",
     "the first name is asked for twice"),
    # ── the strict walk
    ("exact.rs", "if depth + open.levels >= limits.depth() {", "if open.levels >= limits.depth() {",
     "`check` forgets how deep it stands"),
    ("exact.rs", "*word = if object { *word | bit } else { *word & !bit };", "*word |= bit;",
     "every level is an object"),
    ("exact.rs", "Kind::Text => Ok(text(bytes, at, limits.text())?.end + 1),",
     "Kind::Text => Ok(text(bytes, at, ANY)?.end + 1),", "`check` has no limit for a text"),
    ("exact.rs", "Kind::Number => Ok(number(bytes, at, limits.number())?.end),",
     "Kind::Number => Ok(number(bytes, at, ANY)?.end),", "`check` has no limit for a number"),
    ("exact.rs", "let (_, value) = key(bytes, at, limits.text())?;", "let (_, value) = key(bytes, at, ANY)?;",
     "`check` has no limit for a name"),
    ("limits.rs", "depth: if levels < Self::MAX_DEPTH {", "depth: if true {",
     "a limit of depth above the largest one"),
    ("checked.rs", "    cursor.end()?;\n", "", "something follows a value that was checked"),
    # ── the cursor
    ("cursor.rs", "self.depth += u32::from(inside);", "self.depth += 1;", "an empty array stays open"),
    ("cursor.rs", "    let int = self.to_int(number)?;\n    self.settle(number.end);\n",
     "    self.settle(number.end);\n    let int = self.to_int(number)?;\n", "an operation that fails has moved"),
    ("cursor.rs", "    self.settle(number.end + 1);\n    Ok(int)", "    self.settle(number.end);\n    Ok(int)",
     "the closing quote of a number is left"),
    ("cursor.rs", "    if self.at < self.text.len() {", "    if false {", "something may follow the last value"),
    ("cursor.rs", "error.valid_up_to()", "0", "the wrong place of a byte that is no UTF-8"),
    # ── the inline halves
    ("inline.rs", "  } else if !object || found == b'\"' {", "  } else if true {",
     "the short way: an object begins with something that is no name"),
    ("inline.rs", "      !matches!(found, b'}' | b']')", "      true",
     "the short way: a comma stands in front of a closing bracket"),
    ("inline.rs", "      found == b'\"'\n", "      true\n",
     "the short way: a member begins with something that is no name"),
    ("inline.rs", "window.get(length) == Some(&b'\"') && ", "",
     "the short way: a text ends at a control byte"),
    ("inline.rs", " && length as u32 <= limit", "", "the short way: a text has no limit"),
    ("inline.rs", "  if *bytes.get(end + 1)? != b':' {", "  if false {", "the short way: a name has no colon"),
    ("inline.rs", "      byte if byte > b' ' => Some((byte, at + 1)),", "      byte => Some((byte, at + 1)),",
     "the short way: two blanks are one"),
    ("cursor.rs", "    if self.depth < self.limits.depth()\n      && let Some((inside, at))",
     "    if let Some((inside, at))", "the short way: a bracket has no limit"),
    ("cursor.rs", "    if self.depth > 0\n      && let Some((more, at))", "    if let Some((more, at))",
     "the short way: a bracket closes what is not open"),
    ("cursor.rs", "    } else if self.depth < self.limits.depth()\n      && let Some(behind)",
     "    } else if let Some(behind)", "the short way: `pass` has no limit for an empty array"),
    ("cursor.rs", "      Some((end, value)) if self.depth > 0 =>", "      Some((end, value)) =>",
     "the short way: `find` in no object"),
    ("cursor.rs", "        self.bytes(),\n        at,\n        left,\n        self.limits.depth(),\n        Operation::Finish,",
     "        self.bytes(),\n        self.at,\n        left,\n        self.limits.depth(),\n        Operation::Finish,",
     "the short way: `finish` begins again behind the first brackets"),
    # ── numbers
    ("number.rs", "if magnitude > <$int>::MAX as u128 + u128::from(negative) {",
     "if magnitude > <$int>::MAX as u128 + 1 {", "one more than the largest integer"),
    ("number.rs", "        if negative {\n          return None;\n        }\n", "",
     "an unsigned integer with a minus"),
    ("number.rs", "if length <= 19 {", "if length <= 20 {", "twenty digits in 64 bits"),
    ("number.rs", "    scale.checked_neg()?;\n", "", "a scale that has no negative"),
    ("number.rs", "Some(if negative { -power } else { power })", "Some(power)", "a power loses its sign"),
    ("number.rs", "self.whole == self.end", "self.part == self.end", "`1.0` is an integer"),
    ("number.rs", "if word as u8 == b'0' && digits > 1 {", "if false {",
     "the short integer begins with a zero too many"),
    ("number.rs", "if digits_word as u8 == b'0' && point > 1 {", "if false {",
     "the short decimal begins with a zero too many"),
    ("number.rs", "matches!(end, b'.' | b'e' | b'E')", "matches!(end, b'e' | b'E')",
     "the short integer ends at a point"),
    ("number.rs", "matches!(end, b'.' | b'e' | b'E')", "matches!(end, b'.')",
     "the short integer ends at a power"),
    ("number.rs", "if digits == 0 || length >= 16 {", "if digits == 0 || digits >= 16 {",
     "a shifted zero ends a negative integer"),
    ("number.rs", "let room = if negative { 15 } else { 16 };", "let room = 16;",
     "a shifted zero ends a negative decimal"),
    ("number.rs", "if end == point + 1 || end >= room {", "if end >= room {",
     "a point needs no digit behind it"),
    ("number.rs", "if point == 0 || point >= room {", "if point >= room {",
     "a point needs no digit in front of it"),
    ("number.rs", "matches!(last, b'.' | b'e' | b'E')", "matches!(last, b'e' | b'E')",
     "a second point ends a short decimal"),
    ("number.rs", "matches!(last, b'.' | b'e' | b'E')", "matches!(last, b'.')",
     "a power ends a short decimal"),
    ("number.rs", "if length > limit as usize {\n    return None;\n  }\n  let end =",
     "if false {\n    return None;\n  }\n  let end =", "a short integer has no length limit"),
    ("number.rs", "if length > limit as usize {\n    return None;\n  }\n  let last =",
     "if false {\n    return None;\n  }\n  let last =", "a short decimal has no length limit"),
    ("number.rs", ".checked_shr((8 * (point + 1)) as u32)?",
     ".checked_shr((8 * point) as u32)?", "the point stays among the digits"),
    ("number.rs", "value.checked_mul(100_000_000)?.checked_add(digits)?",
     "value.wrapping_mul(100_000_000).wrapping_add(digits)", "the last group wraps"),
    ("number.rs", "Some(*bytes.first_chunk::<16>()?)", "None",
     "a complete short window is never used"),
    # ── texts
    ("text.rs", "Piece::Char(character) => rest.strip_prefix(character),", "Piece::Char(_) => rest.get(1..),",
     "an escape means any character"),
    ("escape.rs", '"\\\\u001f",', '"\\\\u001e",', "a control byte has the wrong escape"),
    ("escape.rs", r'Class::new(b"\"\\", &[(0, 0x1f)])', r'Class::new(b"\"\\", &[(0, 0x1e)])',
     "a control byte is written without an escape"),
    ("escape.rs", "consumed = consumed.saturating_add(1);", "consumed = consumed.saturating_add(2);",
     "the escape counts as two source bytes"),
    ("escape.rs", "    if !room.push(escape) {\n      return consumed;\n    }\n",
     "    let _ = room.push(escape);\n", "an escape that does not fit is counted"),
    ("text.rs", "    if !self.escaped {\n      let mut out = StrRoom::new(room);",
     "    if !self.escaped || true {\n      let mut out = StrRoom::new(room);",
     "a backslash is copied instead of unescaped"),
    ("text.rs", "if !out.push(character.encode_utf8(&mut encoded)) {\n            return None;",
     "if !out.push(character.encode_utf8(&mut encoded)) {\n            return Some(out.into_parts());",
     "an unescaped character that does not fit is accepted"),
    # ── the table of names
    ("names.rs", "inline::word(&candidate.0, 0, name).map(|_| number)",
     "Some(number)", "a name is not compared"),
    ("names.rs", "        if self.slots[slot / SLOTS][slot % SLOTS].name != NOBODY {\n          break;\n        }\n"
     "        self.slots[slot / SLOTS]", "        self.slots[slot / SLOTS]", "two names have one slot"),
    ("names.rs", "    mix(hash, self.word(length.saturating_sub(8)))", "    mix(hash, self.word(0))",
     "the compiler computes another hash"),
    ("names.rs", "const START: u64 = 1;", "const START: u64 = 0;", "the empty name has one slot for every seed"),
    ("names.rs", "Some(b'/' | b'u')", "Some(b'u')", "a name with an escaped slash is not known"),
    # ── templates
    ("template.rs", "      May::Inside { name } => May::Inside { name },\n      May::Value",
     "      May::Inside { .. } => May::Behind,\n      May::Value", "a hole inside a text ends it"),
    ("template.rs", "    self.depth == 0\n      && matches!(", "    matches!(", "a template stays open"),
    ("template.rs", "b',' if object => May::Name,", "b',' if object => May::FirstName,",
     "a comma stands in front of the brace of a template"),
    ("template.rs", "if self.depth == u64::BITS {", "if false {", "a template that is too deep"),
    ("template.rs", "May::FirstName | May::Name if string => May::Colon,",
     "May::FirstName | May::Name => May::Colon,", "a non-text value stands as a name"),
    ("template.rs", "matches!(self.may, May::Inside { .. } | May::Unchecked)",
     "matches!(self.may, May::Inside { .. } | May::Escape { .. } | May::Unchecked)",
     "a text fragment stands inside an escape"),
    # ── writer
    ("writer.rs", "let _ = self.room.truncate(before);", "let _ = before;",
     "a failed value leaves its partial output"),
    ("writer.rs", "if !(0..=40).contains(&scale) {", "if !(0..=39).contains(&scale) {",
     "a scale of 40 is written as a power"),
    ("writer.rs", "power.format(-i64::from(scale))", "power.format(i64::from(scale))",
     "a power has the sign of the scale"),
    ("writer.rs", 'room.push("0.") && room.push(zeroes) && room.push(digits)',
     'room.push("0.") && room.push(digits)', "zeroes behind the decimal point are omitted"),
    ("writer.rs", 'if value.is_negative() && !room.push("-") {',
     'if false && value.is_negative() && !room.push("-") {', "a decimal loses its sign"),
    ("writer.rs", 'debug_assert!(self.balance.value(string), "JSON value in the wrong place");',
     'debug_assert!({ let _ = string; true }, "JSON value in the wrong place");',
     "the debug writer accepts a misplaced value"),
    # ── the scanner
    ("scan.rs", "(quote | backslash | control) & !word & TOPS", "(quote | backslash | control) & TOPS",
     "a letter that is no ASCII ends a text", SCANNER_WITNESS),
    ("scan.rs", "each(0x7F - 9)", "each(0x7F - 10)", "a colon is a digit"),
    ("scan.rs", "!(((word & LOWS) + LOWS) | word) & TOPS", "word.wrapping_sub(ONES) & !word & TOPS",
     "an exclamation mark behind a blank is a blank"),
    ('scan.rs', "if bytes.get(at) == Some(&b' ') && bytes.get(at + 1).is_some_and(|&byte| byte > b' ') {",
     "if bytes.get(at) == Some(&b' ') {", 'a single-space fast path skips only one of several blanks'),
    ('inline.rs', 'if u64::from_ne_bytes(*first) != u64::from_ne_bytes(*wanted) {',
     'if false && u64::from_ne_bytes(*first) != u64::from_ne_bytes(*wanted) {', 'an interior word is not compared'),
    ('inline.rs', 'u64::from_ne_bytes(*here.last_chunk()?) == u64::from_ne_bytes(*word.last_chunk()?)',
     'true', 'the last word is not compared'),
    ('names.rs', '| u64::from(*g) << 48',
     '| u64::from(*g) << 40', 'a short name has the wrong hash word'),
    ('text.rs', "b'n' => ('\\n', 2),",
     "b'n' => ('\\r', 2),", 'a checked newline escape means another character'),
    ('text.rs', 'u32::from(byte & 0x0f) + if byte & 0x40 == 0 { 0 } else { 9 }',
     'u32::from(byte & 0x0f) + if byte & 0x40 == 0 { 0 } else { 8 }', 'a checked hexadecimal letter has the wrong value'),
    ('text.rs', '(0x1_0000 + ((first & 0x3FF) << 10) + (low & 0x3FF), 12)',
     '(0x1_0000 + ((first & 0x3FF) << 10) + (low & 0x1FF), 12)', 'a checked surrogate pair loses a low bit'),
]

# Each mask row has its own small witness. Only that witness may establish the verdict.
MASK_ROWS = [
    ("masks.rs", "carry = (code & back) >> 63;", "carry = 0;",
     "a backslash loses its carry", "mask_tests::witness_backslash_carry"),
    ("masks.rs", "fn step(mut opens: u64, closes: u64, left: u32, most: u32) -> Step {",
     "fn step(mut opens: u64, closes: u64, left: u32, most: u32) -> Step {\n  let most = most.saturating_add(1);",
     "the depth limit is one too high", "mask_tests::witness_depth_limit"),
    ("masks.rs", "if at.wrapping_sub(self.base) < 64 {", "if at.wrapping_sub(self.base) <= 64 {",
     "words are reused outside their block", "mask_tests::witness_cache_boundary_and_clone"),
    ("masks.rs", "closes: closes & !ends & !within,", "closes: closes & !ends,",
     "a closing bracket in a string is counted", "mask_tests::witness_bracket_inside_string"),
]
ALL_ROWS = [(*row, None) if len(row) == 4 else row for row in ROWS] + MASK_ROWS


def faults_of_rows() -> list[str]:
    """What is wrong with the rows themselves."""
    faults = []
    for file, old, new, what, _ in ALL_ROWS:
        count = (ROOT / "src" / file).read_text().count(old)
        if count != 1:
            faults.append(f"{file}: {what}: its text stands there {count} times")
        if old == new:
            faults.append(f"{file}: {what}: it changes nothing")
    return faults


def cargo(where: pathlib.Path, *more: str, limit: float | None = None,
          only: str | None = None) -> tuple[int | None, str]:
    """`cargo test` in a copy of the crate. No exit code: it did not end within the limit."""
    environment = dict(os.environ, RUSTFLAGS="", RUST_BACKTRACE="0", CARGO_TERM_COLOR="never")
    command = ["cargo", "test", "--quiet", "--lib"]
    if only is None:
        command.append("--tests")
    command.extend(more)
    if only is not None:
        command.append(only)
        if "--no-run" not in more:
            command.extend(["--", "--exact"])
    process = subprocess.Popen(command, cwd=where, env=environment, text=True, errors="replace",
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        output, _ = process.communicate(timeout=limit)
        return process.returncode, output
    except subprocess.TimeoutExpired:
        # The tests are children of cargo, in a group of their own.
        os.killpg(process.pid, signal.SIGKILL)
        output, _ = process.communicate()
        return None, output


def plant(where: pathlib.Path, row: tuple[str, str, str, str, str | None], limit: float) -> tuple[bool, str]:
    """Whether the defect is found, and how."""
    file, old, new, _, only = row
    path = where / "src" / file
    source = path.read_text()
    path.write_text(source.replace(old, new))
    try:
        code, output = cargo(where, "--no-run", only=only)
        if code != 0:
            if only is None and "error[E0080]" in output:
                return True, "found by the compiler"
            return False, "DOES NOT COMPILE\n" + output
        code, output = cargo(where, limit=limit, only=only)
        if code is None:
            return (False, "the witness timed out") if only else (True, "found, it does not end")
        if only and not re.search(r"(?m)^running 1 test$", output):
            return False, "the selected witness did not run\n" + output
        if code == 0:
            return False, "MISSED"
        # The names stand in the last list of failures, each on a line of its own.
        test = re.search(r"^    (\S+)$", output.rpartition("\nfailures:\n")[2], re.MULTILINE)
        if only and (not test or test[1] != only or not re.search(
                r"(?m)^test result: FAILED\. 0 passed; 1 failed; 0 ignored;", output)):
            return False, "the selected witness did not fail\n" + output
        return True, f"found by {test[1]}" if test else "found"
    finally:
        path.write_text(source)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="look at the rows only")
    arguments = parser.parse_args()

    faults = faults_of_rows()
    for fault in faults:
        print(f"::error::{fault}")
    if faults:
        sys.exit(1)
    print(f"{len(ALL_ROWS)} rows, each with its text")
    if arguments.check:
        return

    with tempfile.TemporaryDirectory() as directory:
        copies: queue.Queue[pathlib.Path] = queue.Queue()
        for number in range(WORKERS):
            copy = pathlib.Path(directory, str(number))
            shutil.copytree(ROOT, copy, ignore=shutil.ignore_patterns("target", ".git"))
            copies.put(copy)

        # Without a defect the tests pass. The time that this takes is the measure for all others.
        copy = copies.get()
        code, output = cargo(copy, "--no-run")
        begin = time.monotonic()
        if code == 0:
            code, output = cargo(copy)
        clean = time.monotonic() - begin
        copies.put(copy)
        if code != 0:
            print(output)
            sys.exit("::error::the tests fail without any defect")
        limit = 60 + 8 * clean
        print(f"the tests take {clean:.0f} s, and with a defect at most {limit:.0f} s")

        # The scanner witness must be present and pass before its mutation is planted.
        code, output = cargo(copy, "--no-run", limit=limit, only=SCANNER_WITNESS)
        if code == 0:
            code, output = cargo(copy, limit=limit, only=SCANNER_WITNESS)
        if (code != 0 or not re.search(r"(?m)^running 1 test$", output)
                or not re.search(r"(?m)^test result: ok\. 1 passed; 0 failed; 0 ignored;", output)):
            print(output)
            sys.exit("::error::the clean scanner witness did not compile and pass exactly once")

        def work(row: tuple[str, str, str, str, str | None]) -> tuple[bool, str, float]:
            copy = copies.get()
            begin = time.monotonic()
            try:
                found, how = plant(copy, row, limit)
            finally:
                copies.put(copy)
            return found, how, time.monotonic() - begin

        missed = 0
        with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
            for row, (found, how, seconds) in zip(ALL_ROWS, pool.map(work, ALL_ROWS)):
                file, _, _, what, _ = row
                missed += not found
                print(f"{'' if found else '::error::'}{seconds:4.0f} s  {file:12} {what}: {how}", flush=True)
    print(f"{len(ALL_ROWS) - missed} of {len(ALL_ROWS)} found")
    if missed:
        sys.exit(1)


if __name__ == "__main__":
    main()
