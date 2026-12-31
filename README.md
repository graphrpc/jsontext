# jsontext

[![CI](https://img.shields.io/github/actions/workflow/status/graphrpc/jsontext/ci.yml?branch=main&style=flat-square&label=ci&labelColor=8e9aaf&color=a3b18a)](https://github.com/graphrpc/jsontext/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/jsontext?style=flat-square&labelColor=8e9aaf&color=c9ada7)](https://crates.io/crates/jsontext)
[![docs](https://img.shields.io/docsrs/jsontext?style=flat-square&label=docs&labelColor=8e9aaf&color=c8b6a6)](https://docs.rs/jsontext)
[![rust 1.95+](https://img.shields.io/badge/rust-1.95%2B-b5a397?style=flat-square&labelColor=8e9aaf)](#license)

Reads and writes JSON over the text itself. There is no tree of values, and nothing is copied: a
cursor walks one text and lends what it finds.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
