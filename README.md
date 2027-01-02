<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/graphrpc/jsontext/main/art/logo-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/graphrpc/jsontext/main/art/logo.webp">
  <img alt="jsontext" src="https://raw.githubusercontent.com/graphrpc/jsontext/main/art/logo.webp" height="140">
</picture>

<h1>jsontext</h1>

<p>
  <a href="https://github.com/graphrpc/jsontext"><picture><source media="(prefers-color-scheme: dark)" srcset="https://img.shields.io/badge/github-graphrpc%2Fjsontext-8F77A8?style=flat&logo=github&logoColor=FADBE4&labelColor=362A35"><source media="(prefers-color-scheme: light)" srcset="https://img.shields.io/badge/github-graphrpc%2Fjsontext-DFD3EC?style=flat&logo=github&logoColor=6E4C5E&labelColor=F5E4EA"><img alt="GitHub" src="https://img.shields.io/badge/github-graphrpc%2Fjsontext-DFD3EC?style=flat&logo=github&logoColor=6E4C5E&labelColor=F5E4EA" height="24"></picture></a>
  <a href="https://crates.io/crates/jsontext"><picture><source media="(prefers-color-scheme: dark)" srcset="https://img.shields.io/crates/v/jsontext?style=flat&logo=rust&logoColor=FADBE4&label=crates.io&labelColor=362A35&color=C87F9B"><source media="(prefers-color-scheme: light)" srcset="https://img.shields.io/crates/v/jsontext?style=flat&logo=rust&logoColor=6E4C5E&label=crates.io&labelColor=F5E4EA&color=F3C8D7"><img alt="Crates.io" src="https://img.shields.io/crates/v/jsontext?style=flat&logo=rust&logoColor=6E4C5E&label=crates.io&labelColor=F5E4EA&color=F3C8D7" height="24"></picture></a>
  <a href="https://docs.rs/jsontext"><picture><source media="(prefers-color-scheme: dark)" srcset="https://img.shields.io/docsrs/jsontext?style=flat&logo=docsdotrs&logoColor=FADBE4&label=docs.rs&labelColor=362A35&color=6F97BC"><source media="(prefers-color-scheme: light)" srcset="https://img.shields.io/docsrs/jsontext?style=flat&logo=docsdotrs&logoColor=6E4C5E&label=docs.rs&labelColor=F5E4EA&color=CEE2F2"><img alt="Docs.rs" src="https://img.shields.io/docsrs/jsontext?style=flat&logo=docsdotrs&logoColor=6E4C5E&label=docs.rs&labelColor=F5E4EA&color=CEE2F2" height="24"></picture></a>
  <a href="https://github.com/graphrpc/jsontext/actions/workflows/ci.yml"><picture><source media="(prefers-color-scheme: dark)" srcset="https://img.shields.io/github/actions/workflow/status/graphrpc/jsontext/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=FADBE4&label=ci&labelColor=362A35"><source media="(prefers-color-scheme: light)" srcset="https://img.shields.io/github/actions/workflow/status/graphrpc/jsontext/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=6E4C5E&label=ci&labelColor=F5E4EA"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/graphrpc/jsontext/ci.yml?branch=main&style=flat&logo=githubactions&logoColor=6E4C5E&label=ci&labelColor=F5E4EA" height="24"></picture></a>
  <a href="#license"><picture><source media="(prefers-color-scheme: dark)" srcset="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-BC917C?style=flat&labelColor=362A35"><source media="(prefers-color-scheme: light)" srcset="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-F1DFD2?style=flat&labelColor=F5E4EA"><img alt="License" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-F1DFD2?style=flat&labelColor=F5E4EA" height="24"></picture></a>
</p>

**Zero-copy, zero-allocation, `#![forbid(unsafe_code)]` RFC 8259 JSON cursor and writer for Rust.**

Reads and writes JSON directly over caller buffers — no value tree, no hidden copies, and bounded work on untrusted input.

</div>

---

Reads and writes JSON over the text itself. There is no tree of values, and nothing is copied: a
cursor walks one text and lends what it finds.

