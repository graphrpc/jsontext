//! Tables that the compiler builds.
//!
//! It counts its steps while it computes a constant, and `long_running_const_eval` refuses one that
//! takes more than two million. Nothing here may need that lint to be off.
#![forbid(long_running_const_eval)]

mod thousand;

use jsontext::{Cursor, Key, Limits, Names};
use thousand::THOUSAND;

const fn first<const N: usize>() -> [&'static str; N] {
  let mut names = [""; N];
  let mut number = 0;
  while number < N {
    names[number] = THOUSAND[number];
    number += 1;
  }
  names
}

static ONE: Names<1> = Names::new(first()).unwrap();
static FORTY: Names<40> = Names::new(first()).unwrap();
static FORTY_ONE: Names<41> = Names::new(first()).unwrap();
static MANY: Names<255> = Names::new(first()).unwrap();
static ALL: Names<1000> = Names::new(THOUSAND).unwrap();

fn assert_key_in_once<const N: usize>(cursor: &Cursor<'_>, names: &Names<N>, context: &str) {
  let mut by_key = cursor.clone();
  let mut by_key_in = cursor.clone();
  let expected = by_key.key().map(|name| (names.index_of(&name), name));
  let actual = by_key_in.key_in(names);
  match (actual, expected) {
    (Ok(Key::Known(got)), Ok((Some(want), _))) => assert_eq!(got, want, "{context}"),
    (Ok(Key::Other(got)), Ok((None, want))) => {
      assert_eq!(
        (got.raw(), got.offset(), got.is_escaped()),
        (want.raw(), want.offset(), want.is_escaped()),
        "{context}"
      );
    }
    (Err(got), Err(want)) => assert_eq!(got, want, "{context}"),
    (got, want) => panic!("{context}: key_in got {got:?}, expected {want:?}"),
  }
  assert_eq!(
    (by_key_in.at(), by_key_in.depth()),
    (by_key.at(), by_key.depth()),
    "{context}: cursor state"
  );
  assert_eq!(by_key_in.kind(), by_key.kind(), "{context}: next kind");
}

fn assert_object_agrees<const N: usize>(text: &str, limits: Limits, names: &Names<N>) {
  let mut c_key = Cursor::new(text, limits);
  let mut c_in = Cursor::new(text, limits);
  let r_key = c_key.enter_object();
  let r_in = c_in.enter_object();
  assert_eq!(r_in, r_key, "{text:?}");
  let Ok(mut more) = r_key else {
    return;
  };
  while more {
    assert_key_in_once(&c_key, names, text);
    let expected = c_key.key().map(|name| (names.index_of(&name), name));
    let actual = c_in.key_in(names);
    match (actual, expected) {
      (Ok(Key::Known(got)), Ok((Some(want), _))) => assert_eq!(got, want, "{text:?}"),
      (Ok(Key::Other(got)), Ok((None, want))) => {
        assert_eq!(
          (got.raw(), got.offset(), got.is_escaped()),
          (want.raw(), want.offset(), want.is_escaped()),
          "{text:?}"
        );
      }
      (Err(got), Err(want)) => {
        assert_eq!(got, want, "{text:?}");
        assert_eq!((c_in.at(), c_in.depth()), (c_key.at(), c_key.depth()));
        return;
      }
      (got, want) => panic!("{text:?}: key_in got {got:?}, expected {want:?}"),
    }
    assert_eq!((c_in.at(), c_in.depth()), (c_key.at(), c_key.depth()));
    let p_key = c_key.pass();
    let p_in = c_in.pass();
    assert_eq!(p_in, p_key, "{text:?}");
    if p_key.is_err() {
      return;
    }
    let m_key = c_key.next_member();
    let m_in = c_in.next_member();
    assert_eq!(m_in, m_key, "{text:?}");
    let Ok(next) = m_key else {
      return;
    };
    more = next;
  }
  assert_eq!(c_in.end(), c_key.end(), "{text:?}");
}

