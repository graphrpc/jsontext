use std::{format, string::String, vec::Vec};

use super::*;
use crate::{Cursor, Limits, Names, Word, exact, limits::ANY};

static KNOWN_TABLE: Names<10> = Names::new([
  "",
  "a",
  "mean",
  "sensor",
  "0123456",
  "01234567",
  "0123456789abcd",
  "0123456789abcde",
  "0123456789abcdef",
  "\u{e9}",
])
.unwrap();

/// Whatever an inline half accepts at any place of `text`, its exact half gives, too. An error of the
/// exact half is a finding here, and not an answer. Returns how many times one has accepted.
fn compare(text: &str) -> usize {
  let bytes = text.as_bytes();
  let mut accepted = 0;
  type Answer = Option<(usize, usize)>;
  let mut same = |half: &str, at: usize, inline: Answer, exact: Answer| {
    if inline.is_some() {
      assert_eq!(inline, exact, "{half} at {at} of {text:?}");
      accepted += 1;
    }
  };
  let none = Limits::new();
  for at in 0..=bytes.len() {
    let near = near(bytes, at).map(|(byte, place)| {
      assert_eq!(bytes[place], byte);
      (place, 0)
    });
    same("near", at, near, Some((scan::blanks(bytes, at), 0)));

    for object in [true, false] {
      // Behind a closing bracket the white space is still to be passed.
      let settled = |(inside, place): (bool, usize)| {
        let place = if inside {
          place
        } else {
          scan::blanks(bytes, place)
        };
        (usize::from(inside), place)
      };
      let as_numbers = |(inside, place): (bool, usize)| (usize::from(inside), place);
      let inline = enter(bytes, at, object).map(settled);
      let exact = exact::enter(bytes, at, object, 0, none)
        .ok()
        .map(as_numbers);
      same("enter", at, inline, exact);
      let inline = next(bytes, at, object).map(settled);
      let exact = exact::next(bytes, at, object, 1).ok().map(as_numbers);
      same("next", at, inline, exact);
    }

    for limit in [ANY, 0, 7, 8, 14, 15, 16] {
      let inline = self::text(bytes, at, limit).map(|end| (end, 0));
      let exact = exact::text(bytes, at, limit).ok();
      let exact = exact.map(|text| (text.end, usize::from(text.escaped)));
      same("text", at, inline, exact);
      let inline = key(bytes, at, limit);
      let exact = exact::key(bytes, at, limit).ok();
      let exact = exact.filter(|(name, _)| !name.escaped);
      same(
        "key",
        at,
        inline,
        exact.map(|(name, value)| (name.end, value)),
      );
    }

    let inline_known = match known(bytes, at, KNOWN_TABLE.table()) {
      Known::Found(number, value) => Some((number, value)),
      Known::Other(value) => Some((usize::MAX, value)),
      Known::Unsure => None,
    };
    let exact_known = exact::key(bytes, at, ANY).ok().and_then(|(name, value)| {
      let raw = bytes.get(at + 1..name.end)?;
      let number = KNOWN_TABLE
        .table()
        .find(raw, name.escaped)
        .unwrap_or(usize::MAX);
      Some((number, value))
    });
    same("known", at, inline_known, exact_known);

    for spelled in ["true", "false", "null"] {
      let inline = word(bytes, at, spelled.as_bytes()).map(|behind| (behind, 0));
      let exact = exact::literal(bytes, at).ok().map(|behind| (behind, 0));
      same(spelled, at, inline, exact);
    }

    let inline = empty(bytes, at).map(|behind| (behind, 0));
    let exact = exact::pass(bytes, at, 0, none)
      .ok()
      .map(|behind| (behind, 0));
    same("empty", at, inline, exact);
    let inline = close(bytes, at).map(|behind| (behind, 0));
    let exact = exact::close(bytes, at, 1, 1).ok().map(|behind| (behind, 0));
    same("close", at, inline, exact);
  }
  accepted
}