- **Strict.** RFC 8259 and nothing else: no comments, no trailing comma, no lone surrogate. An error
  has its kind and the offset of the byte.
- **Without allocations,** on every road, the refusing ones too. Each buffer is the caller's.
- **Without `unsafe`.** What depends on the processor is in [memspan](https://crates.io/crates/memspan).
- **Bounded.** The depth, the length of a text and that of a number have limits, and the work grows
  with the length of the input alone.

The crate is being built. It reads JSON and writes it into a caller's buffer.

## Reading

A `Cursor` is a place in a text. Its operations pass what stands there, and one that fails has not
moved. A reader of known messages guesses the names in their usual order, and looks up the others in a
table that the compiler has built:

```rust
use jsontext::{Cursor, Digits, Error, Limits, Names, Word};

static NAMES: Names<2> = Names::new(["sensor", "mean"]).unwrap();
const SENSOR: Word = Word::new("sensor").unwrap();

/// The sensor, and the mean of its readings, which the message has between quotes.
fn read(text: &str) -> Result<(Option<&str>, Option<Digits<u64>>), Error> {
  let mut cursor = Cursor::new(text, Limits::new());
  let (mut sensor, mut mean) = (None, None);
  let mut more = cursor.enter_object()?;
  if more && cursor.key_is(&SENSOR) {
    sensor = cursor.text()?.plain();
    more = cursor.next_member()?;
  }
  while more {
    let name = cursor.key()?;
    match NAMES.index_of(&name) {
      Some(0) => sensor = cursor.text()?.plain(),
      Some(_) => mean = Some(cursor.quoted_digits()?),
      None => cursor.pass()?,
    }
    more = cursor.next_member()?;
  }
  cursor.end()?;
  Ok((sensor, mean))
}

let message = r#"{"sensor":"north","range":["14.3047","120.5"],"mean":"14.3161"}"#;
assert_eq!(read(message).unwrap(), (Some("north"), Some(Digits::new(false, 143161, 4))));
```

- **`pass`** passes over a value and looks at its quotes, its brackets and its depth only. **`check`**
  checks all of it, and gives it as a type of its own, `Checked`.
- **`find`** passes over members up to the next one that is wanted. Which are wanted is asked at each
  known name, so it may be known only when the program runs.
- **`leave`** and **`finish`** stop behind the last field that is wanted, and still say where the
  message ends.

## Writing

`Writer` takes a `Room`, which is bytes of the caller to write into. It writes constant syntax and
values into them, and returns the written text. A value that does not fit returns `Full` without
changing the written prefix.

```rust
use jsontext::{Room, Writer};

let mut bytes = [0u8; 64];
let mut writer = Writer::new(Room::new(&mut bytes));
writer.raw(r#"{"sensor":"#).unwrap();
writer.text("north").unwrap();
writer.raw(",\"mean\":").unwrap();
writer.int(42u64).unwrap();
writer.raw("}").unwrap();
assert_eq!(writer.finish(), r#"{"sensor":"north","mean":42}"#);
```

Nobody has to fill the bytes with zeroes first: `Room::uninit` takes uninitialized ones.
`Text::unescape` writes what a checked text means into a room, and gives back the room that is left.

`is_template` checks constant template parts at compile time. In debug builds the writer also checks
the order in which its parts and values are written. `escaped` yields the pieces for a different
kind of sink.

## Input from others

The work grows with the length of a text, and nothing in it makes it grow faster: a look-up of a name
compares one name, no value is read twice, and the depth is counted for what is passed over, too.

But a text of the smallest tokens costs more for each byte than an ordinary one, and that weighs most
for a reader that usually passes over nearly everything. It is cheap on ordinary messages, and on the
worst ones it costs as much as any other. Who sizes a machine by such a reader has to reckon with
that, and not with its ordinary messages.

## Features

| Feature | Default | What it adds |
| --- | --- | --- |
| `std` | yes | the processor's vector instructions are found when the program runs |

Without it the crate uses the instructions that the build's target promises. It is `no_std` either
way.

## MSRV

MSRV: **1.95** (Edition 2024).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
