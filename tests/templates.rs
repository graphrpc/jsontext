//! Templates compared with a separate byte-by-byte JSON reader.

mod common;

use common::{Random, documents, plain, rounds};
use jsontext::{ErrorKind, Limits, is_template};

/// Fill a hole with text content inside a string and a string elsewhere.
fn filled(parts: &[&str]) -> String {
  let mut result = String::new();
  for (number, part) in parts.iter().enumerate() {
    if number != 0 {
      let (mut inside, mut taken) = (false, false);
      for byte in result.bytes() {
        match byte {
          _ if taken => taken = false,
          b'\\' if inside => taken = true,
          b'"' => inside = !inside,
          _ => {}
        }
      }
      result.push_str(if inside { "x" } else { "\"x\"" });
    }
    result.push_str(part);
  }
  result
}

/// Whole values, names, and parts of strings can be removed from a valid document.
fn token_holes<'a>(text: &'a str, tokens: &[plain::Token], random: &mut Random) -> Vec<&'a str> {
  let mut open = Vec::new();
  let mut spans = Vec::new();
  for &token in tokens {
    match token {
      plain::Token::Open(start) => open.push(start),
      plain::Token::Close(end) => spans.push((open.pop().unwrap(), end + 1, false)),
      plain::Token::Name(start, end) | plain::Token::Text(start, end) => {
        spans.push((start, end, true));
      }
      plain::Token::Number(start, end) | plain::Token::Word(start, end) => {
        spans.push((start, end, false));
      }
    }
  }
  spans.sort_unstable();
  let mut parts = Vec::new();
  let mut previous = 0;
  for (mut start, mut end, string) in spans {
    if start < previous || !random.chance(30) {
      continue;
    }
    if string && random.chance(60) {
      let first = start + 1;
      end -= 1;
      start = text.floor_char_boundary(first + random.below(end - first + 1));
    }
    parts.push(&text[previous..start]);
    previous = end;
  }
  parts.push(&text[previous..]);
  parts
}

/// Holes of zero to six bytes, cut only at UTF-8 boundaries.
fn arbitrary_holes<'a>(text: &'a str, random: &mut Random) -> Vec<&'a str> {
  let mut spans = Vec::new();
  for _ in 0..random.below(4) {
    let start = text.floor_char_boundary(random.below(text.len() + 1));
    let end = text.floor_char_boundary(text.len().min(start + random.below(7)));
    spans.push((start, end));
  }
  spans.sort_unstable();
  let mut parts = Vec::new();
  let mut previous = 0;
  for (start, end) in spans {
    if start >= previous {
      parts.push(&text[previous..start]);
      previous = end;
    }
  }
  parts.push(&text[previous..]);
  parts
}

fn soup(random: &mut Random) -> String {
  let mut text = String::new();
  for _ in 0..random.below(80) {
    text.push(char::from(random.pick(b"\"\\{}[]:, x\n012tfn")));
  }
  text
}

#[test]
fn generated_templates_match_the_independent_reader() {
  let mut random = Random::new(0x7465_6d70_6c61_7465);
  let count = rounds(213_187);
  let mut compared = 0;
  let mut kinds = [0; 3];
  let mut with_holes = 0;
  while compared < count {
    let kind = compared % 3;
    let document = if kind == 2 {
      soup(&mut random)
    } else {
      let valid = documents::valid(&mut random);
      if valid.len() > 400 {
        continue;
      }
      if kind == 1 {
        documents::broken(&mut random, &valid)
      } else {
        valid
      }
    };
    let parts = if kind == 0 {
      let (tokens, fault) = plain::read(&document, Limits::new());
      if fault.is_some() {
        continue;
      }
      token_holes(&document, &tokens, &mut random)
    } else {
      arbitrary_holes(&document, &mut random)
    };
    let complete = filled(&parts);
    let (_, fault) = plain::read(&complete, Limits::new());
    let actual = is_template(&parts);
    // Constant parts are allowed to contain one half of a surrogate pair.
    if actual && matches!(fault, Some((ErrorKind::LoneSurrogate, _))) {
      continue;
    }
    assert_eq!(
      actual,
      fault.is_none(),
      "{parts:?} filled as {complete:?}: {fault:?}"
    );
    kinds[kind] += 1;
    with_holes += usize::from(parts.len() > 1);
    compared += 1;
  }
  assert_eq!(compared, count);
  assert!(kinds.iter().all(|&seen| seen >= count / 3));
  assert!(with_holes > count / 3);
}

#[test]
fn whole_values_names_interiors_and_incomplete_escapes() {
  for parts in [
    &["", ""][..],
    &["{", ":", "}"][..],
    &["{\"a\":", ",\"b\":", "}"][..],
    &["{\"a\":\"before", "after\"}"][..],
    &["[", ",", "]"][..],
  ] {
    assert!(is_template(parts), "{parts:?}");
    assert!(plain::read(&filled(parts), Limits::new()).1.is_none());
  }
  for parts in [
    &["\"\\", "n\""][..],
    &["\"\\u0", "123\""][..],
    &["{\"a\"", "0}"][..],
    &["[1", ",2]"][..],
    &["{", "}"][..],
  ] {
    assert!(!is_template(parts), "{parts:?}");
  }
  let lone = [r#""\ud800""#];
  assert!(is_template(&lone));
  assert!(matches!(
    plain::read(lone[0], Limits::new()).1,
    Some((ErrorKind::LoneSurrogate, _))
  ));
}
