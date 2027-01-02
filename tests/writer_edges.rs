//! Edge cases for JSON writing, escaping boundaries, integer formatting, and debug checks.

use core::mem::MaybeUninit;

use jsontext::{Checked, Cursor, Digits, Full, Limits, Room, Writer};

fn roundtrip_text(input: &str) {
  let mut write_buf = vec![MaybeUninit::uninit(); Writer::max_text_len(input.len())];
  let mut writer = Writer::new(Room::uninit(&mut write_buf));
  writer.text(input).unwrap();
  let json = writer.finish();

  let mut cursor = Cursor::new(json, Limits::new());
  let parsed = cursor.text().unwrap();
  assert_eq!(cursor.end(), Ok(()));
  assert!(parsed.is(input), "mismatch for {input:?} -> {json:?}");

  let mut decode_buf = vec![MaybeUninit::uninit(); input.len()];
  let (decoded, spare) = parsed.unescape(Room::uninit(&mut decode_buf)).unwrap();
  assert_eq!(decoded, input);
  assert!(spare.is_empty());
}

#[test]
fn unicode_scalar_boundaries_roundtrip_through_writer_and_cursor() {
  // Every ASCII and Latin-1 code point.
  for code in 0u32..=0xff {
    let ch = char::from_u32(code).unwrap();
    roundtrip_text(&ch.to_string());
  }

  // Critical UTF-8, BMP, surrogate-neighbor, noncharacter, and astral plane boundaries.
  let boundaries: &[u32] = &[
    0x07ff, 0x0800, 0x2028, 0x2029, 0xd7fe, 0xd7ff, 0xe000, 0xe001, 0xfdd0, 0xfdef, 0xfeff, 0xfffd,
    0xfffe, 0xffff, 0x1_0000, 0x1_0001, 0x1_d11e, 0x1_f600, 0x2_0000, 0x3_0000, 0xe_0001, 0xf_ffff,
    0x10_0000, 0x10_fffe, 0x10_ffff,
  ];
  for &code in boundaries {
    let ch = char::from_u32(code).unwrap();
    roundtrip_text(&format!("a{ch}b"));
  }

  // Representative sweep across all 17 Unicode planes.
  let step = if cfg!(miri) { 0x1_0000u32 } else { 0x1000u32 };
  let mut code = 0u32;
  while code <= 0x10_ffff {
    if let Some(ch) = char::from_u32(code) {
      roundtrip_text(&ch.to_string());
    }
    code = code.saturating_add(step);
  }
}

#[test]
fn long_strings_with_late_escapes_at_exact_capacity_and_rollback() {
  let prefixes: &[usize] = if cfg!(miri) {
    &[255, 256]
  } else {
    &[255, 256, 511, 512, 1024, 4096]
  };
  let tails: &[(&str, &str)] = &[
    ("\"", "\\\""),
    ("\\", "\\\\"),
    ("\n", "\\n"),
    ("\0", "\\u0000"),
    ("\u{1f}", "\\u001f"),
    ("é", "é"),
    ("😀", "😀"),
  ];

  for &prefix_len in prefixes {
    let prefix = "a".repeat(prefix_len);
    for &(tail, escaped_tail) in tails {
      let input = format!("{prefix}{tail}");
      let expected = format!("[\"{prefix}{escaped_tail}\"]");
      let needed_for_text = 1 + prefix.len() + escaped_tail.len() + 1;

      // Exact capacity for `[` + text + `]` succeeds and round-trips through Cursor.
      let mut exact = vec![MaybeUninit::uninit(); expected.len()];
      let mut writer = Writer::new(Room::uninit(&mut exact));
      writer.raw("[").unwrap();
      writer.text(&input).unwrap();
      writer.raw("]").unwrap();
      let rendered = writer.finish();
      assert_eq!(rendered, expected.as_str());

      let mut cursor = Cursor::new(rendered, Limits::new());
      assert_eq!(cursor.enter_array(), Ok(true));
      assert!(cursor.text().unwrap().is(&input));
      assert_eq!(cursor.next_element(), Ok(false));
      assert_eq!(cursor.end(), Ok(()));

      // Capacity short by 1 byte returns Full and preserves the `[` prefix cleanly.
      let mut short = vec![MaybeUninit::uninit(); 1 + needed_for_text - 1];
      let mut writer = Writer::new(Room::uninit(&mut short));
      writer.raw("[").unwrap();
      assert_eq!(writer.text(&input), Err(Full));
      assert_eq!(writer.len(), 1);
      writer.null().unwrap();
      writer.raw("]").unwrap();
      assert_eq!(writer.finish(), "[null]");
    }
  }
}

