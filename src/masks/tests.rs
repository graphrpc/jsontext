use std::{format, string::String, vec::Vec};

use super::{Cache, close_masks, look, text_masks};
use crate::{Cursor, Error, ErrorKind, Limits, Names, exact};
use memspan::{Scanner, Tier, TierKind, WithTier};

fn masked<'a>(text: &'a str, limits: Limits) -> Cursor<'a> {
  let mut cursor = Cursor::new(text, limits);
  cursor.force_tier(Some(Tier::current()));
  cursor
}

#[test]
fn three_masks_match_each_byte_at_every_tail_offset() {
  struct Inspect<'a> {
    bytes: &'a [u8],
    at: usize,
  }
  impl WithTier for Inspect<'_> {
    type Output = Option<[u64; 3]>;
    #[inline(always)]
    fn call<S: Scanner>(self, scan: S) -> Self::Output {
      look(scan, self.bytes, self.at)
    }
  }

  let pattern = [b'"', b'\\', b'{', b'[', b'}', b']', 0x1f, 0x20, 0x80, b'x'];
  let current = Tier::current();
  for kind in [
    TierKind::Avx512,
    TierKind::Avx2,
    TierKind::Sse2,
    TierKind::Neon,
    TierKind::Scalar,
  ] {
    let tier = current.at_most(kind);
    for len in [64, 65, 127, 128, 129] {
      let bytes: Vec<_> = (0..len)
        .map(|index| pattern[index % pattern.len()])
        .collect();
      for at in 0..=len {
        let expected = if at == len {
          None
        } else {
          let mut masks = [0u64; 3];
          for (bit, &byte) in bytes[at..].iter().take(64).enumerate() {
            masks[0] |= u64::from(byte < 0x20 || byte == b'"' || byte == b'\\') << bit;
            masks[1] |= u64::from(matches!(byte, b'{' | b'[' | b'\\')) << bit;
            masks[2] |= u64::from(byte < 0x20 || matches!(byte, b'}' | b']')) << bit;
          }
          Some(masks)
        };
        assert_eq!(
          tier.dispatch(Inspect { bytes: &bytes, at }),
          expected,
          "{kind:?} {len} {at}"
        );
      }
    }
  }
}

#[test]
fn prefix_xor_matches_bitwise_parity() {
  fn compare(bits: u64) {
    let mut parity = false;
    let mut expected = 0;
    for at in 0..64 {
      parity ^= bits & (1 << at) != 0;
      if parity {
        expected |= 1 << at;
      }
    }
    assert_eq!(super::prefix_xor(bits), expected, "{bits:#018x}");
  }

  for bits in [0, u64::MAX, 0xAAAA_AAAA_AAAA_AAAA, 0x5555_5555_5555_5555] {
    compare(bits);
  }
  for at in 0..64 {
    compare(1 << at);
  }
  let mut bits = 1u64;
  for _ in 0..256 {
    bits = bits.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
    compare(bits);
  }
}

#[test]
fn short_boundary_and_shifted_tail() {
  for length in [63, 64, 65, 127, 128, 129] {
    let text = format!("[{}]", " ".repeat(length - 2));
    let mut cursor = masked(&text, Limits::new());
    assert_eq!(cursor.pass(), Ok(()));
    assert_eq!(cursor.at(), length);
  }
}

fn closed_answer(result: exact::Result<exact::Closed>) -> Result<(usize, bool), Error> {
  result.map(|closed| (closed.end, closed.escaped))
}

