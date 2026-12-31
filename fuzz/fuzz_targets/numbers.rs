#![no_main]

#[path = "../support/reader.rs"]
mod reader;

use jsontext::{Cursor, ErrorKind, Limits};
use libfuzzer_sys::fuzz_target;
use reader::run;

fn grammar(text: &str) -> bool {
  let bytes = text.as_bytes();
  let mut at = usize::from(bytes.first() == Some(&b'-'));
  match bytes.get(at) {
    Some(b'0') => at += 1,
    Some(b'1'..=b'9') => {
      at += 1;
      while bytes.get(at).is_some_and(u8::is_ascii_digit) {
        at += 1;
      }
    }
    _ => return false,
  }
  if bytes.get(at) == Some(&b'.') {
    at += 1;
    let start = at;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
      at += 1;
    }
    if at == start {
      return false;
    }
  }
  if matches!(bytes.get(at), Some(b'e' | b'E')) {
    at += 1;
    if matches!(bytes.get(at), Some(b'+' | b'-')) {
      at += 1;
    }
    let start = at;
    while bytes.get(at).is_some_and(u8::is_ascii_digit) {
      at += 1;
    }
    if at == start {
      return false;
    }
  }
  at == bytes.len()
}

fn decimal(text: &str) -> Option<(bool, u128, i32)> {
  let (negative, unsigned) = match text.strip_prefix('-') {
    Some(rest) => (true, rest),
    None => (false, text),
  };
  let (mantissa, power) = match unsigned.find(['e', 'E']) {
    Some(at) => (&unsigned[..at], unsigned[at + 1..].parse::<i128>().ok()?),
    None => (unsigned, 0),
  };
  let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
  let value = format!("{whole}{fraction}").parse::<u128>().ok()?;
  let scale = i128::try_from(fraction.len()).ok()?.checked_sub(power)?;
  if !(-i128::from(i32::MAX)..=i128::from(i32::MAX)).contains(&scale) {
    return None;
  }
  Some((negative, value, scale as i32))
}

fn accepted(candidate: &str, quoted: bool) -> bool {
  let text = if quoted {
    format!("  \"{candidate}\"  ")
  } else {
    format!("  {candidate}  ")
  };
  let mut cursor = Cursor::new(&text, Limits::new());
  let result = if quoted {
    run(&mut cursor, Cursor::quoted_number)
  } else {
    run(&mut cursor, Cursor::number)
  };
  result.is_ok() && cursor.end().is_ok()
}