#[test]
fn integer_writer_powers_of_two_and_ten_boundaries() {
  macro_rules! check_unsigned {
    ($ty:ty, $bits:expr) => {{
      let one: $ty = 1;
      let mut values: Vec<$ty> = vec![0, 1, <$ty>::MAX];
      for shift in 1u32..$bits {
        let p = one << shift;
        values.push(p - 1);
        values.push(p);
        if let Some(plus) = p.checked_add(1) {
          values.push(plus);
        }
      }
      let mut pow10: $ty = 1;
      while let Some(next) = pow10.checked_mul(10) {
        pow10 = next;
        values.push(pow10 - 1);
        values.push(pow10);
        if let Some(plus) = pow10.checked_add(1) {
          values.push(plus);
        }
      }
      for value in values {
        let expected = value.to_string();
        let mut buf = [MaybeUninit::uninit(); 64];
        let mut writer = Writer::new(Room::uninit(&mut buf));
        writer.int(value).unwrap();
        let out = writer.finish();
        assert_eq!(out, expected.as_str());
        assert_eq!(Cursor::new(out, Limits::new()).int::<$ty>(), Ok(value));

        let mut qbuf = [MaybeUninit::uninit(); 64];
        let mut qwriter = Writer::new(Room::uninit(&mut qbuf));
        qwriter.quoted_int(value).unwrap();
        let qout = qwriter.finish();
        let qexpected = format!("\"{expected}\"");
        assert_eq!(qout, qexpected.as_str());
        assert_eq!(
          Cursor::new(qout, Limits::new()).quoted_int::<$ty>(),
          Ok(value)
        );
      }
    }};
  }

  macro_rules! check_signed {
    ($ty:ty, $bits:expr) => {{
      let one: $ty = 1;
      let mut values: Vec<$ty> = vec![0, 1, -1, <$ty>::MIN, <$ty>::MAX];
      for shift in 1u32..($bits - 1) {
        let p = one << shift;
        values.extend([p - 1, p, -p, -p + 1]);
        if let Some(plus) = p.checked_add(1) {
          values.push(plus);
        }
        if let Some(minus) = (-p).checked_sub(1) {
          values.push(minus);
        }
      }
      let mut pow10: $ty = 1;
      while let Some(next) = pow10.checked_mul(10) {
        pow10 = next;
        values.push(pow10 - 1);
        values.push(pow10);
        values.push(-pow10 + 1);
        values.push(-pow10);
      }
      for value in values {
        let expected = value.to_string();
        let mut buf = [MaybeUninit::uninit(); 64];
        let mut writer = Writer::new(Room::uninit(&mut buf));
        writer.int(value).unwrap();
        let out = writer.finish();
        assert_eq!(out, expected.as_str());
        assert_eq!(Cursor::new(out, Limits::new()).int::<$ty>(), Ok(value));

        let mut qbuf = [MaybeUninit::uninit(); 64];
        let mut qwriter = Writer::new(Room::uninit(&mut qbuf));
        qwriter.quoted_int(value).unwrap();
        let qout = qwriter.finish();
        let qexpected = format!("\"{expected}\"");
        assert_eq!(qout, qexpected.as_str());
        assert_eq!(
          Cursor::new(qout, Limits::new()).quoted_int::<$ty>(),
          Ok(value)
        );
      }
    }};
  }

  check_unsigned!(u8, 8);
  check_unsigned!(u16, 16);
  check_unsigned!(u32, 32);
  check_unsigned!(u64, 64);
  check_unsigned!(u128, 128);
  check_signed!(i8, 8);
  check_signed!(i16, 16);
  check_signed!(i32, 32);
  check_signed!(i64, 64);
  check_signed!(i128, 128);
}