#[test]
fn text_cutoffs_match_the_byte_walk() {
  let tier = Tier::current();
  for cutoff in [64, 96, 128, 192] {
    for length in [65, 73, 96, 100, 128, 150, 200, 300] {
      let source = format!("\"{}\"", "a".repeat(length));
      for limit in [0, length as u32, u32::MAX] {
        let mut cache = Cache::new();
        let actual = text_masks(&mut cache, source.as_bytes(), 0, limit, tier, cutoff);
        let expected = exact::text(source.as_bytes(), 0, limit);
        assert_eq!(
          closed_answer(actual),
          closed_answer(expected),
          "cutoff {cutoff}, length {length}, limit {limit}"
        );
      }
    }
    for place in [cutoff - 1, cutoff, cutoff + 1] {
      for mark in [
        r"\n",
        r#"\""#,
        r"\uD83D\uDE00",
        r"\uD83D\u0041",
        r"\z",
        "\x01",
      ] {
        let prefix = "x".repeat(place);
        for source in [
          format!("\"{prefix}{mark}{}\"", "y".repeat(70)),
          format!("\"{prefix}{}", &mark[..mark.len().min(2)]),
        ] {
          for limit in [0, cutoff as u32, u32::MAX] {
            let mut cache = Cache::new();
            let actual = text_masks(&mut cache, source.as_bytes(), 0, limit, tier, cutoff);
            let expected = exact::text(source.as_bytes(), 0, limit);
            assert_eq!(
              closed_answer(actual),
              closed_answer(expected),
              "cutoff {cutoff}, place {place}, source {source:?}, limit {limit}"
            );

            let key = format!("{source}:0");
            let mut cache = Cache::new();
            cache.force_tier(Some(tier));
            let actual = super::key(&mut cache, key.as_bytes(), 0, limit)
              .map(|(closed, value)| (closed.end, closed.escaped, value));
            let expected = exact::key(key.as_bytes(), 0, limit)
              .map(|(closed, value)| (closed.end, closed.escaped, value));
            assert_eq!(actual, expected, "key {key:?}, limit {limit}");
          }
        }
      }
    }
  }
}

#[test]
fn text_cutoff_keeps_a_cached_block() {
  for cutoff in [64, 96, 128, 192] {
    for tail in [cutoff - 1, cutoff, cutoff + 1] {
      let bytes = b"a".repeat(tail + 1);
      let mut cache = Cache::new();
      assert_eq!(cache.text_worth_masking(&bytes, 0, cutoff), tail >= cutoff);
      cache.base = 1;
      assert!(cache.text_worth_masking(&bytes, 0, cutoff));
    }
  }

  let source = format!("\"{}\" \"tail\":0", "x".repeat(65));
  let tier = Tier::current();
  let mut cache = Cache::new();
  cache.force_tier(Some(tier));
  let first = text_masks(&mut cache, source.as_bytes(), 0, u32::MAX, tier, 64).unwrap();
  let at = first.end + 2;
  let saved = (cache.base, cache.words);
  assert!(cache.kept(at + 1).is_some());
  assert!(source.len() - at - 1 < 64);
  assert!(cache.text_tier(source.as_bytes(), at).is_some());
  let actual = super::key(&mut cache, source.as_bytes(), at, u32::MAX)
    .map(|(closed, value)| (closed.end, closed.escaped, value));
  let expected = exact::key(source.as_bytes(), at, u32::MAX)
    .map(|(closed, value)| (closed.end, closed.escaped, value));
  assert_eq!(actual, expected);
  assert_eq!((cache.base, cache.words), saved);
}

#[test]
fn text_masks_are_disabled_without_discarding_a_kept_block() {
  let tier = Tier::current();
  let container_masks = matches!(
    tier.kind(),
    TierKind::Sse2 | TierKind::Avx2 | TierKind::Avx512 | TierKind::Neon | TierKind::Simd128
  );
  let operations = [
    super::Operation::Pass,
    super::Operation::Leave,
    super::Operation::Finish,
    super::Operation::Find,
    super::Operation::Text,
  ];
  assert_eq!(
    operations.map(|operation| super::enabled(tier, operation)),
    [
      container_masks,
      container_masks,
      container_masks,
      container_masks,
      false
    ]
  );

  let source = format!("\"{}\" \"tail\":0", "x".repeat(65));
  let mut cache = Cache::new();
  let first = text_masks(&mut cache, source.as_bytes(), 0, u32::MAX, tier, 64).unwrap();
  let at = first.end + 2;
  let saved = (cache.base, cache.words);
  assert!(cache.kept(at + 1).is_some());
  assert!(cache.text_tier(source.as_bytes(), at).is_none());
  for limit in [0, 4, u32::MAX] {
    let actual = super::text(&mut cache, source.as_bytes(), at, limit);
    let expected = exact::text(source.as_bytes(), at, limit);
    assert_eq!(closed_answer(actual), closed_answer(expected));
    let actual = super::key(&mut cache, source.as_bytes(), at, limit)
      .map(|(closed, value)| (closed.end, closed.escaped, value));
    let expected = exact::key(source.as_bytes(), at, limit)
      .map(|(closed, value)| (closed.end, closed.escaped, value));
    assert_eq!(actual, expected);
    assert_eq!((cache.base, cache.words), saved);
  }

  let mut forced = Cache::new();
  forced.force_tier(Some(tier));
  assert_eq!(
    forced
      .text_tier(source.as_bytes(), 0)
      .map(|(_, cutoff)| cutoff),
    Some(64)
  );
}

