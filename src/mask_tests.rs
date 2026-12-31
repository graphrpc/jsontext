//! The mask walks against the byte walks, including their kept words.

use core::fmt::Debug;
use std::{format, fs, vec, vec::Vec};

use memspan::{Tier, TierKind};

use crate::{Cursor, Error, ErrorKind, Kind, Limits, Names, Piece};

#[path = "mask_tests/text_with.rs"]
pub(crate) mod text_with;

#[path = "mask_tests/documents.rs"]
mod documents;
#[allow(
  dead_code,
  reason = "the cost harness uses the calibration readers as well"
)]
#[path = "mask_tests/patterns.rs"]
mod patterns;
#[path = "mask_tests/random.rs"]
mod random;

use patterns::Reader;
use random::Random;

static NAMES: Names<8> =
  Names::new(["a", "mm", "mean", "first", "sensor", "rainfall24", "", "k"]).unwrap();

fn tiers() -> Vec<Tier> {
  let current = Tier::current();
  let mut all = vec![current];
  for kind in [
    TierKind::Avx2,
    TierKind::Sse2,
    TierKind::Neon,
    TierKind::Scalar,
  ] {
    let tier = current.at_most(kind);
    if !all.contains(&tier) {
      all.push(tier);
    }
  }
  all
}

fn pair(text: &str, limits: Limits, tier: Tier) -> (Cursor<'_>, Cursor<'_>) {
  let mut bytes = Cursor::new(text, limits);
  bytes.force_tier(None);
  let mut masks = Cursor::new(text, limits);
  masks.force_tier(Some(tier));
  (bytes, masks)
}

fn state(cursor: &Cursor<'_>) -> (usize, u32) {
  (cursor.at(), cursor.depth())
}

/// Errors must leave both cursors in their original positions.
fn step<'a, T: Debug + PartialEq>(
  bytes: &mut Cursor<'a>,
  masks: &mut Cursor<'a>,
  operation: impl Fn(&mut Cursor<'a>) -> Result<T, Error>,
) -> Result<T, Error> {
  let before = state(bytes);
  assert_eq!(state(masks), before);
  let expected = operation(bytes);
  let observed = operation(masks);
  assert_eq!(observed, expected);
  if expected.is_err() {
    assert_eq!(state(bytes), before, "byte walk moved on error");
    assert_eq!(state(masks), before, "mask walk moved on error");
  }
  assert_eq!(state(masks), state(bytes));
  expected
}

fn text<'a>(bytes: &mut Cursor<'a>, masks: &mut Cursor<'a>) -> Result<(), Error> {
  text_with::compare(masks);
  step(bytes, masks, |cursor| {
    cursor
      .text()
      .map(|text| (text.raw(), text.offset(), text.is_escaped()))
  })?;
  Ok(())
}

fn key<'a>(bytes: &mut Cursor<'a>, masks: &mut Cursor<'a>) -> Result<(), Error> {
  step(bytes, masks, |cursor| {
    cursor
      .key()
      .map(|text| (text.raw(), text.offset(), text.is_escaped()))
  })?;
  Ok(())
}

fn find<'a>(
  bytes: &mut Cursor<'a>,
  masks: &mut Cursor<'a>,
  wanted: u64,
) -> (Result<Option<usize>, Error>, Vec<usize>) {
  let before = state(bytes);
  assert_eq!(state(masks), before);
  let mut expected_asked = Vec::new();
  let mut observed_asked = Vec::new();
  let expected = bytes.find(&NAMES, |number| {
    expected_asked.push(number);
    wanted >> number & 1 == 1
  });
  let observed = masks.find(&NAMES, |number| {
    observed_asked.push(number);
    wanted >> number & 1 == 1
  });
  assert_eq!(observed, expected);
  assert_eq!(observed_asked, expected_asked);
  if expected.is_err() {
    assert_eq!(state(bytes), before, "byte find moved on error");
    assert_eq!(state(masks), before, "mask find moved on error");
  }
  assert_eq!(state(masks), state(bytes));
  (expected, expected_asked)
}

