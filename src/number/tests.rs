use std::{
  fmt::Debug,
  format,
  string::{String, ToString as _},
};

use super::*;
use crate::{Cursor, Error, ErrorKind, Limits};

/// Runs an operation on a text that it has to pass as a whole.
fn whole<'a, T>(
  text: &'a str,
  operation: impl FnOnce(&mut Cursor<'a>) -> Result<T, Error>,
) -> Result<T, Error> {
  let mut cursor = Cursor::new(text, Limits::new());
  let answer = operation(&mut cursor)?;
  assert_eq!(cursor.end(), Ok(()), "{text}");
  Ok(answer)
}

fn int<T: Int + PartialEq + Debug>(text: &str) -> Result<T, ErrorKind> {
  let bare = whole(&format!("{text}                "), Cursor::int);
  let quoted = whole(
    &format!("\"{text}\"                "),
    Cursor::quoted_int::<T>,
  );
  match (bare, quoted) {
    (Ok(int), Ok(quoted)) => {
      assert_eq!(int, quoted, "{text}");
      Ok(int)
    }
    (Err(bare), Err(quoted)) if bare.kind() == quoted.kind() => Err(bare.kind()),
    _ => panic!("{text} is read in two ways"),
  }
}

fn digits<T: Unsigned + PartialEq + Debug>(text: &str) -> Result<(bool, T, i32), ErrorKind> {
  let digits = whole(&format!("{text}                "), Cursor::digits);
  let quoted = whole(
    &format!("\"{text}\"                "),
    Cursor::quoted_digits,
  );
  assert_eq!(
    digits.map_err(|error| error.kind()),
    quoted.map_err(|error| error.kind()),
    "{text}"
  );
  digits
    .map(|digits| (digits.is_negative(), digits.digits(), digits.scale()))
    .map_err(|error| error.kind())
}

/// Around both ends of each type, against the arithmetic of the next larger one.
#[test]
fn the_edges_of_every_type() {
  macro_rules! edges {
    ($($int:ty),*) => {$(
      for edge in [i128::from(<$int>::MIN), i128::from(<$int>::MAX), 0] {
        for distance in (-300..=300).step_by(if cfg!(miri) { 43 } else { 1 }) {
          let value = edge + distance;
          let expected = <$int>::try_from(value).map_err(|_| ErrorKind::OutOfRange);
          assert_eq!(int::<$int>(&value.to_string()), expected, "{value}");
        }
      }
    )*};
  }
  edges!(u8, u16, u32, u64, i8, i16, i32, i64);
}

#[test]
fn the_edges_of_128_bits() {
  let unsigned = "340282366920938463463374607431768211455";
  assert_eq!(int(unsigned), Ok(u128::MAX));
  assert_eq!(
    int::<u128>("340282366920938463463374607431768211456"),
    Err(ErrorKind::OutOfRange)
  );
  assert_eq!(
    int::<u128>("1000000000000000000000000000000000000000"),
    Err(ErrorKind::OutOfRange)
  );
  assert_eq!(int::<i128>(unsigned), Err(ErrorKind::OutOfRange));
  assert_eq!(int(&i128::MAX.to_string()), Ok(i128::MAX));
  assert_eq!(int(&i128::MIN.to_string()), Ok(i128::MIN));
  assert_eq!(
    int::<i128>("170141183460469231731687303715884105728"),
    Err(ErrorKind::OutOfRange)
  );
  assert_eq!(
    int::<i128>("-170141183460469231731687303715884105729"),
    Err(ErrorKind::OutOfRange)
  );
}

#[test]
fn a_minus_and_zero() {
  assert_eq!(int::<i8>("-0"), Ok(0));
  assert_eq!(int::<u8>("-0"), Err(ErrorKind::OutOfRange));
  assert_eq!(int::<u8>("-1"), Err(ErrorKind::OutOfRange));
  assert_eq!(digits::<u64>("-0"), Ok((true, 0, 0)));
  assert_eq!(digits::<u64>("-0.00"), Ok((true, 0, 2)));
}

#[test]
fn an_integer_is_one_by_its_spelling() {
  for text in [
    "1.0",
    "1e2",
    "1E-2",
    "0.0",
    "100000000000000000000000000000000000000000.0",
  ] {
    assert_eq!(int::<u64>(text), Err(ErrorKind::NotAnInteger), "{text}");
  }
}