/// Every name is found in a text, by every way, and those behind the table's are not.
fn check<const N: usize>(names: &Names<N>) {
  let step = if cfg!(miri) { 29 } else { 1 };
  for (number, name) in THOUSAND.into_iter().enumerate().step_by(step) {
    let expected = (number < N).then_some(number);
    for text in [
      format!("{{\"{name}\":0}}"),
      format!("{{\"{name}\": 0}}                "),
    ] {
      let mut cursor = Cursor::new(&text, Limits::new());
      assert_eq!(cursor.enter_object(), Ok(true));
      let mut finding = cursor.clone();
      let mut by_key_in = cursor.clone();
      let key = cursor.key().unwrap();
      assert_eq!(names.index_of(&key), expected, "{name}");
      match by_key_in.key_in(names).unwrap() {
        Key::Known(got) => assert_eq!(Some(got), expected, "{name}"),
        Key::Other(got) => {
          assert_eq!(expected, None, "{name}");
          assert_eq!(
            (got.raw(), got.offset(), got.is_escaped()),
            (key.raw(), key.offset(), key.is_escaped()),
            "{name}"
          );
        }
      }
      assert_eq!(
        (by_key_in.at(), by_key_in.depth()),
        (cursor.at(), cursor.depth()),
        "{name}"
      );
      assert_eq!(finding.find(names, |_| true), Ok(expected), "{name}");
    }
  }
}

#[test]
fn every_name() {
  check(&ONE);
  check(&FORTY);
  check(&FORTY_ONE);
  check(&MANY);
  check(&ALL);
}