/// A strict member-by-member reference for `find` on valid objects.
fn member_find(cursor: &mut Cursor<'_>, wanted: u64) -> (Result<Option<usize>, Error>, Vec<usize>) {
  let mut asked = Vec::new();
  let result = (|| {
    loop {
      let name = cursor.key()?;
      if let Some(number) = NAMES.index_of(&name) {
        asked.push(number);
        if wanted >> number & 1 == 1 {
          return Ok(Some(number));
        }
      }
      cursor.check()?;
      if !cursor.next_member()? {
        return Ok(None);
      }
    }
  })();
  (result, asked)
}

/// Reads one value, sometimes passing it instead. `open` records the containers entered here.
fn value<'a>(
  bytes: &mut Cursor<'a>,
  masks: &mut Cursor<'a>,
  random: &mut Random,
  open: &mut Vec<bool>,
) -> Result<bool, Error> {
  let kind = step(bytes, masks, |cursor| cursor.kind())?;
  if random.chance(30) {
    step(bytes, masks, Cursor::pass)?;
    return Ok(false);
  }
  match kind {
    Kind::Object | Kind::Array => {
      let object = kind == Kind::Object;
      let more = step(bytes, masks, |cursor| {
        if object {
          cursor.enter_object()
        } else {
          cursor.enter_array()
        }
      })?;
      if more {
        open.push(object);
      }
      Ok(more)
    }
    Kind::Text => {
      text(bytes, masks)?;
      Ok(false)
    }
    Kind::Number => {
      step(bytes, masks, |cursor| cursor.number())?;
      Ok(false)
    }
    Kind::Bool => {
      step(bytes, masks, Cursor::bool)?;
      Ok(false)
    }
    Kind::Null => {
      step(bytes, masks, Cursor::null)?;
      Ok(false)
    }
  }
}

fn drive(text: &str, limits: Limits, tier: Tier, seed: u64) -> Result<(), Error> {
  let (mut bytes, mut masks) = pair(text, limits, tier);
  let mut random = Random::new(seed);
  let mut open = Vec::new();
  let mut at_value = value(&mut bytes, &mut masks, &mut random, &mut open)?;
  for _ in 0..4096 {
    let Some(&object) = open.last() else {
      return step(&mut bytes, &mut masks, |cursor| cursor.end());
    };
    if !at_value {
      if random.chance(5) {
        step(&mut bytes, &mut masks, Cursor::leave)?;
        open.pop();
      } else {
        let more = step(&mut bytes, &mut masks, |cursor| {
          if object {
            cursor.next_member()
          } else {
            cursor.next_element()
          }
        })?;
        if more {
          at_value = true;
        } else {
          open.pop();
        }
      }
      continue;
    }
    let choice = random.below(100);
    if choice < 4 {
      step(&mut bytes, &mut masks, Cursor::finish)?;
      return step(&mut bytes, &mut masks, |cursor| cursor.end());
    }
    if choice < 12 {
      step(&mut bytes, &mut masks, Cursor::leave)?;
      open.pop();
      at_value = false;
      continue;
    }
    if object && choice < 34 {
      let (found, _) = find(&mut bytes, &mut masks, random.next());
      if found?.is_none() {
        open.pop();
        at_value = false;
        continue;
      }
    } else if object {
      key(&mut bytes, &mut masks)?;
    }
    at_value = value(&mut bytes, &mut masks, &mut random, &mut open)?;
  }
  step(&mut bytes, &mut masks, Cursor::finish)
}

#[test]
fn witness_backslash_carry() {
  let input = format!("[\"{}\\\"]x\"]", "x".repeat(62));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::pass), Ok(()));
    assert_eq!(bytes.at(), input.len());
  }
}

#[test]
fn witness_depth_limit() {
  let input = format!("[{}[]]", "x".repeat(70));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new().with_depth(1), tier);
    assert_eq!(
      step(&mut bytes, &mut masks, Cursor::pass),
      Err(Error::new(ErrorKind::TooDeep, 71))
    );
    assert_eq!(state(&bytes), (0, 0));
  }
}

