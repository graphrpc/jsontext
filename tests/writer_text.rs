use core::mem::MaybeUninit;

use jsontext::{Room, Writer};

fn written(text: &str) -> String {
  let mut room = vec![MaybeUninit::uninit(); Writer::max_text_len(text.len())];
  let mut writer = Writer::new(Room::uninit(&mut room));
  writer.text(text).unwrap();
  writer.finish().to_owned()
}

#[test]
fn the_escaping_map_is_minimal() {
  assert_eq!(written("plain"), r#""plain""#);
  assert_eq!(written("a\"b"), r#""a\"b""#);
  assert_eq!(written("a\\b"), r#""a\\b""#);
  assert_eq!(written("\u{8}\u{c}\n\r\t"), r#""\b\f\n\r\t""#);
  assert_eq!(written("\u{0}\u{1}\u{1f}"), r#""\u0000\u0001\u001f""#);
  assert_eq!(written("a/b"), r#""a/b""#);
  assert_eq!(written("\u{2028}\u{2029}"), "\"\u{2028}\u{2029}\"");
}

#[test]
fn every_control_has_its_expected_spelling() {
  let input: String = (0..=0x1f)
    .map(|byte| char::from_u32(byte).unwrap())
    .collect();
  let expected = concat!(
    "\"\\u0000\\u0001\\u0002\\u0003\\u0004\\u0005\\u0006\\u0007",
    "\\b\\t\\n\\u000b\\f\\r\\u000e\\u000f",
    "\\u0010\\u0011\\u0012\\u0013\\u0014\\u0015\\u0016\\u0017",
    "\\u0018\\u0019\\u001a\\u001b\\u001c\\u001d\\u001e\\u001f\""
  );
  assert_eq!(written(&input), expected);
}

#[test]
fn characters_above_the_control_range_stay_utf8() {
  for code in [
    0x20, 0x7f, 0x80, 0xff, 0x7ff, 0x800, 0x2028, 0x2029, 0xfffd, 0xffff, 0x1_0000, 0x1_f600,
    0x10_ffff,
  ] {
    let character = char::from_u32(code).unwrap();
    assert_eq!(written(&character.to_string()), format!("\"{character}\""));
  }
}

#[test]
fn text_part_counts_source_bytes_and_keeps_each_escape_whole() {
  for (capacity, text) in [(4, "é\n"), (8, "é\u{1f}")] {
    let mut bytes = [MaybeUninit::uninit(); 8];
    let mut writer = Writer::new(Room::uninit(&mut bytes[..capacity]));
    writer.raw("\"").unwrap();
    assert_eq!(writer.text_part(text), 2);
    writer.raw("\"").unwrap();
    assert_eq!(writer.finish(), "\"é\"");
  }
}

#[test]
fn text_part_accepts_a_complete_multibyte_character_and_escape() {
  let mut bytes = [MaybeUninit::uninit(); 6];
  let mut writer = Writer::new(Room::uninit(&mut bytes));
  writer.raw("\"").unwrap();
  assert_eq!(writer.text_part("é\n"), 3);
  writer.raw("\"").unwrap();
  assert_eq!(writer.finish(), "\"é\\n\"");
}

#[test]
fn fragments_make_one_escaped_string() {
  let mut room = [MaybeUninit::uninit(); 32];
  let mut writer = Writer::new(Room::uninit(&mut room));
  writer.raw("\"").unwrap();
  assert_eq!(writer.text_part("a\""), 2);
  assert_eq!(writer.text_part("\\b\n"), 3);
  writer.raw("\"").unwrap();
  assert_eq!(writer.finish(), r#""a\"\\b\n""#);
}