#[test]
fn key_in_agrees_with_key_and_index_of() {
  let empty: Names<0> = Names::new([]).unwrap();
  for text in [
    r#"{"":0}"#,
    r#"{"":0}                "#,
    r#"{"a":1,"0123456789abcdef":2}"#,
  ] {
    assert_object_agrees(text, Limits::new(), &empty);
  }

  let long61 = "L".repeat(61);
  let mixed = Names::new([
    "",
    "a",
    "ab",
    "mean",
    "sensor",
    "0123456",
    "01234567",
    "012345678",
    "0123456789abcd",
    "0123456789abcde",
    "0123456789abcdef",
    "0123456789abcdefg",
    "0123456789abcdef0123456789abcde",
    long61.as_str(),
    "é",
    "grün",
    "é漢😀",
    "éééééééa",
    "éééééééé",
  ])
  .unwrap();

  // Lengths 0..=70, both known and unknown, with and without trailing padding.
  for len in 0..=70 {
    let unknown = "u".repeat(len);
    for pad in ["", "                    "] {
      let text = format!("{{\"{unknown}\":1}}{pad}");
      assert_object_agrees(&text, Limits::new(), &mixed);
    }
  }

  // Blanks on both sides of the colon.
  let blanks = ["", " ", "  ", "\t", "\n", "\r\n", " \t"];
  for name in [
    "",
    "a",
    "mean",
    "0123456",
    "01234567",
    "0123456789abcde",
    "é漢😀",
  ] {
    for before in blanks {
      for after in blanks {
        let text = format!("{{\"{name}\"{before}:{after}1}}                ");
        assert_object_agrees(&text, Limits::new(), &mixed);
      }
    }
  }

  // Escapes (valid, meaning known or unknown, and invalid).
  for raw in [
    r"m\u0065an",
    r"\u006d\u0065\u0061\u006E",
    r"gr\u00fcn",
    r"\u00e9\u6f22\ud83d\ude00",
    r"a\/b",
    r"a\nb",
    r#"a\"b"#,
    r"a\\b",
    r"a\q",
    r"a\u123",
    r"\ud800",
  ] {
    let text = format!("{{\"{raw}\":1}}                ");
    assert_object_agrees(&text, Limits::new(), &mixed);
  }

  // Control bytes inside names of short, medium, and long lengths.
  for control in ["\x00", "\n", "\x1f"] {
    for prefix_len in [0, 3, 7, 8, 14, 15, 16] {
      let prefix = "p".repeat(prefix_len);
      let text = format!("{{\"{prefix}{control}z\":1}}                ");
      assert_object_agrees(&text, Limits::new(), &mixed);
    }
  }

  // Name cut off at every valid UTF-8 byte boundary, and text ending at every place behind a name.
  for sample in [
    "{\"\":1}",
    "{\"a\":1}",
    "{\"mean\": 1}",
    "{\"0123456\":1}",
    "{\"01234567\":1}",
    "{\"0123456789abcde\":1}",
    "{\"0123456789abcdef\":1}",
    "{\"é漢😀\": 1}",
    r#"{"m\u0065an": 1}"#,
  ] {
    for cut in 0..=sample.len() {
      if sample.is_char_boundary(cut) {
        let prefix = &sample[..cut];
        let mut c = Cursor::new(prefix, Limits::new());
        assert_key_in_once(&c, &mixed, prefix);
        if c.enter_object() == Ok(true) {
          assert_key_in_once(&c, &mixed, prefix);
        }
      }
    }
  }
  for name in [
    "",
    "a",
    "0123456",
    "01234567",
    "012345678",
    "0123456789abcde",
    "0123456789abcdef",
  ] {
    for tail in ["", " ", ":", ": ", ":  ", ":0", ":0}", ": 0}"] {
      let text = format!("{{\"{name}\"{tail}");
      assert_object_agrees(&text, Limits::new(), &mixed);
    }
    for pad in 0..=20 {
      let text = format!("{{\"{name}\":0}}{}", " ".repeat(pad));
      assert_object_agrees(&text, Limits::new(), &mixed);
    }
  }

  // Text length limits around the 15-byte inline boundary.
  for limit in [0, 1, 7, 8, 14, 15, 16, 61, 70] {
    let limits = Limits::new().with_text(limit);
    for name in [
      "",
      "a",
      "0123456",
      "01234567",
      "0123456789abcd",
      "0123456789abcde",
      "0123456789abcdef",
      "é漢😀",
      "éééééééa",
    ] {
      let text = format!("{{\"{name}\":0}}                ");
      assert_object_agrees(&text, limits, &mixed);
    }
  }

  // Random objects and random tables.
  let mut state = 0x1234_5678_9abc_def1_u64;
  let mut next_u64 = || {
    state = state
      .wrapping_mul(0x5851_F42D_4C95_7F2D)
      .wrapping_add(0x1405_7B7E_F767_814F);
    state
  };
  let alphabet = ["a", "b", "0", "9", "_", "é", "漢", "😀"];
  let rounds = if cfg!(miri) { 15 } else { 400 };
  for _ in 0..rounds {
    let mut table_names: Vec<String> = Vec::with_capacity(8);
    let mut tries = 0;
    while table_names.len() < 8 {
      tries += 1;
      let target_len = match table_names.len() {
        0 => 0,
        1 => (next_u64() as usize % 7) + 1,
        2 => 8,
        3 => 9 + (next_u64() as usize % 7),
        4 => 16 + (next_u64() as usize % 45),
        _ => next_u64() as usize % 20,
      };
      let mut s = String::new();
      while s.len() < target_len {
        let ch = alphabet[(next_u64() >> 32) as usize % alphabet.len()];
        if s.len() + ch.len() <= 61 {
          s.push_str(ch);
        } else {
          break;
        }
      }
      if !table_names.contains(&s) {
        table_names.push(s);
      } else if tries > 200 {
        table_names.push(format!("u{tries}"));
      }
    }
    let refs: [&str; 8] = std::array::from_fn(|i| table_names[i].as_str());
    let table = Names::new(refs).unwrap();

    let members = 1 + ((next_u64() >> 32) as usize % 10);
    let mut json = String::from("{");
    for idx in 0..members {
      if idx > 0 {
        json.push(',');
      }
      let key_raw = match (next_u64() >> 32) % 5 {
        0..=2 => table_names[(next_u64() >> 32) as usize % table_names.len()].clone(),
        3 => {
          // Escaped version of an ASCII known name if possible.
          let candidate = &table_names[(next_u64() >> 32) as usize % table_names.len()];
          if let Some(first) = candidate.as_bytes().first().copied().filter(u8::is_ascii) {
            let rest = &candidate[1..];
            format!("\\u{first:04x}{rest}")
          } else {
            candidate.clone()
          }
        }
        _ => {
          let ulen = (next_u64() >> 32) as usize % 71;
          "x".repeat(ulen)
        }
      };
      let before = blanks[(next_u64() >> 32) as usize % blanks.len()];
      let after = blanks[(next_u64() >> 32) as usize % blanks.len()];
      let val = ["0", "\"v\"", "true", "[]", "{}"][(next_u64() >> 32) as usize % 5];
      json.push('"');
      json.push_str(&key_raw);
      json.push('"');
      json.push_str(before);
      json.push(':');
      json.push_str(after);
      json.push_str(val);
    }
    json.push('}');
    assert_object_agrees(&json, Limits::new(), &table);
    let text_limit = [0, 7, 8, 15, 16][(next_u64() >> 32) as usize % 5];
    assert_object_agrees(&json, Limits::new().with_text(text_limit), &table);
  }
}

