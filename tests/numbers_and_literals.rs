//! Edge cases for RFC 8259 numbers, integers, exact decimals, and literals.

use jsontext::{Checked, Cursor, Digits, Error, ErrorKind, Limits};

fn fault_of<T>(result: Result<T, Error>) -> Option<(ErrorKind, usize)> {
  result.err().map(|error| (error.kind(), error.offset()))
}

#[test]
fn malformed_fraction_or_exponent_precedes_integer_overflow() {
  let cases: &[(&str, usize)] = &[
    ("18446744073709551615.", 21),
    ("18446744073709551616.", 21),
    ("-9223372036854775809.", 21),
    ("340282366920938463463374607431768211455.", 40),
    ("340282366920938463463374607431768211456.", 40),
    ("99999999999999999999999999999999999999999e", 42),
    ("99999999999999999999999999999999999999999e+", 43),
    ("99999999999999999999999999999999999999999.e1", 42),
  ];
  for &(raw, offset_in_num) in cases {
    let in_array = format!("[{raw}]");
    let expected = Some((ErrorKind::InvalidNumber, 1 + offset_in_num));

    let mut c_int = Cursor::new(&in_array, Limits::new());
    assert_eq!(c_int.enter_array(), Ok(true));
    assert_eq!(fault_of(c_int.int::<u64>()), expected, "u64 {raw}");
    assert_eq!((c_int.at(), c_int.depth()), (1, 1));

    let mut c_u128 = Cursor::new(&in_array, Limits::new());
    assert_eq!(c_u128.enter_array(), Ok(true));
    assert_eq!(fault_of(c_u128.int::<u128>()), expected, "u128 {raw}");
    assert_eq!((c_u128.at(), c_u128.depth()), (1, 1));

    let mut c_digits = Cursor::new(&in_array, Limits::new());
    assert_eq!(c_digits.enter_array(), Ok(true));
    assert_eq!(fault_of(c_digits.digits::<u64>()), expected, "digits {raw}");
    assert_eq!((c_digits.at(), c_digits.depth()), (1, 1));

    let mut c_num = Cursor::new(&in_array, Limits::new());
    assert_eq!(c_num.enter_array(), Ok(true));
    assert_eq!(fault_of(c_num.number()), expected, "number {raw}");

    let quoted = format!("\"{raw}\"");
    let mut c_qint = Cursor::new(&quoted, Limits::new());
    assert_eq!(
      fault_of(c_qint.quoted_int::<u128>()),
      expected,
      "quoted_int {raw}"
    );
    assert_eq!(c_qint.at(), 0);
  }
}

#[test]
fn non_rfc_number_extensions_rejected() {
  let root_rejected: &[(&str, ErrorKind, usize)] = &[
    ("0x1", ErrorKind::TrailingContent, 1),
    ("0Xff", ErrorKind::TrailingContent, 1),
    ("0b1", ErrorKind::TrailingContent, 1),
    ("0o7", ErrorKind::TrailingContent, 1),
    ("1_000", ErrorKind::TrailingContent, 1),
    ("1 000", ErrorKind::TrailingContent, 2),
    ("123u64", ErrorKind::TrailingContent, 3),
    ("1+2", ErrorKind::TrailingContent, 1),
    ("NaN", ErrorKind::UnexpectedByte, 0),
    ("-NaN", ErrorKind::InvalidNumber, 1),
    ("Infinity", ErrorKind::UnexpectedByte, 0),
    ("-Infinity", ErrorKind::InvalidNumber, 1),
    ("Inf", ErrorKind::UnexpectedByte, 0),
    ("\u{ff11}", ErrorKind::UnexpectedByte, 0),
  ];
  for &(input, kind, offset) in root_rejected {
    assert_eq!(
      fault_of(Checked::new(input, Limits::new())),
      Some((kind, offset)),
      "root {input:?}"
    );
  }

  for &(raw, offset) in &[
    ("0x1", 2),
    ("0b1", 2),
    ("0o7", 2),
    ("1_000", 2),
    ("123u64", 4),
    ("NaN", 1),
    ("Infinity", 1),
  ] {
    let quoted = format!("\"{raw}\"");
    assert_eq!(
      fault_of(Cursor::new(&quoted, Limits::new()).quoted_number()),
      Some((ErrorKind::InvalidNumber, offset)),
      "quoted {raw:?}"
    );
  }
}