#[test]
fn word_guesses_match_literal_prefix() {
  fn compare_guess(name: &str, candidate: &str) {
    let word = Word::new(name).unwrap();
    let input = format!(" \t{candidate}");
    for key in [false, true] {
      let spelled = if key { word.as_key() } else { word.as_text() };
      let mut cursor = Cursor::new(&input, Limits::new().with_text(0));
      let before = cursor.at();
      let expected = candidate.as_bytes().starts_with(spelled);
      let expected_at = if expected {
        let mut at = before + spelled.len();
        while matches!(input.as_bytes().get(at), Some(b' ' | b'\t' | b'\n' | b'\r')) {
          at += 1;
        }
        at
      } else {
        before
      };
      let actual = if key {
        cursor.key_is(&word)
      } else {
        cursor.text_is(&word)
      };
      assert_eq!(actual, expected, "{name:?}, {candidate:?}, key {key}");
      assert_eq!(
        cursor.at(),
        expected_at,
        "{name:?}, {candidate:?}, key {key}"
      );
    }
  }

  for length in 0..=61 {
    let name = "a".repeat(length);
    let spelling = format!("\"{name}\":");
    for at in 0..=spelling.len() {
      compare_guess(&name, &spelling[..at]);
      if at < spelling.len() {
        let mut changed = spelling.as_bytes().to_vec();
        changed[at] = b'x';
        compare_guess(&name, &String::from_utf8(changed).unwrap());
      }
    }
    compare_guess(&name, &format!("{spelling} \t!"));
  }
  for candidate in ["\"é漢😀\":0", "\"é漢😀\" 0", "\"è漢😀\":0", "\"é漢\":0"] {
    compare_guess("é漢😀", candidate);
  }
}

/// Pieces of texts. A row of them is seldom valid, and has every pair of tokens in it.
const PIECES: [&str; 30] = [
  "{",
  "}",
  "[",
  "]",
  ",",
  ":",
  "\"",
  "\"\"",
  "\"a\"",
  "\"mean\":",
  "\"mean\" :",
  "\"0123456\"",
  "\"01234567\"",
  "\"0123456789abcd\"",
  "\"0123456789abcde\"",
  "\"0123456789abcdef\"",
  "\"0123456789abcde\":",
  "\"\u{e9}\"",
  "\"\\n\"",
  "\"a\\\"b\"",
  "\"\n\"",
  "\\",
  " ",
  "  ",
  "\n",
  "\t",
  "true",
  "false",
  "null",
  "17",
];

#[test]
fn rows_of_tokens() {
  let mut state = 7u64;
  let mut below = |end: usize| {
    state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
    (state >> 33) as usize % end
  };
  let mut accepted = 0;
  let rounds = if cfg!(miri) { 20 } else { 20_000 };
  for _ in 0..rounds {
    let length = 1 + below(12);
    let text: String = (0..length).map(|_| PIECES[below(PIECES.len())]).collect();
    accepted += compare(&text);
  }
  assert!(accepted > 20 * rounds, "{accepted}");
}

/// Texts of 0 to 20 bytes, each with 0 to 20 bytes behind it, and a byte in it that stops the scan at
/// every place. The inline half looks at 17 bytes, and takes what it can.
#[test]
fn every_window() {
  // Under Miri only the edges.
  let some = |edges: &[usize]| {
    let all = (0..=20).filter(|place| !cfg!(miri) || edges.contains(place));
    all.collect::<Vec<_>>()
  };
  for length in some(&[0, 15, 16]) {
    for behind in some(&[0, 1, 14, 15]) {
      let mut text = String::from("\"");
      text.push_str(&"x".repeat(length));
      text.push('"');
      text.push_str(&"y".repeat(behind));
      compare(&text);
      for limit in [ANY, 0, 10, 15] {
        let fits = length <= 15 && length + 2 + behind >= 17 && length as u32 <= limit;
        let expected = fits.then_some(length + 1);
        assert_eq!(
          self::text(text.as_bytes(), 0, limit),
          expected,
          "{text} with {limit}"
        );
      }
      for at in some(&[1, 8, 9, 16]) {
        if !(1..=length).contains(&at) {
          continue;
        }
        for stop in ["\\", "\"", "\n", "\u{7f}"] {
          text.replace_range(at..=at, stop);
          compare(&text);
        }
        text.replace_range(at..=at, "x");
      }
    }
  }
}