#[test]
fn digits_and_a_scale() {
  for (text, expected) in [
    ("14.3161", (false, 143161, 4)),
    ("1.50", (false, 150, 2)),
    ("0.000123", (false, 123, 6)),
    ("1e3", (false, 1, -3)),
    ("-1.25E+1", (true, 125, 1)),
    ("1.25e-1", (false, 125, 3)),
    ("0.00e+00000000000000000000000000000001", (false, 0, 1)),
    ("18446744073709551615", (false, u64::MAX, 0)),
    (
      "0.00000000000000000000000000000000000000000000000001",
      (false, 1, 50),
    ),
  ] {
    assert_eq!(digits(text), Ok(expected), "{text}");
  }
  assert_eq!(
    digits::<u64>("18446744073709551616"),
    Err(ErrorKind::OutOfRange)
  );
  assert_eq!(
    digits::<u64>("1844674407370955161.6"),
    Err(ErrorKind::OutOfRange)
  );
  assert_eq!(
    digits("1844674407370955161.6"),
    Ok((false, 18_446_744_073_709_551_616_u128, 1))
  );
}

/// The scale has to have a negative, and nothing wraps on the way to it.
#[test]
fn the_edges_of_the_scale() {
  let scale = |text: &str| digits::<u64>(text).map(|(_, _, scale)| scale);
  assert_eq!(scale("1e2147483647"), Ok(-i32::MAX));
  assert_eq!(scale("1e2147483648"), Err(ErrorKind::OutOfRange));
  assert_eq!(scale("1.5e2147483648"), Ok(-i32::MAX));
  assert_eq!(scale("1e-2147483647"), Ok(i32::MAX));
  assert_eq!(scale("1.5e-2147483646"), Ok(i32::MAX));
  assert_eq!(scale("1.5e-2147483647"), Err(ErrorKind::OutOfRange));
  assert_eq!(scale("0e18446744073709551615"), Err(ErrorKind::OutOfRange));
  assert_eq!(scale("0e18446744073709551616"), Err(ErrorKind::OutOfRange));
  assert_eq!(
    scale("0e-99999999999999999999999999"),
    Err(ErrorKind::OutOfRange)
  );
}

/// Numbers with 0 to 42 digits, the point at every place, against arithmetic digit by digit.
#[test]
fn every_length_and_every_point() {
  const DIGITS: &str = "987654321098765432109876543210987654321098";
  for length in 1..=DIGITS.len() {
    let mut value = Some(0u128);
    for digit in DIGITS[..length].bytes() {
      let digit = u128::from(digit - b'0');
      value = value.and_then(|value| value.checked_mul(10)?.checked_add(digit));
    }
    for part in 0..length {
      let (whole, part) = DIGITS[..length].split_at(length - part);
      let text: String = if part.is_empty() {
        whole.into()
      } else {
        format!("{whole}.{part}")
      };
      let expected = value.map(|value| (false, value, part.len() as i32));
      assert_eq!(
        digits(&text),
        expected.ok_or(ErrorKind::OutOfRange),
        "{text}"
      );
    }
  }
}

/// An accepted short answer must have the same value and end as the exact road, even on broken bytes.
fn compare_halves(bytes: &[u8], at: usize, limit: u32, quoted: bool) {
  let exact = if quoted {
    crate::exact::quoted(bytes, at, limit)
  } else {
    crate::exact::number(bytes, at, limit)
  };
  macro_rules! integer {
    ($($ty:ty),*) => {$({
      if let Some((got, end)) = inline_int::<$ty>(bytes, at, limit, quoted) {
        let number = exact.expect("inline integer accepted an error");
        assert!(number.is_integer(), "{bytes:?} at {at}");
        assert_eq!(number.to_int::<$ty>(bytes), Some(got), "{bytes:?} at {at}");
        assert_eq!(end, number.end + usize::from(quoted), "{bytes:?} at {at}");
      }
    })*};
  }
  integer!(u8, u16, u32, u64, u128, i8, i16, i32, i64, i128);
  macro_rules! decimal {
    ($($ty:ty),*) => {$({
      if let Some((got, end)) = inline_digits::<$ty>(bytes, at, limit, quoted) {
        let number = exact.expect("inline digits accepted an error");
        assert_eq!(number.to_digits::<$ty>(bytes), Some(got), "{bytes:?} at {at}");
        assert_eq!(end, number.end + usize::from(quoted), "{bytes:?} at {at}");
      }
    })*};
  }
  decimal!(u64, u128);
}