#[test]
fn backslash_carry_and_brackets_inside_text() {
  let mut text = String::from("[\"");
  text.push_str(&"a".repeat(62));
  text.push('\\');
  text.push('"');
  text.push_str("]x\",0] z");
  let mut cursor = masked(&text, Limits::new());
  assert_eq!(cursor.pass(), Ok(()));
  assert_eq!(cursor.at(), text.len() - 1);
}

#[test]
fn trailing_opening_reports_the_bracket_and_does_not_move() {
  let text = format!("[\"{}\",[[", "a".repeat(70));
  let mut cursor = masked(&text, Limits::new().with_depth(2));
  let error = cursor.pass().unwrap_err();
  assert_eq!(
    (error.kind(), error.offset()),
    (ErrorKind::TooDeep, text.len() - 1)
  );
  assert_eq!((cursor.at(), cursor.depth()), (0, 0));
}

#[test]
fn escaped_long_text_is_checked_before_its_length() {
  let text = format!("\"{}\\uD83D\\uDE00{}\"", "x".repeat(63), "y".repeat(70));
  let mut cursor = masked(&text, Limits::new());
  let value = cursor.text().unwrap();
  assert!(value.is_escaped());
  assert_eq!(value.raw(), &text[1..text.len() - 1]);
  assert_eq!(cursor.at(), text.len());

  let broken = format!("\"{}\\uD83D\\u0041{}\"", "x".repeat(63), "y".repeat(70));
  let mut cursor = masked(&broken, Limits::new().with_text(1));
  let error = cursor.text().unwrap_err();
  assert_eq!(
    (error.kind(), error.offset()),
    (ErrorKind::LoneSurrogate, 64)
  );
  assert_eq!(cursor.at(), 0);
}

#[test]
fn find_asks_for_names_in_order_across_blocks() {
  static NAMES: Names<2> = Names::new(["skip", "mean"]).unwrap();
  let text = format!("{{\"skip\":\"{}\",\"m\\u0065an\":2}}", "x".repeat(70));
  let mut cursor = masked(&text, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));
  let mut seen = Vec::new();
  assert_eq!(
    cursor.find(&NAMES, |index| {
      seen.push(index);
      index == 1
    }),
    Ok(Some(1))
  );
  assert_eq!(seen, [0, 1]);
  assert_eq!(cursor.at(), text.len() - 2);
}

#[test]
fn find_plain_pairs_without_filling_the_cache() {
  static NAMES: Names<2> = Names::new(["a", "mm"]).unwrap();
  let source = format!(
    "{}\"v\",\"a\":\"w\",\"unknown\":\"z\",\"a\":\"q\",\"mm\":7}}{}",
    " ".repeat(64),
    " ".repeat(32)
  );
  let at = 64;
  let value = source.find("\"mm\":").unwrap() + "\"mm\":".len();
  let current = Tier::current();
  for tier in [
    current,
    current.at_most(TierKind::Avx2),
    current.at_most(TierKind::Sse2),
    current.at_most(TierKind::Scalar),
  ] {
    let mut expected_seen = Vec::new();
    let expected = exact::find(
      source.as_bytes(),
      at,
      1,
      Limits::new(),
      NAMES.table(),
      &mut |number| {
        expected_seen.push(number);
        number == 1
      },
    );
    let mut cache = Cache::new();
    cache.force_tier(Some(tier));
    let saved = (cache.base, cache.words);
    let mut seen = Vec::new();
    let actual = super::find(
      &mut cache,
      source.as_bytes(),
      at,
      1,
      Limits::new(),
      NAMES.table(),
      &mut |number| {
        seen.push(number);
        number == 1
      },
    );
    assert_eq!(expected, Ok((Some(1), value)));
    assert_eq!(actual, expected, "{tier:?}");
    assert_eq!(seen, [0, 0, 1], "{tier:?}");
    assert_eq!(seen, expected_seen, "{tier:?}");
    assert_eq!((cache.base, cache.words), saved, "{tier:?}");
  }
}

