#![no_main]

#[path = "../support/reader.rs"]
mod reader;

use std::mem::MaybeUninit;

use jsontext::{Checked, Cursor, Digits, ErrorKind, Full, Limits, Room, Writer, escaped};
use libfuzzer_sys::fuzz_target;

fn capacities(
  expected: &str,
  mut write: impl FnMut(&mut Writer<'_>) -> Result<(), Full>,
) -> String {
  let mut exact_output = None;
  for capacity in [
    0,
    expected.len() / 2,
    expected.len().saturating_sub(1),
    expected.len(),
    expected.len() + 1,
  ] {
    let mut uninitialized = vec![MaybeUninit::uninit(); capacity];
    // The first and the last byte are not lent.
    let mut ordinary = vec![0xFF_u8; capacity + 2];
    for room in [
      Room::uninit(&mut uninitialized),
      Room::new(&mut ordinary[1..1 + capacity]),
    ] {
      let mut writer = Writer::new(room);
      let result = write(&mut writer);
      if capacity < expected.len() {
        assert_eq!(result, Err(Full));
        assert_eq!(writer.len(), 0);
        assert_eq!(writer.spare(), capacity);
        if capacity >= 4 {
          writer.null().unwrap();
          assert_eq!(writer.finish(), "null");
        }
      } else {
        result.unwrap();
        assert_eq!(writer.len(), expected.len());
        let output = writer.finish();
        assert_eq!(output, expected);
        if capacity == expected.len() {
          exact_output = Some(output.to_owned());
        }
      }
    }
    assert_eq!((ordinary[0], ordinary[capacity + 1]), (0xFF, 0xFF));
  }
  exact_output.unwrap()
}

fn decimal(negative: bool, digits: u128, scale: i32) -> String {
  let digits = digits.to_string();
  let sign = if negative { "-" } else { "" };
  if !(0..=40).contains(&scale) {
    return format!("{sign}{digits}e{}", -i64::from(scale));
  }
  let scale = scale as usize;
  if scale == 0 {
    return format!("{sign}{digits}");
  }
  if scale < digits.len() {
    let split = digits.len() - scale;
    format!("{sign}{}.{}", &digits[..split], &digits[split..])
  } else {
    format!("{sign}0.{}{digits}", "0".repeat(scale - digits.len()))
  }
}

fn text_part(text: &str, available: usize) {
  let mut expected_bytes = 0;
  let mut expected_output = String::new();
  for character in text.chars() {
    let escaped = serde_json::to_string(&character.to_string()).unwrap();
    let escaped = &escaped[1..escaped.len() - 1];
    if expected_output.len() + escaped.len() > available {
      break;
    }
    expected_output.push_str(escaped);
    expected_bytes += character.len_utf8();
  }
  let mut room = vec![MaybeUninit::uninit(); available + 1];
  let mut writer = Writer::new(Room::uninit(&mut room));
  writer.raw("\"").unwrap();
  assert_eq!(writer.text_part(text), expected_bytes);
  assert_eq!(writer.len(), 1 + expected_output.len());
  if writer.spare() != 0 {
    writer.raw("\"").unwrap();
    assert_eq!(writer.finish(), format!("\"{expected_output}\"").as_str());
  }
}

fn string_roundtrip(text: &str, bits: u64) {
  let expected = serde_json::to_string(text).unwrap();
  let output = capacities(&expected, |writer| writer.text(text));
  assert_eq!(
    escaped(text).collect::<String>(),
    expected[1..expected.len() - 1]
  );
  assert_eq!(serde_json::from_str::<String>(&output).unwrap(), text);
  let mut cursor = Cursor::new(&output, Limits::new());
  let parsed = cursor.text().unwrap();
  assert!(parsed.is(text));
  let capacity = bits as usize % (text.len() + 1);
  for size in [capacity, text.len()] {
    let mut uninitialized = vec![MaybeUninit::uninit(); text.len() + size];
    let mut ordinary = vec![0xFF_u8; text.len() + size];
    for room in [Room::uninit(&mut uninitialized), Room::new(&mut ordinary)] {
      let (first, spare) = parsed.unescape(room).unwrap();
      assert_eq!(spare.len(), size);
      // Behind the first one, in the `size` bytes that it has left.
      let unescaped = parsed.unescape(spare);
      if size < text.len() {
        assert!(unescaped.is_none());
      } else {
        let (written, spare) = unescaped.unwrap();
        assert_eq!(written, text);
        assert_eq!(spare.len(), size - text.len());
      }
      assert_eq!(first, text);
    }
  }
  assert_eq!(cursor.end(), Ok(()));
  let inside = expected.len() - 2;
  text_part(text, bits as usize % (inside + 2));
}

fn numeric_roundtrip(data: &[u8], bits: u64) {
  let mut bytes = [0_u8; 16];
  for (to, from) in bytes.iter_mut().zip(data.iter().copied().cycle().take(16)) {
    *to = from;
  }
  let unsigned = u128::from_le_bytes(bytes);
  let signed = i128::from_le_bytes(bytes);
  let integer = signed.to_string();
  let output = capacities(&integer, |writer| writer.int(signed));
  let quoted_output = capacities(&format!("\"{integer}\""), |writer| {
    writer.quoted_int(signed)
  });
  assert_eq!(
    Cursor::new(&output, Limits::new()).int::<i128>(),
    Ok(signed)
  );
  assert_eq!(
    Cursor::new(&quoted_output, Limits::new()).quoted_int::<i128>(),
    Ok(signed)
  );

  let negative = bits & 1 != 0;
  let scale = [0, 1, 2, 39, 40, 41, -1, -40, i32::MAX, i32::MIN][(bits >> 8) as usize % 10];
  let value = Digits::new(negative, unsigned, scale);
  let expected = decimal(negative, unsigned, scale);
  let output = capacities(&expected, |writer| writer.digits(value));
  let quoted_output = capacities(&format!("\"{expected}\""), |writer| {
    writer.quoted_digits(value)
  });
  for (quoted, text) in [(false, &output), (true, &quoted_output)] {
    let mut cursor = Cursor::new(text, Limits::new());
    let parsed = if quoted {
      cursor.quoted_digits::<u128>()
    } else {
      cursor.digits::<u128>()
    };
    if scale == i32::MIN {
      assert_eq!(parsed.unwrap_err().kind(), ErrorKind::OutOfRange);
      assert_eq!((cursor.at(), cursor.depth()), (0, 0));
    } else {
      assert_eq!(parsed.unwrap(), value);
      assert_eq!(cursor.end(), Ok(()));
    }
  }
}

fuzz_target!(|data: &[u8]| {
  let data = &data[..data.len().min(512)];
  let bits = reader::choices(data);
  let text = String::from_utf8_lossy(data);
  string_roundtrip(&text, bits);
  numeric_roundtrip(data, bits);
  if let Ok(value) = Checked::new(&text, Limits::new()) {
    let expected = format!("[{}]", text.trim_matches([' ', '\t', '\n', '\r']));
    let mut bytes = vec![0xFF_u8; expected.len()];
    let mut writer = Writer::new(Room::new(&mut bytes));
    writer.raw("[").unwrap();
    writer.value(value).unwrap();
    writer.raw("]").unwrap();
    assert_eq!(writer.finish(), expected.as_str());
  }
});