/// Every point, sign and window edge, with a nonzero offset and with and without quotes.
#[test]
fn numeric_windows() {
  for count in 1..=16 {
    if cfg!(miri) && ![1, 14, 15, 16].contains(&count) {
      continue;
    }
    let digits = "1234567890123456".get(..count).unwrap();
    for point in 0..count {
      if cfg!(miri) && point > 1 && point + 1 < count {
        continue;
      }
      for negative in [false, true] {
        let sign = if negative { "-" } else { "" };
        let token = if point == 0 {
          format!("{sign}{digits}")
        } else {
          format!("{sign}{}.{}", &digits[..point], &digits[point..])
        };
        for quoted in [false, true] {
          for behind in 0..=17 {
            if cfg!(miri) && ![0, 1, 15, 16, 17].contains(&behind) {
              continue;
            }
            let quotes = if quoted { "\"" } else { "" };
            let text = format!("xx{quotes}{token}{quotes}{}", ",".repeat(behind));
            let bytes = text.as_bytes();
            for limit in [0, 7, 14, 15, u32::MAX] {
              compare_halves(bytes, 2, limit, quoted);
            }
            let window = bytes.len() - 2 - usize::from(quoted) >= 16;
            let ended = quoted || behind != 0;
            let eligible = window && ended && token.len() <= 15;
            assert_eq!(
              inline_digits::<u64>(bytes, 2, u32::MAX, quoted).is_some(),
              eligible,
              "{text:?}"
            );
            assert_eq!(
              inline_int::<i128>(bytes, 2, u32::MAX, quoted).is_some(),
              eligible && point == 0,
              "{text:?}"
            );
          }
        }
      }
    }
  }
}

#[test]
fn numeric_windows_with_arbitrary_bytes() {
  for quoted in [false, true] {
    for place in 0..16 {
      for byte in 0..=u8::MAX {
        if cfg!(miri) && ![0, b'"', b'-', b'.', b'0', b'9', b':', b'e', 0x80, 0xFF].contains(&byte)
        {
          continue;
        }
        let mut bytes = *b"xx\"12.34567890123,rest-of-the-input";
        let start = 3;
        bytes[start + place] = byte;
        if !quoted {
          compare_halves(&bytes, start, u32::MAX, false);
        } else {
          compare_halves(&bytes, start - 1, u32::MAX, true);
        }
      }
    }
  }
}

#[test]
fn missing_ends_and_other_uncertain_windows() {
  let no_end = b"-123456789012345,more";
  assert!(inline_int::<i64>(no_end, 0, u32::MAX, false).is_none());
  assert!(inline_digits::<u64>(no_end, 0, u32::MAX, false).is_none());
  let no_fraction_end = b"-1.2345678901234,more";
  assert!(inline_digits::<u64>(no_fraction_end, 0, u32::MAX, false).is_none());
  for text in [
    "00,                ",
    "01,                ",
    "1.0,               ",
    "1e2,               ",
    "1E2,               ",
    "1.,                ",
    ".1,                ",
    "-,                 ",
  ] {
    assert!(
      inline_int::<i64>(text.as_bytes(), 0, u32::MAX, false).is_none(),
      "{text}"
    );
  }
  for text in [
    "00,                ",
    "01,                ",
    "1..2,              ",
    "1.2.3,             ",
    "1e2,               ",
    "1E2,               ",
    "1.,                ",
    ".1,                ",
    "-,                 ",
  ] {
    assert!(
      inline_digits::<u64>(text.as_bytes(), 0, u32::MAX, false).is_none(),
      "{text}"
    );
  }
  for text in [
    "\"1,                ",
    "\"12.5x\"              ",
    "1\"                  ",
  ] {
    assert!(
      inline_int::<i64>(text.as_bytes(), 0, u32::MAX, true).is_none(),
      "{text}"
    );
    assert!(
      inline_digits::<u64>(text.as_bytes(), 0, u32::MAX, true).is_none(),
      "{text}"
    );
  }
}

/// The standard integer parsers supply an answer independent of either road.
#[test]
fn integers_against_standard_parsers() {
  let inputs = [
    "0",
    "-0",
    "1",
    "-1",
    "127",
    "128",
    "-128",
    "-129",
    "255",
    "256",
    "32767",
    "32768",
    "-32768",
    "-32769",
    "65535",
    "65536",
    "2147483647",
    "2147483648",
    "-2147483648",
    "-2147483649",
    "4294967295",
    "4294967296",
    "9223372036854775807",
    "9223372036854775808",
    "-9223372036854775808",
    "-9223372036854775809",
    "18446744073709551615",
    "18446744073709551616",
    "170141183460469231731687303715884105727",
    "170141183460469231731687303715884105728",
    "-170141183460469231731687303715884105728",
    "-170141183460469231731687303715884105729",
    "340282366920938463463374607431768211455",
    "340282366920938463463374607431768211456",
  ];
  macro_rules! check {
    ($unsigned:expr; $($ty:ty),*) => {$({
      for text in inputs {
        let expected = if $unsigned && text.starts_with('-') {
          Err(ErrorKind::OutOfRange)
        } else {
          text.parse::<$ty>().map_err(|_| ErrorKind::OutOfRange)
        };
        assert_eq!(int::<$ty>(text), expected, "{}: {text}", stringify!($ty));
      }
    })*};
  }
  check!(true; u8, u16, u32, u64, u128);
  check!(false; i8, i16, i32, i64, i128);
}

