# Reader costs

The workflow builds the nested package in release mode on Linux x86-64 and arm64.
It creates ordinary synthetic JSON and 6,357 combinations of hostile input and
reader. The hostile corpus includes malformed values as well as valid JSON. Each
expected-valid text is checked before measurement. Every result, including an
error or an early end on malformed input, is retained in the output.

On x86-64, Callgrind collects each non-inlined reader call independently,
without corpus construction or validation. Three calibration calls check that
adjacent counts are distinct and non-cumulative. Each input's instruction count
is divided by its length, and the median of nine ordinary full reads is the
single reference for the run. Every hostile case must take at most ten times that
reference. Ratios to the ordinary version of the same reader are diagnostic
only. `counts.jsonl` has the individual measurements, outcomes, and ratios.

On x86-64, Lackey traces warmed representative reader and writer calls. The
trace reports a load when its bytes come from more than one store in the preceding 150
instructions, or from both a recent store and older memory. A real split-store
canary must be detected, and the checker tests its rules on synthetic traces. An
absent or malformed trace fails the job. There are no empirical budgets for
blocked loads yet. The counts and individual loads are reported as warnings and
saved in `blocked-loads.json`.
These alarms identify potential waits, not measured latency.

On arm64, the optimized workload is timed natively without Valgrind. Each of the
6,414 cases runs in batches of 64 calls for at least 1 ms of measured time.
Setup, answer validation and output are outside the timed batches. Every measured
answer must match the unmeasured answer, and the checker requires all cases in
order with complete timing data. `timings.jsonl` records elapsed nanoseconds,
call counts, time per call and outcomes. These timings have no performance
budget and do not claim instruction counts or blocked-load traces.

Run the x86-64 checks on Linux with Valgrind installed:

```sh
python3 ci/costs/check.py --selftest
python3 ci/costs/blocked_loads.py --selftest
export CARGO_TARGET_DIR="$PWD/target"
cargo build --release --manifest-path ci/costs/Cargo.toml --bins
python3 ci/costs/blocked_loads.py --binary target/release/loads
python3 ci/costs/check.py --binary target/release/jsontext-costs
```

For native timing on arm64, build the same package and use:

```sh
python3 ci/costs/check.py --time --binary target/release/jsontext-costs
```

With a custom `CARGO_TARGET_DIR`, use its `release` directory for the binaries.

## Mask and byte walks

The mask-tier workflow archives one commit and creates paired policy controls and
text-cutoff variants. It normalizes disabled text cutoffs for the paired controls,
checks that they differ only in `POLICY`, then builds all variants with the same
lockfile, features and compiler flags. A measurement-only probe reports the actual
tier and policy in each build. SSE2 and AVX2 are selected by disabling higher
tiers; NEON is timed on arm64. The best x86 tier is timed separately when it is
AVX-512. If it is not, the artifact says AVX-512 is unavailable. Neither NEON nor
AVX-512 has an instruction count.

The timing driver first compares outcomes, offsets, depths and digests for all
inputs. It then interleaves 40 starts per policy and row, each with at least
15 ms of warmup and 30 ms of timing. Each pass visits the complete input set in
a seeded permutation prepared before the clock starts. It reports quartiles,
individual samples, mask/byte ratios, every loss and the 0.75 boundary. Inputs
include the generated message shapes and separate plain and escaped long texts.

For x86 instruction counts, the existing checker validates and profiles both
builds under Valgrind. The comparison pairs all 6,357 hostile cases by index and
outcome, reports each case above twice the byte walk or ten times the ordinary full-read
baseline, and includes isolated calls for each operation. Tier probes are checked
inside the measured Valgrind processes. The source archive, binaries, lockfile,
checks, raw counts and reports remain available as workflow artifacts on failure.

## Counted-row regression gate

The `held-rows` job in `costs.yml` counts Valgrind Callgrind instructions (`Ir`)
and heap allocations for 23 public `jsontext` operations (plus four calibration
rows, including an allocation canary that must record at least one allocation)
on `x86_64`, `x86_64-v3`, and `aarch64`. Each row is measured by two-point
subtraction (`k2 - k1` iterations) so startup, input construction, and teardown
cancel out cleanly on every architecture.

On each pull request, `ci/costs/held_rows.py` builds and measures `base` beside
`HEAD` and fails if:

- any row grows by more than `+1%` relative to `base`;
- any row grows by more than `+2%` relative to the latest release tag (`v*`)
  that carries `held_rows.rs` (when no such tag exists yet, the job notes that
  in one line and continues);
- any `jsontext` row triggers a heap allocation; or
- any row present in `base` or the release tag disappears from `HEAD`.

Deliberate instruction increases are recorded in `ci/costs/allowed.toml` with
the row name, target (`x86_64`, `x86_64-v3`, `aarch64`, or `*`), allowed
percent, and a one-sentence reason; the file is cleared on release. Running
`costs.yml` via `workflow_dispatch` with `only_held_rows=true` executes the
regression gate alone.
