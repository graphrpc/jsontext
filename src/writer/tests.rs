use core::mem::MaybeUninit;

use std::{format, string::String};

use super::*;
use crate::Limits;

fn render(write: impl FnOnce(&mut Writer<'_>) -> Result<(), Full>) -> String {
  let mut bytes = [0u8; 256];
  let mut writer = Writer::new(Room::new(&mut bytes));
  write(&mut writer).unwrap();
  String::from(&*writer.finish())
}

fn all_capacities(expected: &str, mut write: impl FnMut(&mut Writer<'_>) -> Result<(), Full>) {
  for capacity in 0..=expected.len() + 1 {
    let mut bytes = [MaybeUninit::uninit(); 256];
    let mut writer = Writer::new(Room::uninit(&mut bytes[..capacity]));
    assert_eq!(writer.len(), 0);
    assert!(writer.is_empty());
    assert_eq!(writer.spare(), capacity);
    let result = write(&mut writer);
    if capacity < expected.len() {
      assert_eq!(
        result,
        Err(Full),
        "capacity {capacity}, expected {expected:?}"
      );
      assert_eq!(
        writer.len(),
        0,
        "capacity {capacity}, expected {expected:?}"
      );
      assert_eq!(writer.spare(), capacity);
      if capacity >= 4 {
        writer.null().unwrap();
        assert_eq!(writer.finish(), "null");
      }
    } else {
      assert_eq!(result, Ok(()), "capacity {capacity}, expected {expected:?}");
      assert_eq!(writer.len(), expected.len());
      assert_eq!(writer.spare(), capacity - expected.len());
      assert_eq!(writer.finish(), expected);
    }
  }
}

fn check_integer<T: Int>(value: T, expected: &str) {
  all_capacities(expected, |writer| writer.int(value));
  let quoted = format!("\"{expected}\"");
  all_capacities(&quoted, |writer| writer.quoted_int(value));
}

#[test]
fn integers_of_every_width() {
  macro_rules! edges {
    ($type:ty, $min:expr, $max:expr) => {{
      check_integer(<$type>::MIN, $min);
      check_integer(<$type>::MAX, $max);
    }};
  }
  edges!(u8, "0", "255");
  edges!(u16, "0", "65535");
  edges!(u32, "0", "4294967295");
  edges!(u64, "0", "18446744073709551615");
  edges!(u128, "0", "340282366920938463463374607431768211455");
  edges!(i8, "-128", "127");
  edges!(i16, "-32768", "32767");
  edges!(i32, "-2147483648", "2147483647");
  edges!(i64, "-9223372036854775808", "9223372036854775807");
  edges!(
    i128,
    "-170141183460469231731687303715884105728",
    "170141183460469231731687303715884105727"
  );
  check_integer(-2147483649i64, "-2147483649");
  check_integer(2147483648i64, "2147483648");
}

fn check_decimal<T: Unsigned>(value: Digits<T>, expected: &str) {
  all_capacities(expected, |writer| writer.digits(value));
  let quoted = format!("\"{expected}\"");
  all_capacities(&quoted, |writer| writer.quoted_digits(value));
}

#[test]
fn exact_decimal_spelling() {
  check_decimal(Digits::new(false, 143161u64, 4), "14.3161");
  check_decimal(Digits::new(false, 150u64, 2), "1.50");
  check_decimal(Digits::new(true, 0u64, 0), "-0");
  check_decimal(Digits::new(true, 0u64, 2), "-0.00");
  check_decimal(Digits::new(false, 1u64, 1), "0.1");
  check_decimal(Digits::new(false, 1u64, 2), "0.01");
  check_decimal(
    Digits::new(false, 1u64, 40),
    "0.0000000000000000000000000000000000000001",
  );
  check_decimal(
    Digits::new(true, 1u64, 40),
    "-0.0000000000000000000000000000000000000001",
  );
  check_decimal(Digits::new(false, 1u64, 41), "1e-41");
  check_decimal(Digits::new(false, 1u64, -1), "1e1");
  check_decimal(Digits::new(true, 0u64, i32::MIN), "-0e2147483648");
  check_decimal(
    Digits::new(true, u64::MAX, i32::MAX),
    "-18446744073709551615e-2147483647",
  );
  check_decimal(
    Digits::new(true, u128::MAX, i32::MAX),
    "-340282366920938463463374607431768211455e-2147483647",
  );
  check_decimal(
    Digits::new(false, u128::MAX, i32::MIN),
    "340282366920938463463374607431768211455e2147483648",
  );
  check_decimal(
    Digits::new(false, u128::MAX, 39),
    "0.340282366920938463463374607431768211455",
  );
}

#[test]
fn lengths_bound_the_output() {
  assert_eq!(Writer::max_text_len(0), 2);
  assert_eq!(Writer::max_text_len(5), 32);
  assert_eq!(Writer::max_text_len(usize::MAX), usize::MAX);
  assert_eq!(Writer::U64_MAX_LEN, "18446744073709551615".len());
  assert_eq!(Writer::I64_MAX_LEN, "-9223372036854775808".len());
  assert_eq!(
    Writer::U128_MAX_LEN,
    "340282366920938463463374607431768211455".len()
  );
  assert_eq!(
    Writer::I128_MAX_LEN,
    "-170141183460469231731687303715884105728".len()
  );
  assert_eq!(
    Writer::DIGITS_U64_MAX_LEN,
    "-0.0000000000000000000000000000000000000001".len()
  );
  assert_eq!(
    Writer::DIGITS_U128_MAX_LEN,
    "-340282366920938463463374607431768211455e-2147483647".len()
  );
  assert_eq!(Writer::QUOTED_U64_MAX_LEN, Writer::U64_MAX_LEN + 2);
  assert_eq!(Writer::QUOTED_I64_MAX_LEN, Writer::I64_MAX_LEN + 2);
  assert_eq!(Writer::QUOTED_U128_MAX_LEN, Writer::U128_MAX_LEN + 2);
  assert_eq!(Writer::QUOTED_I128_MAX_LEN, Writer::I128_MAX_LEN + 2);
  assert_eq!(
    Writer::QUOTED_DIGITS_U64_MAX_LEN,
    Writer::DIGITS_U64_MAX_LEN + 2
  );
  assert_eq!(
    Writer::QUOTED_DIGITS_U128_MAX_LEN,
    Writer::DIGITS_U128_MAX_LEN + 2
  );
  assert_eq!(Writer::BOOL_MAX_LEN, "false".len());
  assert_eq!(Writer::NULL_LEN, "null".len());
}

#[test]
fn text_and_checked_values_are_atomic() {
  all_capacities("\"é\\n\\u0000🙂\\\"\"", |writer| {
    writer.text("é\n\0🙂\"")
  });
  all_capacities("null", |writer| writer.raw("null"));
  all_capacities("true", |writer| writer.bool(true));
  all_capacities("false", |writer| writer.bool(false));
  all_capacities("null", |writer| writer.null());
  let checked = Checked::new(r#"{ "a" : [1, 2] }"#, Limits::new()).unwrap();
  all_capacities(r#"{ "a" : [1, 2] }"#, |writer| writer.value(checked));
}

#[test]
fn a_failed_value_can_be_replaced_inside_a_template() {
  for capacity in 3..=8 {
    let mut bytes = [MaybeUninit::uninit(); 8];
    let mut writer = Writer::new(Room::uninit(&mut bytes[..capacity]));
    writer.raw("[").unwrap();
    assert_eq!(
      writer.quoted_digits(Digits::new(true, 1234u64, 2)),
      Err(Full)
    );
    assert_eq!(writer.len(), 1);
    writer.int(0u8).unwrap();
    writer.raw("]").unwrap();
    assert_eq!(writer.finish(), "[0]");
  }
}

#[test]
fn text_part_takes_only_whole_characters_and_escapes() {
  let parts = [
    (0, ""),
    (1, "A"),
    (3, "Aé"),
    (4, "Aé\\n"),
    (5, "Aé\\n\\u0000"),
    (9, "Aé\\n\\u0000🙂"),
    (10, "Aé\\n\\u0000🙂Z"),
  ];
  let source = "Aé\n\0🙂Z";
  for capacity in 1..=22 {
    let mut bytes = [MaybeUninit::uninit(); 22];
    let mut writer = Writer::new(Room::uninit(&mut bytes[..capacity]));
    writer.raw("\"").unwrap();
    let &(consumed, expected) = parts
      .iter()
      .rev()
      .find(|(_, text)| text.len() < capacity)
      .unwrap();
    assert_eq!(writer.text_part(source), consumed, "capacity {capacity}");
    assert_eq!(
      writer.out.as_str(),
      format!("\"{expected}"),
      "capacity {capacity}"
    );
  }
  assert_eq!(
    render(|writer| {
      writer.raw("\"")?;
      assert_eq!(writer.text_part("a\n"), 2);
      assert_eq!(writer.text_part("é"), 2);
      writer.raw("\"")
    }),
    "\"a\\né\""
  );
}

#[test]
fn checked_text_and_quoted_numbers_can_be_names() {
  let checked = Checked::new(r#""a\u0062""#, Limits::new()).unwrap();
  assert_eq!(
    render(|writer| {
      writer.raw("{")?;
      writer.value(checked)?;
      writer.raw(":")?;
      writer.text("x")?;
      writer.raw(",")?;
      writer.quoted_int(17u8)?;
      writer.raw(":")?;
      writer.bool(true)?;
      writer.raw(",")?;
      writer.quoted_digits(Digits::new(false, 15u64, 1))?;
      writer.raw(":")?;
      writer.null()?;
      writer.raw("}")
    }),
    r#"{"a\u0062":"x","17":true,"1.5":null}"#
  );
}

#[test]
fn envelope_bytes() {
  assert_eq!(
    render(|writer| {
      writer.raw(r#"{"errors":[{"message":"#)?;
      writer.text("Cannot return null for non-nullable field Example.item.")?;
      writer.raw(r#","locations":[{"line":"#)?;
      writer.int(1u8)?;
      writer.raw(r#","column":"#)?;
      writer.int(20u8)?;
      writer.raw(r#"}],"path":["#)?;
      writer.text("sample")?;
      writer.raw(",")?;
      writer.text("readings")?;
      writer.raw(",")?;
      writer.int(1u8)?;
      writer.raw(",")?;
      writer.text("name")?;
      writer.raw(r#"]}],"data":{"sample":{"readings":null}},"extensions":{"traceId":"#)?;
      writer.text("9f2c")?;
      writer.raw("}}")
    }),
    concat!(
      r#"{"errors":[{"message":"Cannot return null for non-nullable field Example.item.","#,
      r#""locations":[{"line":1,"column":20}],"path":["sample","readings",1,"name"]}],"#,
      r#""data":{"sample":{"readings":null}},"extensions":{"traceId":"9f2c"}}"#,
    )
  );
}

#[cfg(debug_assertions)]
#[test]
fn debug_rejects_invalid_uses() {
  fn must_panic(action: impl FnOnce(&mut Writer<'_>) + std::panic::UnwindSafe) {
    assert!(
      std::panic::catch_unwind(|| {
        let mut bytes = [MaybeUninit::uninit(); 64];
        let mut writer = Writer::new(Room::uninit(&mut bytes));
        action(&mut writer);
      })
      .is_err()
    );
  }
  must_panic(|writer| {
    writer.raw("[}").unwrap();
  });
  must_panic(|writer| {
    writer.raw("{").unwrap();
    writer.int(1u8).unwrap();
  });
  must_panic(|writer| {
    writer.raw("\"").unwrap();
    writer.int(1u8).unwrap();
  });
  must_panic(|writer| {
    writer.text_part("outside");
  });
  must_panic(|writer| {
    writer.raw("\"\\").unwrap();
    writer.text_part("n");
  });
  assert!(
    std::panic::catch_unwind(|| {
      let mut bytes = [MaybeUninit::uninit(); 64];
      let mut writer = Writer::new(Room::uninit(&mut bytes));
      writer.raw("[").unwrap();
      let _ = writer.finish();
    })
    .is_err()
  );
}

#[test]
fn deep_nesting_through_raw_does_not_panic() {
  for depth in [65usize, 200] {
    let mut bytes = std::vec![MaybeUninit::uninit(); depth * 2 + 16];
    let mut writer = Writer::new(Room::uninit(&mut bytes));
    for _ in 0..depth {
      writer.raw("[").unwrap();
    }
    writer.int(1u8).unwrap();
    for _ in 0..depth {
      writer.raw("]").unwrap();
    }
    let expected = format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
    assert_eq!(&*writer.finish(), expected.as_str());
  }

  let mut bytes = std::vec![MaybeUninit::uninit(); 65 * 6 + 16];
  let mut writer = Writer::new(Room::uninit(&mut bytes));
  for _ in 0..65 {
    writer.raw("{\"a\":").unwrap();
  }
  writer.text("x").unwrap();
  for _ in 0..65 {
    writer.raw("}").unwrap();
  }
  let expected = format!("{}\"x\"{}", "{\"a\":".repeat(65), "}".repeat(65));
  assert_eq!(&*writer.finish(), expected.as_str());

  // Once the 65th bracket ends the check, further parts, values, text_part and finish pass.
  let mut bytes = std::vec![MaybeUninit::uninit(); 256];
  let mut writer = Writer::new(Room::uninit(&mut bytes));
  for _ in 0..65 {
    writer.raw("[").unwrap();
  }
  writer.raw("\"").unwrap();
  assert_eq!(writer.text_part("ok"), 2);
  writer.raw("\"").unwrap();
  assert_eq!(writer.finish().len(), 69);
}

#[cfg(debug_assertions)]
#[test]
fn depth_64_still_checks_misplaced_parts() {
  assert!(
    std::panic::catch_unwind(|| {
      let mut bytes = std::vec![MaybeUninit::uninit(); 256];
      let mut writer = Writer::new(Room::uninit(&mut bytes));
      for _ in 0..64 {
        writer.raw("[").unwrap();
      }
      writer.raw("}").unwrap();
    })
    .is_err()
  );
  assert!(
    std::panic::catch_unwind(|| {
      let mut bytes = std::vec![MaybeUninit::uninit(); 512];
      let mut writer = Writer::new(Room::uninit(&mut bytes));
      for _ in 0..64 {
        writer.raw("{\"a\":").unwrap();
      }
      writer.raw("]").unwrap();
    })
    .is_err()
  );
}
