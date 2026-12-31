#![no_main]

#[path = "../support/reader.rs"]
mod reader;

use jsontext::{Checked, Cursor, ErrorKind, Limits};
use libfuzzer_sys::fuzz_target;
use reader::{fault, plain};

fuzz_target!(|data: &[u8]| {
  let data = &data[..data.len().min(2048)];
  let text = match std::str::from_utf8(data) {
    Ok(text) => text,
    Err(expected) => {
      let error = Cursor::from_utf8(data, Limits::new()).unwrap_err();
      assert_eq!(
        (error.kind(), error.offset()),
        (ErrorKind::InvalidUtf8, expected.valid_up_to())
      );
      return;
    }
  };
  let bits = reader::choices(data);
  let depth = [0, 1, 2, 3, 5, 16, 64][bits as usize % 7];
  let text_limit = [0, 1, 7, 14, 15, 16, 32, u32::MAX][(bits >> 8) as usize % 8];
  let number_limit = [0, 1, 7, 14, 15, 16, 32, u32::MAX][(bits >> 16) as usize % 8];
  for limits in [
    Limits::new(),
    Limits::new()
      .with_depth(depth)
      .with_text(text_limit)
      .with_number(number_limit),
  ] {
    let (expected, broken) = plain::read(text, limits);
    let mut cursor = Cursor::from_utf8(data, limits).unwrap();
    let mut tokens = Vec::new();
    let result = reader::read(text, &mut cursor, &mut tokens).and_then(|()| cursor.end());
    assert_eq!(result.err().map(fault), broken, "{text:?} {limits:?}");
    let common = tokens.len().min(expected.len());
    assert_eq!(tokens[..common], expected[..common], "{text:?} {limits:?}");
    let checked = Checked::new(text, limits);
    assert_eq!(checked.err().map(fault), broken, "{text:?} {limits:?}");
    if broken.is_none() {
      assert_eq!(tokens, expected);
      assert_eq!(
        checked.unwrap().as_str(),
        text.trim_matches([' ', '\t', '\n', '\r'])
      );
      assert_eq!(cursor.depth(), 0);
    }
  }
});