#[test]
fn witness_cache_boundary_and_clone() {
  let input = format!("[[{}],[{}]]", "0".repeat(61), "0".repeat(70));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_array), Ok(true));
    assert_eq!(step(&mut bytes, &mut masks, Cursor::pass), Ok(()));
    assert_eq!(step(&mut bytes, &mut masks, Cursor::next_element), Ok(true));
    assert_eq!(bytes.at(), 65);
    let (mut bytes_clone, mut masks_clone) = (bytes.clone(), masks.clone());
    assert_eq!(step(&mut bytes, &mut masks, Cursor::pass), Ok(()));
    assert_eq!(
      step(&mut bytes_clone, &mut masks_clone, Cursor::pass),
      Ok(())
    );
    assert_eq!(state(&bytes_clone), state(&bytes));
    assert_eq!(bytes.at(), input.len() - 1);
  }
}

#[test]
fn witness_bracket_inside_string() {
  let input = format!("[\"{}]{}\"]", "x".repeat(10), "x".repeat(64));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::pass), Ok(()));
    assert_eq!(bytes.at(), input.len());
  }
}

#[test]
fn find_short_pairs_and_uncertain_text_match_the_byte_walk() {
  type Case = (&'static str, u64, usize, &'static [usize], &'static str);
  let cases: &[Case] = &[
    (
      r#""x":"v","a":"v","unknown":"v","a":"v","mm":7}"#,
      1 << 1,
      1,
      &[0, 0, 1],
      r#""mm":"#,
    ),
    (
      r#""x":"v","a":"a\"b","mm":7}"#,
      1 << 1,
      1,
      &[0, 1],
      r#""mm":"#,
    ),
    (
      r#""x":"v","a":"v","m\u006d":7}"#,
      1 << 1,
      1,
      &[0, 1],
      r#""m\u006d":"#,
    ),
    (
      concat!(r#""x":"v","a":"a"#, "\x01", r#"b","mm":7}"#),
      1 << 1,
      1,
      &[0, 1],
      r#""mm":"#,
    ),
    (r#""x":"a":3,"mm":7}"#, 1, 0, &[0], r#""a":"#),
    (r#""x":"v" "mm":7}"#, 1 << 1, 1, &[1], r#""mm":"#),
    (r#""x":"v","a" "mm":7}"#, 1 << 1, 1, &[1], r#""mm":"#),
    (r#""x":"a\"b","mm":7}"#, 1 << 1, 1, &[1], r#""mm":"#),
  ];
  for &(tail, wanted, number, expected_asked, marker) in cases {
    let input = format!("{{{}{tail}{}", " ".repeat(64), " ".repeat(17));
    let value = input.find(marker).unwrap() + marker.len();
    for tier in tiers() {
      let limits = Limits::new().with_text(0).with_number(0);
      let (mut bytes, mut masks) = pair(&input, limits, tier);
      assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
      let (found, asked) = find(&mut bytes, &mut masks, wanted);
      assert_eq!(found, Ok(Some(number)), "{tail:?} {tier:?}");
      assert_eq!(asked.as_slice(), expected_asked, "{tail:?} {tier:?}");
      assert_eq!(state(&bytes), (value, 1), "{tail:?} {tier:?}");
    }
  }
}

#[test]
fn find_short_pairs_roll_back_on_error() {
  let deep = format!(
    "{{{}\"x\":\"value\",\"a\":\"value\",\"mm\":[[0]]}}",
    " ".repeat(64)
  );
  let truncated = format!(
    "{{{}\"x\":\"value\",\"a\":\"value\",\"mm\":\"value\",\"a\":",
    " ".repeat(64)
  );
  let unclosed = format!("{{{}\"x\":\"value\",\"a\":\"unterminated", " ".repeat(64));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&deep, Limits::new().with_depth(2), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    let (result, asked) = find(&mut bytes, &mut masks, 0);
    assert_eq!(
      result,
      Err(Error::new(ErrorKind::TooDeep, deep.find("[[").unwrap() + 1))
    );
    assert_eq!(asked, [0, 1]);
    key(&mut bytes, &mut masks).unwrap();
    assert_eq!(step(&mut bytes, &mut masks, Cursor::pass), Ok(()));
    assert_eq!(step(&mut bytes, &mut masks, Cursor::next_member), Ok(true));
    assert_eq!(find(&mut bytes, &mut masks, 1).0, Ok(Some(0)));

    let (mut bytes, mut masks) = pair(&truncated, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    let (result, asked) = find(&mut bytes, &mut masks, 0);
    assert_eq!(
      result,
      Err(Error::new(ErrorKind::UnexpectedEnd, truncated.len()))
    );
    assert_eq!(asked, [0, 1, 0]);

    let (mut bytes, mut masks) = pair(&unclosed, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    let (result, asked) = find(&mut bytes, &mut masks, 0);
    assert_eq!(
      result,
      Err(Error::new(ErrorKind::UnexpectedEnd, unclosed.len()))
    );
    assert_eq!(asked, [0]);
  }
}

#[test]
fn find_still_checks_the_first_name() {
  let input = format!("{{{}\"bad\x01\":0,\"a\":7}}", " ".repeat(64));
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    let (result, asked) = find(&mut bytes, &mut masks, u64::MAX);
    assert_eq!(
      result,
      Err(Error::new(
        ErrorKind::ControlCharacter,
        input.find('\x01').unwrap()
      ))
    );
    assert!(asked.is_empty());
  }
}

#[test]
fn find_short_pairs_preserve_clones_for_leave_and_finish() {
  let input = format!(
    "{{{}\"x\":\"v\",\"a\":\"v\",\"unknown\":\"v\",\"a\":\"v\",\"mm\":7}}  ",
    " ".repeat(64)
  );
  for tier in tiers() {
    let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    assert_eq!(find(&mut bytes, &mut masks, 1 << 1).0, Ok(Some(1)));
    let (mut cloned_bytes, mut cloned_masks) = (bytes.clone(), masks.clone());
    assert_eq!(step(&mut bytes, &mut masks, Cursor::leave), Ok(()));
    assert_eq!(step(&mut bytes, &mut masks, |cursor| cursor.end()), Ok(()));
    assert_eq!(
      step(&mut cloned_bytes, &mut cloned_masks, Cursor::finish),
      Ok(())
    );
    assert_eq!(
      step(&mut cloned_bytes, &mut cloned_masks, |cursor| cursor.end()),
      Ok(())
    );
    assert_eq!(state(&bytes), state(&cloned_bytes));
  }
}

fn compare_array(input: &str, tier: Tier) {
  let limits = Limits::new().with_depth(4);
  let (mut bytes, mut masks) = pair(input, limits, tier);
  let _ = step(&mut bytes, &mut masks, Cursor::pass);

  let (mut bytes, mut masks) = pair(input, limits, tier);
  if step(&mut bytes, &mut masks, Cursor::enter_array) == Ok(true) {
    if bytes.kind() == Ok(Kind::Text) {
      let (mut plain_text, mut mask_text) = (bytes.clone(), masks.clone());
      let _ = text(&mut plain_text, &mut mask_text);
    }
    let (mut plain_left, mut mask_left) = (bytes.clone(), masks.clone());
    let _ = step(&mut plain_left, &mut mask_left, Cursor::leave);
    let _ = step(&mut bytes, &mut masks, Cursor::finish);
  }
}

fn compare_object(input: &str, tier: Tier) {
  let (mut bytes, mut masks) = pair(input, Limits::new().with_depth(4), tier);
  if step(&mut bytes, &mut masks, Cursor::enter_object) == Ok(true) {
    let _ = find(&mut bytes, &mut masks, u64::MAX);
  }
}

#[test]
#[ignore = "the complete edge matrix runs once in the mask comparison job"]
fn every_short_sequence_at_both_edges() {
  const ALPHABET: [u8; 9] = [b'"', b'\\', b'{', b'[', b'}', b']', b',', b'0', 1];
  let tiers = tiers();
  let mut array = [b'x'; 192];
  let mut object = [b'x'; 192];
  let mut count = 0usize;
  for edge in [64usize, 128] {
    for length in 0..=5usize {
      for mut code in 0..9usize.pow(length as u32) {
        let mut part = [0u8; 5];
        for byte in &mut part[..length] {
          *byte = ALPHABET[code % 9];
          code /= 9;
        }
        for cut in 0..=length {
          // `pass` starts just behind `[`, so its first block begins at byte 1.
          let at = edge + 1 - cut;
          for quoted in [false, true] {
            array.fill(b'x');
            array[0] = b'[';
            array[1] = if quoted { b'"' } else { b'0' };
            array[at..at + length].copy_from_slice(&part[..length]);
            let tail: &[u8] = if quoted { b"\"]]" } else { b"]]" };
            array[at + length..at + length + tail.len()].copy_from_slice(tail);
            let input = core::str::from_utf8(&array).unwrap();
            for &tier in &tiers {
              compare_array(input, tier);
            }
          }
          // A root string also starts its scan at byte 1.
          array.fill(b'x');
          array[0] = b'"';
          array[at..at + length].copy_from_slice(&part[..length]);
          array[at + length] = b'"';
          let input = core::str::from_utf8(&array).unwrap();
          for &tier in &tiers {
            let (mut bytes, mut masks) = pair(input, Limits::new(), tier);
            let _ = text(&mut bytes, &mut masks);
          }

          // `find` starts behind the first key, at the value at byte 5.
          let at = edge + 5 - cut;
          object.fill(b'x');
          object[..8].copy_from_slice(br#"{"b":0,""#);
          object[at..at + length].copy_from_slice(&part[..length]);
          let tail = b"\":0,\"a\":1}";
          object[at + length..at + length + tail.len()].copy_from_slice(tail);
          let input = core::str::from_utf8(&object).unwrap();
          for &tier in &tiers {
            compare_object(input, tier);
          }
          count += 1;
        }
      }
    }
  }
  assert_eq!(count, 780_554);
}

#[test]
#[ignore = "the complete edge matrix runs once in the mask comparison job"]
fn slash_runs_and_escapes_at_edges() {
  let tiers = tiers();
  let mut runs = 0usize;
  for edge in [64usize, 128] {
    for run in 0..=130 {
      for offset in 0..=64 {
        let lead = edge - 64 + offset;
        let input = format!("[\"{}{}\"]x\"]", "x".repeat(lead), "\\".repeat(run));
        for &tier in &tiers {
          compare_array(&input, tier);
        }
        runs += 1;
      }
    }
  }
  assert_eq!(runs, 2 * 131 * 65);

  let escapes = [
    r#"\""#,
    r"\\",
    r"\/",
    r"\n",
    r"\u0022",
    r"\u005c",
    r"\ud83d\ude00",
    r"\uDBFF\uDFFF",
    r"\x",
    r#"\u12"4"#,
    r"\ud83d",
    r"\ud83d\n",
    r"\ud83d\u0041",
    r"\ude00",
    r"\ud83d\ud83d",
    r"\u",
    r"\ud83d\u",
    r"\ud83d\ude0",
    r#"\ud83d\ude"0"#,
    "\u{1f}",
    "\\",
  ];
  for edge in [64usize, 128] {
    for lead in edge - 16..=edge + 2 {
      for escape in escapes {
        for suffix in ["\"", "x\"", ""] {
          let input = format!(
            "\"{}{}{}{}",
            "x".repeat(lead - 1),
            escape,
            suffix,
            " ".repeat(192)
          );
          for &tier in &tiers {
            let (mut bytes, mut masks) = pair(&input, Limits::new(), tier);
            let _ = text(&mut bytes, &mut masks);
          }
        }
      }
    }
  }
}

#[test]
#[ignore = "two million drives run once in the mask comparison job"]
fn random_readers_and_finds() {
  const CASES: usize = 1_000_000;
  let tiers = tiers();
  let mut random = Random::new(0xA112_0261_2255);
  let mut long = 0usize;
  for number in 0..CASES {
    let input = if number % 4 == 0 {
      documents::any(&mut random)
    } else {
      let original = documents::valid(&mut random);
      if number % 2 == 0 {
        original
      } else {
        documents::broken(&mut random, &original)
      }
    };
    long += usize::from(input.len() >= 64);
    let limits = documents::limits(&mut random);
    let seed = random.next();
    // Keep the four input choices together before rotating tiers.
    let _ = drive(&input, limits, tiers[(number / 4) % tiers.len()], seed);
  }
  assert!(long > 100_000, "too few long random texts: {long}");

  let mut successes = 0usize;
  let mut errors = 0usize;
  let mut callbacks = 0usize;
  for number in 0..CASES {
    let original = documents::valid(&mut random);
    let input = if number % 2 == 0 {
      original
    } else {
      documents::broken(&mut random, &original)
    };
    let lead = 64 + random.below(64);
    let input = format!(
      "{{\"x\":\"{}\",\"y\":{},\"a\":0,\"mm\":[]}}",
      "x".repeat(lead),
      input
    );
    let limits = Limits::new().with_depth(random.pick(&[1, 2, 3, 5, 30, 64, 1024]));
    // Give each tier both a valid and a mutated input before rotating.
    let (mut bytes, mut masks) = pair(&input, limits, tiers[(number / 2) % tiers.len()]);
    assert_eq!(step(&mut bytes, &mut masks, Cursor::enter_object), Ok(true));
    let mut selection = random.next();
    for _ in 0..4 {
      let mut member = bytes.clone();
      let (got, asked) = find(&mut bytes, &mut masks, selection);
      callbacks += asked.len();
      if number % 2 == 0 {
        let (expected, member_asked) = member_find(&mut member, selection);
        assert_eq!(got, expected, "case {number}");
        assert_eq!(asked, member_asked, "case {number}");
        if got.is_ok() {
          assert_eq!(state(&bytes), state(&member), "case {number}");
        }
      }
      let found = match got {
        Ok(Some(found)) => {
          successes += 1;
          found
        }
        Ok(None) => {
          successes += 1;
          break;
        }
        Err(_) => {
          errors += 1;
          break;
        }
      };
      selection &= !(1u64 << found);
      if step(&mut bytes, &mut masks, Cursor::pass).is_err() {
        break;
      }
      if step(&mut bytes, &mut masks, Cursor::next_member) != Ok(true) {
        break;
      }
    }
  }
  assert!(
    successes > 0 && errors > 0 && callbacks > 0,
    "{successes} {errors} {callbacks}"
  );
}

fn read_all<'a>(bytes: &mut Cursor<'a>, masks: &mut Cursor<'a>) -> Result<(), Error> {
  match step(bytes, masks, |cursor| cursor.kind())? {
    Kind::Object => {
      let mut more = step(bytes, masks, Cursor::enter_object)?;
      while more {
        key(bytes, masks)?;
        read_all(bytes, masks)?;
        more = step(bytes, masks, Cursor::next_member)?;
      }
    }
    Kind::Array => {
      let mut more = step(bytes, masks, Cursor::enter_array)?;
      while more {
        read_all(bytes, masks)?;
        more = step(bytes, masks, Cursor::next_element)?;
      }
    }
    Kind::Text => text(bytes, masks)?,
    Kind::Number => {
      step(bytes, masks, |cursor| cursor.number())?;
    }
    Kind::Bool => {
      step(bytes, masks, Cursor::bool)?;
    }
    Kind::Null => {
      step(bytes, masks, Cursor::null)?;
    }
  }
  Ok(())
}

fn read_element<'a>(
  bytes: &mut Cursor<'a>,
  masks: &mut Cursor<'a>,
  reader: Reader,
) -> Result<(), Error> {
  let level = bytes.depth();
  match reader {
    Reader::Each => {
      step(bytes, masks, Cursor::pass)?;
    }
    Reader::Field => {
      if step(bytes, masks, |cursor| cursor.kind())? != Kind::Object {
        step(bytes, masks, Cursor::pass)?;
      } else if step(bytes, masks, Cursor::enter_object)? {
        if find(bytes, masks, u64::MAX).0?.is_some() {
          step(bytes, masks, Cursor::pass)?;
        }
        while bytes.depth() > level {
          step(bytes, masks, Cursor::leave)?;
        }
      }
    }
    Reader::Early => {
      loop {
        match step(bytes, masks, |cursor| cursor.kind())? {
          Kind::Object => {
            if !step(bytes, masks, Cursor::enter_object)? {
              break;
            }
            key(bytes, masks)?;
          }
          Kind::Array => {
            if !step(bytes, masks, Cursor::enter_array)? {
              break;
            }
          }
          _ => {
            step(bytes, masks, Cursor::pass)?;
            break;
          }
        }
      }
      while bytes.depth() > level {
        step(bytes, masks, Cursor::leave)?;
      }
    }
    _ => unreachable!(),
  }
  Ok(())
}

fn read_items<'a>(
  bytes: &mut Cursor<'a>,
  masks: &mut Cursor<'a>,
  reader: Reader,
) -> Result<(), Error> {
  let object = match step(bytes, masks, |cursor| cursor.kind())? {
    Kind::Object => true,
    Kind::Array => false,
    _ => unreachable!(),
  };
  let mut more = step(bytes, masks, |cursor| {
    if object {
      cursor.enter_object()
    } else {
      cursor.enter_array()
    }
  })?;
  while more {
    if object {
      key(bytes, masks)?;
    }
    read_element(bytes, masks, reader)?;
    more = step(bytes, masks, |cursor| {
      if object {
        cursor.next_member()
      } else {
        cursor.next_element()
      }
    })?;
  }
  Ok(())
}

fn read_pattern(input: &str, reader: Reader, tier: Tier) -> Result<(), Error> {
  let (mut bytes, mut masks) = pair(input, Limits::new(), tier);
  match reader {
    Reader::All => {
      read_all(&mut bytes, &mut masks)?;
      step(&mut bytes, &mut masks, |cursor| cursor.end())
    }
    Reader::Pass => step(&mut bytes, &mut masks, Cursor::pass),
    Reader::Find => {
      if step(&mut bytes, &mut masks, Cursor::enter_object)? {
        find(&mut bytes, &mut masks, 0).0?;
      }
      Ok(())
    }
    Reader::Each | Reader::Field | Reader::Early => read_items(&mut bytes, &mut masks, reader),
    Reader::Short | Reader::Long => unreachable!(),
  }
}

#[test]
#[ignore = "the complete hostile set runs once in the mask comparison job"]
fn all_hostile_patterns() {
  use std::collections::HashSet;
  let sets = patterns::patterns();
  assert_eq!(
    sets.iter().map(|(_, rows)| rows.len()).collect::<Vec<_>>(),
    [1218, 1518, 366, 1085, 1085, 1085]
  );
  let unique: HashSet<_> = sets.iter().flat_map(|(_, rows)| rows).collect();
  assert_eq!(unique.len(), 1532);
  let tiers = tiers();
  let mut drives = 0usize;
  for (reader, rows) in &sets {
    for pattern in rows {
      for size in [4096, 16_384, 65_536] {
        let input = pattern.fill(size);
        for &tier in &tiers {
          let _ = read_pattern(&input, *reader, tier);
          drives += 1;
        }
      }
    }
  }
  assert_eq!(drives, 6357 * 3 * tiers.len());
}

#[test]
#[ignore = "the generated message sets run once in the mask comparison job"]
fn all_generated_messages() {
  const SHAPES: [&str; 21] = [
    "answer",
    "reading",
    "update",
    "layers",
    "forty-fields",
    "events",
    "request",
    "all-levels",
    "stations",
    "reading-73",
    "reading-110",
    "reading-150",
    "reading-200",
    "reading-300-sp",
    "reading-500",
    "reading-1k",
    "reading-2.6k",
    "reading-21k",
    "reading-66k",
    "tape-vars-2k",
    "tape-list-100k",
  ];
  let directory =
    std::env::var_os("JSONTEXT_MASK_MESSAGES_DIR").expect("message fixture directory");
  let manifest_file = std::path::Path::new(&directory).join("manifest.json");
  let manifest: serde_json::Value =
    serde_json::from_str(&fs::read_to_string(manifest_file).expect("generated message manifest"))
      .expect("valid message manifest");
  assert_eq!(
    manifest.as_object().expect("manifest object").len(),
    SHAPES.len()
  );
  let tiers = tiers();
  let mut total = 0usize;
  for shape in SHAPES {
    let file = std::path::Path::new(&directory).join(format!("{shape}.jsonl"));
    let content = fs::read_to_string(&file).expect("generated message file");
    let mut count = 0usize;
    for line in content.lines() {
      for &tier in &tiers {
        let _ = drive(line, Limits::new(), tier, 0xD12A_0000 + count as u64);
        let _ = read_pattern(line, Reader::Pass, tier);
        if line.starts_with('{') {
          let _ = read_pattern(line, Reader::Find, tier);
        }
      }
      count += 1;
    }
    assert!((16..=1024).contains(&count), "{shape}: {count} messages");
    let expected = manifest[shape]["count"].as_u64().expect("message count");
    assert_eq!(u64::try_from(count), Ok(expected), "{shape}");
    total += count;
  }
  assert!(total >= 21 * 16);
}