#[test]
fn one_bit_difference_and_prefix_names() {
  for len in 1..=20 {
    let base: String = (0..len).map(|i| (b'a' + (i as u8 % 26)) as char).collect();
    let single = Names::new([base.as_str()]).unwrap();

    for pad in ["", "                    "] {
      let text = format!("{{\"{base}\":1}}{pad}");
      let mut c = Cursor::new(&text, Limits::new());
      assert_eq!(c.enter_object(), Ok(true));
      assert!(matches!(c.key_in(&single), Ok(Key::Known(0))), "len {len}");
      assert_object_agrees(&text, Limits::new(), &single);
    }

    for pos in [0, len / 2, len - 1] {
      for bit in [1u8, 4u8] {
        let mut mutated = base.as_bytes().to_vec();
        mutated[pos] ^= bit;
        let mutated = String::from_utf8(mutated).unwrap();
        for pad in ["", "                    "] {
          let text = format!("{{\"{mutated}\":1}}{pad}");
          let mut c = Cursor::new(&text, Limits::new());
          assert_eq!(c.enter_object(), Ok(true));
          assert!(
            matches!(c.key_in(&single), Ok(Key::Other(t)) if t.raw() == mutated),
            "len {len} pos {pos} bit {bit}"
          );
          assert_object_agrees(&text, Limits::new(), &single);
        }
      }
    }

    let prefix = &base[..len - 1];
    let ext = format!("{base}a");
    for other in ["", prefix, ext.as_str()] {
      for pad in ["", "                    "] {
        let text = format!("{{\"{other}\":1}}{pad}");
        let mut c = Cursor::new(&text, Limits::new());
        assert_eq!(c.enter_object(), Ok(true));
        assert!(
          matches!(c.key_in(&single), Ok(Key::Other(t)) if t.raw() == other),
          "len {len} other {other:?}"
        );
        assert_object_agrees(&text, Limits::new(), &single);
      }
    }

    let trio = Names::new([base.as_str(), prefix, ext.as_str()]).unwrap();
    for (want, candidate) in [base.as_str(), prefix, ext.as_str()]
      .into_iter()
      .enumerate()
    {
      for pad in ["", "                    "] {
        let text = format!("{{\"{candidate}\":1}}{pad}");
        let mut c = Cursor::new(&text, Limits::new());
        assert_eq!(c.enter_object(), Ok(true));
        let mut f = c.clone();
        assert!(
          matches!(c.key_in(&trio), Ok(Key::Known(got)) if got == want),
          "len {len} candidate {candidate:?}"
        );
        assert_eq!(f.find(&trio, |_| true), Ok(Some(want)));
      }
    }
  }
}

/// What the documentation says of its size.
#[test]
fn eighty_two_bytes_for_each() {
  assert_eq!(size_of::<Names<40>>(), 3328);
  assert_eq!(size_of::<Names<255>>(), 20_928);
  assert_eq!(size_of::<Names<1000>>(), 82_048);
}