fn valid_number(candidate: &str, quoted: bool, limit: u32) {
  let text = if quoted {
    format!("  \"{candidate}\"  ")
  } else {
    format!("  {candidate}  ")
  };
  let limits = Limits::new().with_number(limit);
  let too_long = limit != u32::MAX && candidate.len() > limit as usize;
  let is_integer = !candidate.contains(['.', 'e', 'E']);

  let mut cursor = Cursor::new(&text, limits);
  let result = if quoted {
    run(&mut cursor, Cursor::quoted_number)
  } else {
    run(&mut cursor, Cursor::number)
  };
  if too_long {
    let error = result.unwrap_err();
    assert_eq!(
      (error.kind(), error.offset()),
      (ErrorKind::NumberTooLong, 2)
    );
  } else {
    assert_eq!(result.unwrap(), candidate);
    assert_eq!(cursor.end(), Ok(()));
  }

  macro_rules! integers {
    ($unsigned:expr; $($ty:ty),*) => {$({
      let expected: Result<$ty, ErrorKind> = if too_long {
        Err(ErrorKind::NumberTooLong)
      } else if !is_integer {
        Err(ErrorKind::NotAnInteger)
      } else if $unsigned && candidate.starts_with('-') {
        Err(ErrorKind::OutOfRange)
      } else {
        candidate.parse::<$ty>().map_err(|_| ErrorKind::OutOfRange)
      };
      let mut cursor = Cursor::new(&text, limits);
      let result = if quoted {
        run(&mut cursor, Cursor::quoted_int::<$ty>)
      } else {
        run(&mut cursor, Cursor::int::<$ty>)
      };
      match expected {
        Ok(value) => {
          assert_eq!(result.unwrap(), value, "{candidate:?}");
          assert_eq!(cursor.end(), Ok(()));
        }
        Err(kind) => {
          let error = result.unwrap_err();
          assert_eq!((error.kind(), error.offset()), (kind, 2), "{candidate:?}");
        }
      }
    })*};
  }
  integers!(true; u8, u16, u32, u64, u128);
  integers!(false; i8, i16, i32, i64, i128);

  macro_rules! decimals {
    ($($ty:ty),*) => {$({
      let expected = if too_long {
        Err(ErrorKind::NumberTooLong)
      } else {
        decimal(candidate)
          .and_then(|(negative, value, scale)| <$ty>::try_from(value).ok().map(|value| (negative, value, scale)))
          .ok_or(ErrorKind::OutOfRange)
      };
      let mut cursor = Cursor::new(&text, limits);
      let result = if quoted {
        run(&mut cursor, Cursor::quoted_digits::<$ty>)
      } else {
        run(&mut cursor, Cursor::digits::<$ty>)
      };
      match expected {
        Ok(value) => {
          let got = result.unwrap();
          assert_eq!((got.is_negative(), got.digits(), got.scale()), value, "{candidate:?}");
          assert_eq!(cursor.end(), Ok(()));
        }
        Err(kind) => {
          let error = result.unwrap_err();
          assert_eq!((error.kind(), error.offset()), (kind, 2), "{candidate:?}");
        }
      }
    })*};
  }
  decimals!(u64, u128);
}

fn exercise(candidate: &str) {
  let bare = candidate.trim_matches([' ', '\t', '\n', '\r']);
  assert_eq!(accepted(candidate, false), grammar(bare), "{candidate:?}");
  assert_eq!(
    accepted(candidate, true),
    grammar(candidate),
    "{candidate:?}"
  );
  if grammar(candidate) {
    for limit in [
      0,
      15,
      candidate.len().saturating_sub(1) as u32,
      candidate.len() as u32,
      u32::MAX,
    ] {
      valid_number(candidate, false, limit);
      valid_number(candidate, true, limit);
    }
  } else {
    for quoted in [false, true] {
      let text = if quoted {
        format!("  \"{candidate}\"  ")
      } else {
        format!("  {candidate}  ")
      };
      let mut cursor = Cursor::new(&text, Limits::new());
      if quoted {
        let _ = run(&mut cursor, Cursor::quoted_int::<i128>);
        let _ = run(&mut cursor, Cursor::quoted_digits::<u64>);
      } else {
        let _ = run(&mut cursor, Cursor::int::<i128>);
        let _ = run(&mut cursor, Cursor::digits::<u64>);
      }
    }
  }
}

fn generated(data: &[u8]) -> String {
  let bits = reader::choices(data);
  let mut out = String::new();
  if bits & 1 != 0 {
    out.push('-');
  }
  let count = 1 + (bits as usize >> 1) % 40;
  let digit = |at: usize| -> char {
    char::from(b'0' + data.get(at % data.len().max(1)).copied().unwrap_or(0) % 10)
  };
  out.push(char::from(b'1' + (bits >> 8) as u8 % 9));
  for at in 1..count {
    out.push(digit(at));
  }
  if bits & 2 != 0 {
    out.push('.');
    for at in 0..(1 + ((bits >> 16) as usize % 20)) {
      out.push(digit(at));
    }
  }
  if bits & 4 != 0 {
    let exponent = [
      0_i64,
      1,
      -1,
      40,
      -40,
      i32::MAX as i64,
      i32::MIN as i64,
      2_147_483_648,
    ][(bits >> 24) as usize % 8];
    out.push('e');
    out.push_str(&exponent.to_string());
  }
  out
}

fuzz_target!(|data: &[u8]| {
  let data = &data[..data.len().min(512)];
  if let Ok(text) = std::str::from_utf8(data) {
    exercise(text);
  }
  exercise(&generated(data));
});