#[test]
fn find_plain_pairs_with_short_key_windows() {
  static NAMES: Names<1> = Names::new(["a"]).unwrap();
  let tier = Tier::current();
  for window in 9..=17 {
    for key in ["\"a\":7}", "\"a\" :  7}"] {
      if key.len() > window || (window == 17 && key.contains(' ')) {
        continue;
      }
      let source = format!(
        "{}\"value\",{key}{}",
        " ".repeat(64),
        " ".repeat(window - key.len())
      );
      let at = 64;
      let open = at + "\"value\",".len();
      assert_eq!(source.len() - open, window);
      let value = open + key.find('7').unwrap();
      let mut cache = Cache::new();
      cache.force_tier(Some(tier));
      let saved = (cache.base, cache.words);
      let mut seen = Vec::new();
      let actual = super::find(
        &mut cache,
        source.as_bytes(),
        at,
        1,
        Limits::new(),
        NAMES.table(),
        &mut |number| {
          seen.push(number);
          true
        },
      );
      let mut expected_seen = Vec::new();
      let expected = exact::find(
        source.as_bytes(),
        at,
        1,
        Limits::new(),
        NAMES.table(),
        &mut |number| {
          expected_seen.push(number);
          true
        },
      );
      assert_eq!(actual, Ok((Some(0), value)), "{window} {key:?}");
      assert_eq!(actual, expected, "{window} {key:?}");
      assert_eq!(seen, [0], "{window} {key:?}");
      assert_eq!(seen, expected_seen, "{window} {key:?}");
      assert_eq!((cache.base, cache.words), saved, "{window} {key:?}");
    }
  }
}

