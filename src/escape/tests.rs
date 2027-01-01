use core::mem::MaybeUninit;

use std::{format, string::String, vec, vec::Vec};

use super::*;
use crate::{Cursor, Limits, Room};

/// Character by character.
fn plain(text: &str) -> String {
  let mut out = String::new();
  for character in text.chars() {
    match character {
      '"' => out.push_str("\\\""),
      '\\' => out.push_str("\\\\"),
      '\u{8}' => out.push_str("\\b"),
      '\u{c}' => out.push_str("\\f"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      '\0'..='\u{1f}' => out.push_str(&format!("\\u{:04x}", character as u32)),
      _ => out.push(character),
    }
  }
  out
}

fn compare(text: &str) {
  let pieces: Vec<_> = escaped(text).collect();
  let whole: String = pieces.concat();
  assert_eq!(whole, plain(text), "{text:?}");
  assert!(whole.len() <= 6 * text.len());
  // A reader has to get the same text back.
  let quoted = format!("\"{whole}\"");
  let mut cursor = Cursor::new(&quoted, Limits::new());
  assert!(cursor.text().unwrap().is(text), "{text:?}");
  cursor.end().unwrap();
}

#[test]
fn every_character_that_is_near_an_escape() {
  for character in ('\0'..='\u{100}').chain(['\u{2028}', '\u{ffff}', '\u{1f600}']) {
    compare(&String::from(character));
    compare(&format!("ab{character}cdefghijk{character}{character}l"));
  }
}

#[test]
fn stretches_of_every_length() {
  for length in 0..40 {
    let run = "x".repeat(length);
    compare(&run);
    compare(&format!("{run}\n{run}\"\\{run}"));
  }
}

/// Compute the writable prefix character by character, independently of the scanner.
fn writable_prefix(text: &str, capacity: usize) -> (usize, String) {
  let mut consumed = 0;
  let mut written = String::new();
  for character in text.chars() {
    let mut bytes = [0; 4];
    let input = character.encode_utf8(&mut bytes);
    let piece = plain(input);
    if written.len() + piece.len() > capacity {
      break;
    }
    written.push_str(&piece);
    consumed += input.len();
  }
  (consumed, written)
}

#[test]
fn every_capacity_stops_at_a_whole_character_and_escape() {
  let text = "aé漢😀\"\\\0\u{1f}\n/end";
  let length = plain(text).len();
  for capacity in 0..=length + 2 {
    let mut bytes = vec![MaybeUninit::uninit(); capacity];
    let mut out = StrWriter::new(Room::uninit(&mut bytes));
    let (expected_count, expected) = writable_prefix(text, capacity);
    assert_eq!(write(&mut out, text), expected_count, "capacity {capacity}");
    assert_eq!(out.as_str(), expected, "capacity {capacity}");
  }
}

#[test]
fn escape_and_capacity_at_block_edges() {
  let sizes: &[usize] = if cfg!(miri) {
    &[15, 64, 128]
  } else {
    &[15, 16, 31, 32, 63, 64, 65, 127, 128, 129]
  };
  for &size in sizes {
    let text = format!("{}é\n\\\"z", "x".repeat(size));
    for capacity in size.saturating_sub(1)..=size + 12 {
      let mut bytes = vec![MaybeUninit::uninit(); capacity];
      let mut out = StrWriter::new(Room::uninit(&mut bytes));
      let (expected_count, expected) = writable_prefix(&text, capacity);
      assert_eq!(
        write(&mut out, &text),
        expected_count,
        "size {size}, capacity {capacity}"
      );
      assert_eq!(out.as_str(), expected, "size {size}, capacity {capacity}");
    }
  }
}
