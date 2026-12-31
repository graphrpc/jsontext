# Reader comparisons

`Reader comparisons` on GitHub Actions runs the harness against the crate at
the pull request's head. The workflow can also be started with
`workflow_dispatch`. Its `comparison-numbers` artifact contains
`numbers.md`, the individual measurements, input manifest, check logs,
and compressed x86 Callgrind profiles.

The package depends on `jsontext` by path, fixes `sonic-rs` at 0.5.12, and
fixes `simd-json` at 0.19.0. One preparation job
resolves the lockfile and generates deterministic input files used by every
measurement job. Both binaries check every message against independent
checksums and each other before measurement; the checks also assert expected
borrows, owned strings, and tape duplicate-name behavior. Each valid hostile
message has a separate expected result. The broader invalid and valid corpus is
covered by `ci/costs`.

The 417 comparison cells cover 19 main shapes and three tape shapes.
`all-texts` guesses names in order; `all-by-table` uses the name table;
`all-numbers` converts quoted decimal strings; `few` and `few-100` select
fields with a runtime mask; `pass` skips a value; `check` validates it; and
`tape` builds a decoded tape (`jsontext` checks duplicate member names and
copies unescaped strings into an owned arena per call, while `simd-json` skips
duplicate-name checks, unescapes in place, and reuses tape buffers; that
difference is marked beside every `tape` ratio). Because `simd-json`
mutates its input in place, it is measured with two contenders using
`fill_tape_padded` with reused buffers and tape allocations: `simd-json-copy`
(paying for copying immutable input into a reusable padded buffer inside the
timed work) and `simd-json-nocopy` (reading directly from a fresh caller-padded
mutable buffer). The 12 additional
cells compare ordinary and hostile input for each of six cursor access
patterns: full read, pass, absent-name find, pass each element, select a field,
and leave each element early. Their input sets are approximately 4 KiB per
message. The other sets aim for 256 KiB in total, with at least 16 and at most
1,024 messages; the largest shapes therefore exceed that target.

The `pass` and `find` operations do not promise full JSON validation.
Comparing their time with `IgnoredAny` is useful but does not give the
contenders identical validation guarantees. For `check`, the check log records
actual acceptance by `sonic-rs`, `serde_json`, and `simd-json` on malformed
escapes and a deep value. Escaped strings allocate in `serde_json` and
`sonic-rs`, are decoded via `Text::unescape` into a reused buffer by
`jsontext`, and are unescaped in place by `simd-json`; unescaped
strings are borrowed. Each contender's returned result is folded by the same
consumer.

Every timing job builds the default and native variants and interleaves them
with all contenders. For each cell it takes 40 independent process starts,
each with at least 15 ms of warmup and 30 ms measured. A new seeded permutation
is made for every pass, outside the measured interval. Median, quartiles,
individual samples, seeds, and the order of process starts are retained. Eight
x86 and four ARM jobs report their own CPU, ISA flags, and cache; results are
never averaged across jobs.

Separate x86 jobs use Callgrind's toggled collection for one pass over each
cell. ARM jobs measure time only. An additional x86-64-v3 build supplies AVX2
counts: Valgrind cannot
execute AVX-512 instructions. Counts and their five hottest self-cost
functions are diagnostics from separate jobs, explicitly labeled as such;
there is no matching native count where the build or ISA is unsupported.
Reported disagreements between time and instructions are likewise cross-job
diagnostics. The report validates the expected job and cell matrix and fails
when an artifact, sample, or x86 profile is missing. Comparisons of `check` and
`pass` with `IgnoredAny` are shown separately because their validation differs.

The benchmark binary also accepts one complete pass for instruction-count
tools. Generate both datasets in the same directory before using `--check`:

```sh
python3 bench/messages.py --out DATA --self-test
python3 bench/hostile.py --out DATA
jsontext-bench --check --data DATA
jsontext-bench --once --row check --shape reading --who jsontext --data DATA
```

`--once` prints total bytes, message count, and the folded sum. The
`bench/run.py --only-check-plan` command prints the complete matrix size.
