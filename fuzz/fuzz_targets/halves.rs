#![no_main]
#![allow(dead_code)]

// These are the same private modules used by the library, compiled without cfg(test).
#[rustfmt::skip]
#[path = "../../src/error.rs"]
mod error;
#[rustfmt::skip]
#[path = "../../src/exact.rs"]
mod exact;
#[rustfmt::skip]
#[path = "../../src/inline.rs"]
mod inline;
#[rustfmt::skip]
#[path = "../../src/limits.rs"]
mod limits;
#[rustfmt::skip]
#[path = "../../src/names.rs"]
mod names;
#[rustfmt::skip]
#[path = "../../src/number.rs"]
mod number;
#[rustfmt::skip]
#[path = "../../src/scan.rs"]
mod scan;

use error::{Error, ErrorKind};
use jsontext::{Kind, Text};
use libfuzzer_sys::fuzz_target;
use limits::Limits;

fn compare(bytes: &[u8], at: usize) {
  if let Some((byte, place)) = inline::near(bytes, at) {
    assert_eq!(Some(&byte), bytes.get(place));
    assert_eq!(place, scan::blanks(bytes, at));
  }

  for object in [false, true] {
    let settle = |(inside, place): (bool, usize)| {
      (
        inside,
        if inside {
          place
        } else {
          scan::blanks(bytes, place)
        },
      )
    };
    if let Some(answer) = inline::enter(bytes, at, object).map(settle) {
      assert_eq!(
        Ok(answer),
        exact::enter(bytes, at, object, 0, Limits::new())
      );
    }
    if let Some(answer) = inline::next(bytes, at, object).map(settle) {
      assert_eq!(Ok(answer), exact::next(bytes, at, object, 1));
    }
  }

  for limit in [0, 7, 14, 15, 16, u32::MAX] {
    if let Some(end) = inline::text(bytes, at, limit) {
      let answer = exact::text(bytes, at, limit).expect("inline text accepted an error");
      assert_eq!((answer.end, answer.escaped), (end, false));
    }
    if let Some((end, value)) = inline::key(bytes, at, limit) {
      let (name, exact_value) = exact::key(bytes, at, limit).expect("inline key accepted an error");
      assert_eq!((name.end, name.escaped, exact_value), (end, false, value));
    }

    for quoted in [false, true] {
      let exact = if quoted {
        exact::quoted(bytes, at, limit)
      } else {
        exact::number(bytes, at, limit)
      };
      macro_rules! integer {
        ($($ty:ty),*) => {$({
          if let Some((value, end)) = number::inline_int::<$ty>(bytes, at, limit, quoted) {
            let parsed = exact.expect("inline integer accepted an error");
            assert!(parsed.is_integer());
            assert_eq!(parsed.to_int::<$ty>(bytes), Some(value));
            assert_eq!(end, parsed.end + usize::from(quoted));
          }
        })*};
      }
      integer!(u8, u16, u32, u64, u128, i8, i16, i32, i64, i128);
      macro_rules! decimal {
        ($($ty:ty),*) => {$({
          if let Some((value, end)) = number::inline_digits::<$ty>(bytes, at, limit, quoted) {
            let parsed = exact.expect("inline digits accepted an error");
            assert_eq!(parsed.to_digits::<$ty>(bytes), Some(value));
            assert_eq!(end, parsed.end + usize::from(quoted));
          }
        })*};
      }
      decimal!(u64, u128);
    }
  }

  for word in [b"true".as_slice(), b"false".as_slice(), b"null".as_slice()] {
    if let Some(end) = inline::word(bytes, at, word) {
      assert_eq!(Ok(end), exact::literal(bytes, at));
    }
  }
  if let Some(end) = inline::empty(bytes, at) {
    assert_eq!(Ok(end), exact::pass(bytes, at, 0, Limits::new()));
  }
  if let Some(end) = inline::close(bytes, at) {
    assert_eq!(Ok(end), exact::close(bytes, at, 1, 1));
  }
}

fuzz_target!(|data: &[u8]| {
  for at in 0..=data.len().min(256) {
    compare(data, at);
  }
  for at in data.len().saturating_sub(17)..=data.len() {
    if at > 256 {
      compare(data, at);
    }
  }
});