#[test]
fn trailing_bytes_after_numbers_and_huge_exponents_rejected() {
  let cases: &[(&str, usize)] = &[
    ("1a", 1),
    ("1true", 1),
    ("0false", 1),
    ("1e99999999999999999999x", 22),
    ("-0e99999999999999999999z", 23),
    ("0.5e-99999999999999999999!", 25),
    ("123456789012345678901234567890q", 30),
  ];
  for &(input, bad_at) in cases {
    assert_eq!(
      fault_of(Checked::new(input, Limits::new())),
      Some((ErrorKind::TrailingContent, bad_at)),
      "root check {input:?}"
    );

    let in_array = format!("[{input}]");
    assert_eq!(
      fault_of(Checked::new(&in_array, Limits::new())),
      Some((ErrorKind::UnexpectedByte, 1 + bad_at)),
      "array check {input:?}"
    );

    let quoted = format!("\"{input}\"");
    assert_eq!(
      fault_of(Cursor::new(&quoted, Limits::new()).quoted_number()),
      Some((ErrorKind::InvalidNumber, 1 + bad_at)),
      "quoted {input:?}"
    );
  }
}

#[test]
fn negative_zero_sign_preserved_across_exponents_and_rejected_unsigned() {
  let decimal_cases: &[(&str, i32)] = &[
    ("-0", 0),
    ("-0.0", 1),
    ("-0.00", 2),
    ("-0e0", 0),
    ("-0E+0", 0),
    ("-0E-0", 0),
    ("-0.0e5", -4),
    ("-0.00e-3", 5),
    ("-0e+00000000000000000000", 0),
    ("-0.00e+00000000000000000000000000000001", 1),
  ];
  for &(text, expected_scale) in decimal_cases {
    let mut bare = Cursor::new(text, Limits::new());
    let got = bare.digits::<u64>().unwrap();
    assert_eq!(bare.end(), Ok(()));
    assert_eq!(
      got,
      Digits::new(true, 0u64, expected_scale),
      "bare u64 {text}"
    );

    let padded = format!("{text}                ");
    let mut wide = Cursor::new(&padded, Limits::new());
    let wgot = wide.digits::<u64>().unwrap();
    assert_eq!(wide.end(), Ok(()));
    assert_eq!(
      wgot,
      Digits::new(true, 0u64, expected_scale),
      "padded u64 {text}"
    );

    let quoted = format!("\"{text}\"");
    let mut q = Cursor::new(&quoted, Limits::new());
    let qgot = q.quoted_digits::<u128>().unwrap();
    assert_eq!(q.end(), Ok(()));
    assert_eq!(
      qgot,
      Digits::new(true, 0u128, expected_scale),
      "quoted u128 {text}"
    );
  }

  macro_rules! check_signed {
    ($($ty:ty),*) => {$({
      let mut c = Cursor::new("-0", Limits::new());
      assert_eq!(c.int::<$ty>(), Ok(0));
      let mut q = Cursor::new("\"-0\"", Limits::new());
      assert_eq!(q.quoted_int::<$ty>(), Ok(0));
    })*};
  }
  macro_rules! check_unsigned {
    ($($ty:ty),*) => {$({
      let mut c = Cursor::new("-0", Limits::new());
      assert_eq!(fault_of(c.int::<$ty>()), Some((ErrorKind::OutOfRange, 0)));
      assert_eq!(c.at(), 0);
      let mut q = Cursor::new("\"-0\"", Limits::new());
      assert_eq!(fault_of(q.quoted_int::<$ty>()), Some((ErrorKind::OutOfRange, 0)));
      assert_eq!(q.at(), 0);
    })*};
  }
  check_signed!(i8, i16, i32, i64, i128);
  check_unsigned!(u8, u16, u32, u64, u128);
}

#[test]
fn zero_exponent_and_negative_zero_fraction_rejected_as_integers() {
  for text in [
    "1e0", "1E+0", "123E-0", "0e0", "-0e0", "-0.0", "1.0", "0.0", "1E6",
  ] {
    let mut c_i64 = Cursor::new(text, Limits::new());
    assert_eq!(
      fault_of(c_i64.int::<i64>()),
      Some((ErrorKind::NotAnInteger, 0)),
      "i64 {text}"
    );
    assert_eq!(c_i64.at(), 0);

    let mut c_u64 = Cursor::new(text, Limits::new());
    assert_eq!(
      fault_of(c_u64.int::<u64>()),
      Some((ErrorKind::NotAnInteger, 0)),
      "u64 {text}"
    );

    let mut c_i128 = Cursor::new(text, Limits::new());
    assert_eq!(
      fault_of(c_i128.int::<i128>()),
      Some((ErrorKind::NotAnInteger, 0)),
      "i128 {text}"
    );

    let quoted = format!("\"{text}\"");
    let mut c_quoted = Cursor::new(&quoted, Limits::new());
    assert_eq!(
      fault_of(c_quoted.quoted_int::<i64>()),
      Some((ErrorKind::NotAnInteger, 0)),
      "quoted i64 {text}"
    );
    assert_eq!(c_quoted.at(), 0);
  }
}