#[test]
fn compact_containers_duplicate_keys_and_scalar_roots_roundtrip() {
  // Scalar roots.
  type WriteRoot = fn(&mut Writer<'_>) -> Result<(), Full>;
  let roots: &[(&str, WriteRoot)] = &[
    ("null", |w| w.null()),
    ("true", |w| w.bool(true)),
    ("false", |w| w.bool(false)),
    ("-42", |w| w.int(-42i32)),
    ("1.25", |w| w.digits(Digits::new(false, 125u64, 2))),
    ("\"root\"", |w| w.text("root")),
    ("[]", |w| w.raw("[]")),
    ("{}", |w| w.raw("{}")),
  ];
  for &(expected, write) in roots {
    let mut buf = [MaybeUninit::uninit(); 32];
    let mut writer = Writer::new(Room::uninit(&mut buf));
    write(&mut writer).unwrap();
    let out = writer.finish();
    assert_eq!(out, expected);
    assert_eq!(Checked::new(out, Limits::new()).unwrap().as_str(), expected);
  }

  // Nested container with empty children and duplicate keys round-trips through Cursor.
  let mut buf = [MaybeUninit::uninit(); 128];
  let mut writer = Writer::new(Room::uninit(&mut buf));
  writer.raw("{").unwrap();
  writer.text("k").unwrap();
  writer.raw(":").unwrap();
  writer.int(1u8).unwrap();
  writer.raw(",").unwrap();
  writer.text("k").unwrap();
  writer.raw(":[").unwrap();
  writer.raw("{}").unwrap();
  writer.raw(",[]]").unwrap();
  writer.raw("}").unwrap();
  let json = writer.finish();
  assert_eq!(json, r#"{"k":1,"k":[{},[]]}"#);

  let mut cursor = Cursor::new(json, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));
  assert!(cursor.key().unwrap().is("k"));
  assert_eq!(cursor.int::<u8>(), Ok(1));
  assert_eq!(cursor.next_member(), Ok(true));
  assert!(cursor.key().unwrap().is("k"));
  assert_eq!(cursor.enter_array(), Ok(true));
  assert_eq!(cursor.enter_object(), Ok(false));
  assert_eq!(cursor.next_element(), Ok(true));
  assert_eq!(cursor.enter_array(), Ok(false));
  assert_eq!(cursor.next_element(), Ok(false));
  assert_eq!(cursor.next_member(), Ok(false));
  assert_eq!(cursor.end(), Ok(()));
}

#[cfg(debug_assertions)]
#[test]
fn debug_writer_rejects_missing_value_second_root_and_unmatched_close() {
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

  // Closing an object immediately after emitting a key with no colon or value.
  must_panic(|w| {
    w.raw("{").unwrap();
    w.text("k").unwrap();
    w.raw("}").unwrap();
  });

  // Closing an object after a key and colon with no value.
  must_panic(|w| {
    w.raw("{\"k\":").unwrap();
    w.raw("}").unwrap();
  });

  // Consecutive keys without a colon and value between them.
  must_panic(|w| {
    w.raw("{").unwrap();
    w.text("a").unwrap();
    w.text("b").unwrap();
  });

  // Second root value after a complete root value.
  must_panic(|w| {
    w.int(1u8).unwrap();
    w.int(2u8).unwrap();
  });
  must_panic(|w| {
    w.raw("{}").unwrap();
    w.raw("{}").unwrap();
  });

  // Unmatched closing delimiters at root.
  must_panic(|w| {
    w.raw("]").unwrap();
  });
  must_panic(|w| {
    w.raw("}").unwrap();
  });

  // Empty writer finish without any root value.
  assert!(
    std::panic::catch_unwind(|| {
      let mut bytes = [MaybeUninit::uninit(); 16];
      let writer = Writer::new(Room::uninit(&mut bytes));
      let _ = writer.finish();
    })
    .is_err()
  );
}