/// A reader that has the inline halves alone. The place behind the value, or `None` if one of them is
/// not sure.
fn read(bytes: &[u8]) -> Option<usize> {
  let mut open = Vec::new();
  let mut at = 0;
  loop {
    // A value stands here.
    at = match *bytes.get(at)? {
      bracket @ (b'{' | b'[') => {
        let object = bracket == b'{';
        let (inside, place) = enter(bytes, at, object)?;
        if inside {
          open.push(object);
          at = if object {
            key(bytes, place, ANY)?.1
          } else {
            place
          };
          continue;
        }
        place
      }
      b'"' => text(bytes, at, ANY)? + 1,
      _ => ["true", "false", "null"]
        .iter()
        .find_map(|spelled| word(bytes, at, spelled.as_bytes()))?,
    };
    // And here what follows it.
    loop {
      let Some(&object) = open.last() else {
        return Some(at);
      };
      let (more, place) = next(bytes, near(bytes, at)?.1, object)?;
      if more {
        at = if object {
          key(bytes, place, ANY)?.1
        } else {
          place
        };
        break;
      }
      at = place;
      open.pop();
    }
  }
}

/// An ordinary message goes the short way at every token. Otherwise the inline halves would be right
/// and of no use.
#[test]
fn an_ordinary_message() {
  for message in [
    r#"{"station":"gauge","body":{"sensor":"ABC","range":["14.3047","120.5"],"wet":true},"log":[]}"#,
    r#"{"station": "gauge", "body": {"sensor": "ABC", "range": ["14.3047", "120.5"], "wet": true}, "log": []}"#,
    r#"[[], {}, null, [false], {"a": "", "0123456789abcde": {"b": "0123456789abcde"}}]"#,
  ] {
    // The last 16 bytes of a text go the long way.
    let text = format!("{message}{:16}", "");
    assert_eq!(read(text.as_bytes()), Some(message.len()), "{message}");
  }
}

/// More than one blank, a longer text and an escape are for the exact halves.
#[test]
fn what_is_not_sure() {
  let behind = " ".repeat(20);
  let not_sure =
    |text: &str| assert_eq!(read(format!("{text}{behind}").as_bytes()), None, "{text}");
  for text in [
    "[  true]",
    "[\ttrue]",
    "[true  ]",
    "[true,  true]",
    "\"0123456789abcdef\"",
    "\"a\\n\"",
    "{\"a\" : null}",
    "{\"a\":  null}",
    "[7]",
  ] {
    not_sure(text);
  }
}

#[test]
fn words_cover_every_byte_and_do_not_read_past_the_end() {
  for length in 0..=65 {
    let spelling: Vec<u8> = (0..length)
      .map(|place| (place as u8).wrapping_mul(37).wrapping_add(19))
      .collect();
    for at in 0..=9 {
      let mut bytes = std::vec![0xff; at];
      bytes.extend_from_slice(&spelling);
      bytes.extend_from_slice(b"extra");
      assert_eq!(word(&bytes, at, &spelling), Some(at + length));
      for place in 0..length {
        bytes[at + place] ^= 0x80;
        assert_eq!(word(&bytes, at, &spelling), None, "{length} {at} {place}");
        bytes[at + place] ^= 0x80;
      }
      for available in 0..length {
        assert_eq!(word(&bytes[..at + available], at, &spelling), None);
      }
    }
  }
  assert_eq!(word(b"", 0, b""), Some(0));
  assert_eq!(word(b"", 1, b""), None);
  assert_eq!(word(b"", usize::MAX, b"a"), None);
}

