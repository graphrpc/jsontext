# Fuzzing

The five targets compare the private short and exact paths, whole documents against a plain reader,
passing over against the retained-document contract, numeric conversions against independent grammar
and arithmetic, and writer output, in ordinary bytes and in uninitialized ones, against independently
spelled and read values. The inputs in `seeds/` are checked in; libFuzzer's generated `corpus/` and
`artifacts/` are local.

Install `cargo-fuzz` and a nightly Rust toolchain, then from the repository root:

```sh
mkdir -p fuzz/corpus/numbers
cp -R fuzz/seeds/numbers/. fuzz/corpus/numbers/
cargo +nightly fuzz run numbers -- -max_total_time=45 -max_len=2048
```

Replace `numbers` with `halves`, `whole_texts`, `passing_over`, or `writer`. To replay a single
input, run `cargo +nightly fuzz run numbers fuzz/seeds/numbers/boundaries` or supply a saved artifact
in place of that path. A minimized finding can be added to the appropriate `seeds/` directory and
will then run in CI.