#[test]
fn find_resumes_after_declined_names() {
  static NAMES: Names<3> = Names::new(["skip", "mean", "target"]).unwrap();
  let mut text = String::from(r#"{"skip":0,"skip":1,"other":{"target":10},"#);
  let first_value = r#"{"skip":"#.len();
  let escaped_open = first_value + 62;
  while text.len() < escaped_open {
    text.push(' ');
  }
  text.push_str(r#""m\u0065an":2,"target":"#);
  let target_at = text.len();
  text.push_str(r#"3,"tail":["#);
  let too_deep_at = text.len();
  text.push_str("[]]}");

  let current = Tier::current();
  for forced in [
    None,
    Some(current),
    Some(current.at_most(TierKind::Avx2)),
    Some(current.at_most(TierKind::Sse2)),
    Some(current.at_most(TierKind::Scalar)),
  ] {
    let mut cursor = Cursor::new(&text, Limits::new().with_depth(2));
    cursor.force_tier(forced);
    assert_eq!(cursor.enter_object(), Ok(true));
    let before = (cursor.at(), cursor.depth());
    let mut rejected = cursor.clone();
    let mut seen = Vec::new();
    assert_eq!(
      cursor.find(&NAMES, |number| {
        seen.push(number);
        number == 2
      }),
      Ok(Some(2)),
      "{forced:?}"
    );
    assert_eq!(seen, [0, 0, 1, 2], "{forced:?}");
    assert_eq!((cursor.at(), cursor.depth()), (target_at, 1));

    let mut all_seen = Vec::new();
    let error = rejected
      .find(&NAMES, |number| {
        all_seen.push(number);
        false
      })
      .unwrap_err();
    assert_eq!(all_seen, [0, 0, 1, 2], "{forced:?}");
    assert_eq!(
      (error.kind(), error.offset()),
      (ErrorKind::TooDeep, too_deep_at)
    );
    assert_eq!((rejected.at(), rejected.depth()), before);
  }
}

#[test]
fn find_with_empty_table_and_many_declined_names() {
  static EMPTY: Names<0> = Names::new([]).unwrap();
  static NAMES: Names<2> = Names::new(["skip", "target"]).unwrap();
  let mut text = String::from("{");
  for _ in 0..260 {
    text.push_str(r#""skip":0,"#);
  }
  text.push_str(r#""target":"#);
  let target_at = text.len();
  text.push_str("3}  ");

  let current = Tier::current();
  for forced in [None, Some(current)] {
    let mut cursor = Cursor::new(&text, Limits::new());
    cursor.force_tier(forced);
    assert_eq!(cursor.enter_object(), Ok(true));
    let mut empty = cursor.clone();
    let mut calls = 0;
    assert_eq!(
      empty.find(&EMPTY, |_| {
        calls += 1;
        true
      }),
      Ok(None)
    );
    assert_eq!(calls, 0);
    assert_eq!((empty.at(), empty.depth()), (text.len(), 0));

    let mut seen = Vec::new();
    assert_eq!(
      cursor.find(&NAMES, |number| {
        seen.push(number);
        number == 1
      }),
      Ok(Some(1))
    );
    assert_eq!(seen.len(), 261);
    assert!(seen[..260].iter().all(|&number| number == 0));
    assert_eq!(seen[260], 1);
    assert_eq!((cursor.at(), cursor.depth()), (target_at, 1));
  }
}

#[test]
fn find_resumes_after_blanks_in_malformed_input() {
  static NAMES: Names<2> = Names::new(["skip", "mean"]).unwrap();
  let mut text = String::from(r#"{"skip":0,"skip" :"#);
  text.push_str(&" ".repeat(130));
  text.push_str(r#""mean":"#);
  let target_at = text.len();
  text.push_str("2}");

  let current = Tier::current();
  for forced in [None, Some(current)] {
    let mut cursor = Cursor::new(&text, Limits::new());
    cursor.force_tier(forced);
    assert_eq!(cursor.enter_object(), Ok(true));
    let mut seen = Vec::new();
    assert_eq!(
      cursor.find(&NAMES, |number| {
        seen.push(number);
        number == 1
      }),
      Ok(Some(1))
    );
    assert_eq!(seen, [0, 0, 1]);
    assert_eq!((cursor.at(), cursor.depth()), (target_at, 1));
  }
}

#[test]
fn kept_words_stop_at_the_next_block_and_clone() {
  let text = format!("] ]{}", " ".repeat(140));
  let mut cache = Cache::new();
  let tier = Tier::current();
  assert_eq!(
    close_masks(&mut cache, text.as_bytes(), 0, 1, 1, tier),
    Ok(1)
  );
  assert!(cache.kept(63).is_some());
  assert!(cache.kept(64).is_none());
  let mut clone = cache;
  assert_eq!(
    close_masks(&mut cache, text.as_bytes(), 2, 1, 1, tier),
    Ok(3)
  );
  assert_eq!(
    close_masks(&mut clone, text.as_bytes(), 2, 1, 1, tier),
    Ok(3)
  );
  assert_eq!((cache.base, clone.base), (0, 0));
}

#[test]
fn unicode_escape_requires_four_hex_digits_before_surrogate_check() {
  let cases: [(&str, ErrorKind, usize); 8] = [
    (r#""\uDC""#, ErrorKind::InvalidEscape, 1),
    (r#""\uDFz0""#, ErrorKind::InvalidEscape, 1),
    (r#""\uDC0""#, ErrorKind::InvalidEscape, 1),
    (r#""\uDC"#, ErrorKind::UnexpectedEnd, 5),
    (r#""\uDC0"#, ErrorKind::UnexpectedEnd, 6),
    (r#""\uDC00""#, ErrorKind::LoneSurrogate, 1),
    (r#""\uDFFF""#, ErrorKind::LoneSurrogate, 1),
    (r#""\uD83D\uDC""#, ErrorKind::InvalidEscape, 7),
  ];

  for (input, kind, offset) in cases {
    let expected = (kind, offset);

    let err = Cursor::new(input, Limits::new()).check().unwrap_err();
    assert_eq!((err.kind(), err.offset()), expected, "check {input:?}");

    let err = Cursor::new(input, Limits::new()).text().unwrap_err();
    assert_eq!((err.kind(), err.offset()), expected, "text {input:?}");

    let key_input = if input.ends_with('"') {
      format!("{input}:0")
    } else {
      String::from(input)
    };
    let err = Cursor::new(&key_input, Limits::new()).key().unwrap_err();
    assert_eq!((err.kind(), err.offset()), expected, "key {key_input:?}");

    // Exercise the masked string walker past the first 64-byte block too.
    let pad = "a".repeat(64);
    let masked_input = format!("\"{pad}{}", &input[1..]);
    let masked_offset = if kind == ErrorKind::UnexpectedEnd {
      masked_input.len()
    } else {
      offset + 64
    };
    let err = masked(&masked_input, Limits::new()).text().unwrap_err();
    assert_eq!(
      (err.kind(), err.offset()),
      (kind, masked_offset),
      "masked text {masked_input:?}"
    );
    let err = masked(&masked_input, Limits::new()).check().unwrap_err();
    assert_eq!(
      (err.kind(), err.offset()),
      (kind, masked_offset),
      "masked check {masked_input:?}"
    );
    let masked_key = if masked_input.ends_with('"') {
      format!("{masked_input}:0")
    } else {
      masked_input.clone()
    };
    let err = masked(&masked_key, Limits::new()).key().unwrap_err();
    assert_eq!(
      (err.kind(), err.offset()),
      (kind, masked_offset),
      "masked key {masked_key:?}"
    );
  }
}