#[test]
fn known_matches_every_length_and_boundary() {
  let some = |edges: &[usize]| {
    (0..=20)
      .filter(|place| !cfg!(miri) || edges.contains(place))
      .collect::<Vec<_>>()
  };
  for length in some(&[0, 1, 7, 8, 9, 14, 15, 16, 20]) {
    let name = "k".repeat(length);
    let table = Names::new([name.as_str()]).unwrap();
    for behind in some(&[0, 1, 2, 7, 8, 9, 15, 16, 17, 20]) {
      for space in ["", " "] {
        let tail = "1".repeat(behind);
        let text = format!("\"{name}\":{space}{tail}");
        let bytes = text.as_bytes();
        let rest_len = bytes.len() - 1;
        let need_rest = if length <= 7 { 8 } else { 16 };
        let value_at = length + 3 + space.len();
        let expected = if length <= 15 && rest_len >= need_rest && value_at < bytes.len() {
          Known::Found(0, value_at)
        } else {
          Known::Unsure
        };
        assert_eq!(
          known(bytes, 0, table.table()),
          expected,
          "length={length} behind={behind} space={space:?} text={text:?}"
        );

        let unknown = "u".repeat(length);
        let unknown_text = format!("\"{unknown}\":{space}{tail}");
        let unknown_bytes = unknown_text.as_bytes();
        let expected_other = if length <= 15 && rest_len >= need_rest && value_at < bytes.len() {
          if length == 0 {
            Known::Found(0, value_at)
          } else {
            Known::Other(value_at)
          }
        } else {
          Known::Unsure
        };
        assert_eq!(
          known(unknown_bytes, 0, table.table()),
          expected_other,
          "unknown length={length} behind={behind} space={space:?} text={unknown_text:?}"
        );
      }
    }
    for bad in [
      format!("\"{name}\" :1                  "),
      format!("\"{name}\":  1                 "),
      format!("\"{name}\":\t1                  "),
      format!("\"{name}\\n\":1                "),
      format!("\"{name}\n\":1                 "),
    ] {
      assert_eq!(
        known(bad.as_bytes(), 0, table.table()),
        Known::Unsure,
        "{bad:?}"
      );
    }
  }
  let utf8 = Names::new(["é", "é漢😀", "éééééééa", "éééééééé"]).unwrap();
  for (idx, name) in ["é", "é漢😀", "éééééééa", "éééééééé"]
    .into_iter()
    .enumerate()
  {
    let text = format!("\"{name}\": 1                ");
    let expected = if name.len() <= 15 {
      Known::Found(idx, name.len() + 4)
    } else {
      Known::Unsure
    };
    assert_eq!(known(text.as_bytes(), 0, utf8.table()), expected, "{name}");
  }
}