/// A decimal oracle built from the standard integer parser and signed scale arithmetic.
fn plain_decimal(text: &str) -> Option<(bool, u128, i32)> {
  let (negative, text) = match text.strip_prefix('-') {
    Some(rest) => (true, rest),
    None => (false, text),
  };
  let split = text.find('e').or_else(|| text.find('E'));
  let (mantissa, exponent) = match split {
    Some(at) => (&text[..at], text[at + 1..].parse::<i128>().ok()?),
    None => (text, 0),
  };
  let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
  let digits = format!("{whole}{fraction}").parse::<u128>().ok()?;
  let scale = i128::try_from(fraction.len()).ok()?.checked_sub(exponent)?;
  if scale < -i128::from(i32::MAX) || scale > i128::from(i32::MAX) {
    return None;
  }
  Some((negative, digits, scale as i32))
}

#[test]
fn decimals_against_standard_parser() {
  let inputs = [
    "0",
    "-0",
    "1.50",
    "-0.00000000000000000000000000000000001",
    "9999999999999999999",
    "99999999999999999999",
    "99999999999999999999999999999999999999",
    "340282366920938463463374607431768211455",
    "340282366920938463463374607431768211456",
    "1000000000000000000000000000000000000000",
    "0.0000000000000000000000000000000000000000001",
    "1.5e2147483648",
    "1e2147483648",
    "1e-2147483647",
    "1.5e-2147483647",
    "0e18446744073709551616",
    "0.00e+000000000000000000000000000001",
  ];
  for text in inputs {
    let expected = plain_decimal(text).ok_or(ErrorKind::OutOfRange);
    assert_eq!(digits::<u128>(text), expected, "{text}");
    let expected = expected.and_then(|(negative, digits, scale)| {
      u64::try_from(digits)
        .map(|digits| (negative, digits, scale))
        .map_err(|_| ErrorKind::OutOfRange)
    });
    assert_eq!(digits::<u64>(text), expected, "{text}");
  }
  let raw = "340282366920938463463374607431768211455";
  for at in 1..raw.len() {
    let text = format!("{}.{}", &raw[..at], &raw[at..]);
    assert_eq!(
      digits::<u128>(&text),
      plain_decimal(&text).ok_or(ErrorKind::OutOfRange),
      "{text}"
    );
  }
}

#[test]
fn errors_precede_limits_and_leave_the_cursor_in_place() {
  for quoted in [false, true] {
    let malformed = if quoted {
      "  \"12.x\",                "
    } else {
      "  12.x,                "
    };
    let long = if quoted {
      "  \"12.0\",                "
    } else {
      "  12.0,                "
    };
    for (text, kind, offset) in [
      (malformed, ErrorKind::InvalidNumber, 5 + usize::from(quoted)),
      (long, ErrorKind::NumberTooLong, 2),
    ] {
      let mut int = Cursor::new(text, Limits::new().with_number(1));
      let error = if quoted {
        int.quoted_int::<u8>()
      } else {
        int.int::<u8>()
      }
      .unwrap_err();
      assert_eq!(
        (error.kind(), error.offset(), int.at(), int.depth()),
        (kind, offset, 2, 0)
      );
      let mut digits = Cursor::new(text, Limits::new().with_number(1));
      let error = if quoted {
        digits.quoted_digits::<u64>()
      } else {
        digits.digits::<u64>()
      }
      .unwrap_err();
      assert_eq!(
        (error.kind(), error.offset(), digits.at(), digits.depth()),
        (kind, offset, 2, 0)
      );
    }
    let text = if quoted {
      "  \"300\",                "
    } else {
      "  300,                "
    };
    let mut cursor = Cursor::new(text, Limits::new());
    let error = if quoted {
      cursor.quoted_int::<u8>()
    } else {
      cursor.int::<u8>()
    }
    .unwrap_err();
    assert_eq!(
      (error.kind(), error.offset(), cursor.at()),
      (ErrorKind::OutOfRange, 2, 2)
    );
    let retry = if quoted {
      cursor.quoted_int::<u16>()
    } else {
      cursor.int::<u16>()
    };
    assert_eq!(retry, Ok(300));
    assert_eq!(text.as_bytes()[cursor.at()], b',');
  }
}