#[test]
fn long_numbers_swept_across_sixty_four_byte_alignments() {
  let offsets: &[usize] = if cfg!(miri) {
    &[0, 1, 15, 16, 31, 32, 63, 64]
  } else {
    &[
      0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 23, 24, 31, 32, 33, 47, 48, 55,
      62, 63, 64,
    ]
  };
  for &pad in offsets {
    let spaces = " ".repeat(pad);

    let u64_doc = format!("{spaces}18446744073709551615");
    let mut c = Cursor::new(&u64_doc, Limits::new());
    assert_eq!(c.int::<u64>(), Ok(u64::MAX), "pad={pad}");
    assert_eq!(c.end(), Ok(()));

    let i64_doc = format!("[{spaces}-9223372036854775808]");
    let mut c = Cursor::new(&i64_doc, Limits::new());
    assert_eq!(c.enter_array(), Ok(true));
    assert_eq!(c.int::<i64>(), Ok(i64::MIN), "pad={pad}");
    assert_eq!(c.next_element(), Ok(false));
    assert_eq!(c.end(), Ok(()));

    // 24-byte decimal crossing 16- and 64-byte boundaries.
    let dec_text = "123456789012345.67890123";
    assert_eq!(dec_text.len(), 24);
    let dec_doc = format!("[{spaces}{dec_text}]");
    let mut c = Cursor::new(&dec_doc, Limits::new());
    assert_eq!(c.enter_array(), Ok(true));
    assert_eq!(
      c.digits::<u128>(),
      Ok(Digits::new(false, 12_345_678_901_234_567_890_123u128, 8)),
      "dec pad={pad}"
    );
    assert_eq!(c.next_element(), Ok(false));
    assert_eq!(c.end(), Ok(()));

    let q_doc = format!("{spaces}\"{dec_text}\"");
    let mut c = Cursor::new(&q_doc, Limits::new());
    assert_eq!(
      c.quoted_digits::<u128>(),
      Ok(Digits::new(false, 12_345_678_901_234_567_890_123u128, 8)),
      "quoted dec pad={pad}"
    );
    assert_eq!(c.end(), Ok(()));
  }
}

#[test]
fn comma_not_accepted_as_decimal_separator() {
  assert_eq!(
    fault_of(Checked::new("1,5", Limits::new())),
    Some((ErrorKind::TrailingContent, 1))
  );
  let mut cursor = Cursor::new("1,5", Limits::new());
  assert_eq!(cursor.digits::<u64>(), Ok(Digits::new(false, 1, 0)));
  assert_eq!(
    fault_of(cursor.end()),
    Some((ErrorKind::TrailingContent, 1))
  );

  let mut quoted = Cursor::new("\"1,5\"", Limits::new());
  assert_eq!(
    fault_of(quoted.quoted_digits::<u64>()),
    Some((ErrorKind::InvalidNumber, 2))
  );
  assert_eq!(quoted.at(), 0);
}

#[test]
fn trailing_identifier_bytes_after_literals_rejected() {
  let cases: &[(&str, usize)] = &[
    ("truefalse", 4),
    ("true1", 4),
    ("true_", 4),
    ("falsex", 5),
    ("false0", 5),
    ("nulla", 4),
    ("null_", 4),
    ("null1", 4),
  ];
  for &(input, offset) in cases {
    assert_eq!(
      fault_of(Checked::new(input, Limits::new())),
      Some((ErrorKind::TrailingContent, offset)),
      "root {input:?}"
    );
    let in_array = format!("[{input}]");
    assert_eq!(
      fault_of(Checked::new(&in_array, Limits::new())),
      Some((ErrorKind::UnexpectedByte, 1 + offset)),
      "array {input:?}"
    );
    let in_object = format!("{{\"k\":{input}}}");
    assert_eq!(
      fault_of(Checked::new(&in_object, Limits::new())),
      Some((ErrorKind::UnexpectedByte, 5 + offset)),
      "object {input:?}"
    );
  }
}