#[test]
fn cursor_text_and_key_match_exact_on_fast_and_slow_paths() {
  let mut text_fast = 0usize;
  let mut text_slow = 0usize;
  let mut key_fast = 0usize;
  let mut key_slow = 0usize;

  let mut check_input = |input: &str, limit: u32| {
    let limits = Limits::new().with_text(limit);
    let bytes = input.as_bytes();

    // Cursor::text vs exact::text
    let mut cursor = Cursor::new(input, limits);
    let start = cursor.at();
    let is_fast = self::text(bytes, start, limit).is_some();
    if is_fast {
      text_fast += 1;
    } else {
      text_slow += 1;
    }
    match (cursor.text(), exact::text(bytes, start, limit)) {
      (Ok(actual), Ok(expected)) => {
        assert_eq!(actual.raw(), &input[start + 1..expected.end], "{input:?}");
        assert_eq!(actual.offset(), start, "{input:?}");
        assert_eq!(actual.is_escaped(), expected.escaped, "{input:?}");
        assert_eq!(
          cursor.at(),
          scan::blanks(bytes, expected.end + 1),
          "{input:?}"
        );
      }
      (Err(actual), Err(expected)) => {
        assert_eq!(actual, expected, "{input:?} limit={limit}");
        assert_eq!(cursor.at(), start, "text moved on error for {input:?}");
      }
      (actual, expected) => {
        panic!(
          "text mismatch on {input:?} limit={limit}: {actual:?} vs {:?}",
          expected.err()
        );
      }
    }

    // Cursor::key vs exact::key
    let mut cursor = Cursor::new(input, limits);
    let start = cursor.at();
    let is_fast = key(bytes, start, limit).is_some();
    if is_fast {
      key_fast += 1;
    } else {
      key_slow += 1;
    }
    match (cursor.key(), exact::key(bytes, start, limit)) {
      (Ok(actual), Ok((expected, value))) => {
        assert_eq!(actual.raw(), &input[start + 1..expected.end], "{input:?}");
        assert_eq!(actual.offset(), start, "{input:?}");
        assert_eq!(actual.is_escaped(), expected.escaped, "{input:?}");
        assert_eq!(cursor.at(), value, "{input:?}");
      }
      (Err(actual), Err(expected)) => {
        assert_eq!(actual, expected, "{input:?} limit={limit}");
        assert_eq!(cursor.at(), start, "key moved on error for {input:?}");
      }
      (actual, expected) => {
        panic!(
          "key mismatch on {input:?} limit={limit}: {actual:?} vs {:?}",
          expected.err()
        );
      }
    }
  };

  let lengths: &[usize] = if cfg!(miri) {
    &[0, 1, 7, 8, 15, 16, 17]
  } else {
    &[0, 1, 2, 7, 8, 9, 14, 15, 16, 17, 20]
  };
  let limits: &[u32] = if cfg!(miri) {
    &[0, 8, 15, ANY]
  } else {
    &[0, 1, 7, 8, 14, 15, 16, ANY]
  };
  let tails: &[&str] = if cfg!(miri) {
    &["", ":1", ": 1                ", ",0                "]
  } else {
    &[
      "",
      " ",
      "  ",
      ",0",
      ":1",
      ": 1",
      ":1                ",
      ": 1                ",
      ":  1               ",
      ":\t1                ",
      " :1                ",
      ",0                 ",
      " }                 ",
      "\n0                ",
    ]
  };

  for &length in lengths {
    let body = "a".repeat(length);
    for &tail in tails {
      let input = format!("\"{body}\"{tail}");
      for &limit in limits {
        check_input(&input, limit);
      }
      let spaced = format!("  \"{body}\"{tail}");
      check_input(&spaced, ANY);
      check_input(&spaced, 8);
    }
  }

  for body in [
    "é",
    "é漢😀",
    "aaaaaaaaaaaaaé",
    "aaaaaaaaaaaaaaé",
    "aaaaaaaaaaaaaaaé",
    r"a\nb",
    r#"a\"b"#,
    r"\u0041",
    r"\uD800\uDC00",
    r"\uD800",
    r"\uDC00",
    r"\q",
    "a\nb",
    "a\0b",
    "a\x1fb",
  ] {
    for suffix in [":1                ", ",0                ", ""] {
      let input = format!("\"{body}\"{suffix}");
      for &limit in limits {
        check_input(&input, limit);
      }
    }
  }

  for non_text in [
    "",
    "   ",
    "123                 ",
    "true                ",
    "null                ",
    "{}                  ",
    "\"unterminated       ",
    "\"unterminated\\",
  ] {
    for &limit in [0, 15, ANY] {
      check_input(non_text, limit);
    }
  }

  assert!(text_fast > 0 && text_slow > 0, "{text_fast} {text_slow}");
  assert!(key_fast > 0 && key_slow > 0, "{key_fast} {key_slow}");
}
