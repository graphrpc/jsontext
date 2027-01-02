//! Edge cases for object key identity, duplicate members, nesting depth, and length limits.

use jsontext::{Checked, Cursor, Error, ErrorKind, Key, Limits, Names, Word};

fn fault(error: Error) -> (ErrorKind, usize) {
  (error.kind(), error.offset())
}

#[test]
fn nfc_and_nfd_unicode_keys_remain_distinct() {
  const NFC: &str = "\u{00e9}";
  const NFD: &str = "e\u{0301}";
  assert_ne!(NFC.as_bytes(), NFD.as_bytes());

  static TABLE: Names<2> = Names::new([NFC, NFD]).unwrap();
  const WORD_NFC: Word = Word::new(NFC).unwrap();
  const WORD_NFD: Word = Word::new(NFD).unwrap();

  let inputs = [
    format!("{{\"{NFC}\":1,\"{NFD}\":2}}"),
    r#"{"\u00e9":1,"e\u0301":2}"#.to_owned(),
  ];

  for input in inputs {
    // Direct key + Text::is + Names::index_of.
    let mut cursor = Cursor::new(&input, Limits::new());
    assert_eq!(cursor.enter_object(), Ok(true));
    let k0 = cursor.key().unwrap();
    assert!(k0.is(NFC));
    assert!(!k0.is(NFD));
    assert_eq!(TABLE.index_of(&k0), Some(0));
    assert_eq!(cursor.int::<u32>(), Ok(1));

    assert_eq!(cursor.next_member(), Ok(true));
    let k1 = cursor.key().unwrap();
    assert!(k1.is(NFD));
    assert!(!k1.is(NFC));
    assert_eq!(TABLE.index_of(&k1), Some(1));
    assert_eq!(cursor.int::<u32>(), Ok(2));
    assert_eq!(cursor.next_member(), Ok(false));
    assert_eq!(cursor.end(), Ok(()));

    // key_in agrees for both plain and escaped forms.
    let mut cursor = Cursor::new(&input, Limits::new());
    assert_eq!(cursor.enter_object(), Ok(true));
    assert!(matches!(cursor.key_in(&TABLE), Ok(Key::Known(0))));
    assert_eq!(cursor.int::<u32>(), Ok(1));
    assert_eq!(cursor.next_member(), Ok(true));
    assert!(matches!(cursor.key_in(&TABLE), Ok(Key::Known(1))));
    assert_eq!(cursor.int::<u32>(), Ok(2));
    assert_eq!(cursor.next_member(), Ok(false));
    assert_eq!(cursor.end(), Ok(()));

    // find selects only the NFD member when index 0 is declined.
    let mut cursor = Cursor::new(&input, Limits::new());
    assert_eq!(cursor.enter_object(), Ok(true));
    let mut seen = Vec::new();
    assert_eq!(
      cursor.find(&TABLE, |idx| {
        seen.push(idx);
        idx == 1
      }),
      Ok(Some(1))
    );
    assert_eq!(seen, [0, 1]);
    assert_eq!(cursor.int::<u32>(), Ok(2));
    assert_eq!(cursor.next_member(), Ok(false));
    assert_eq!(cursor.end(), Ok(()));
  }

  // key_is distinguishes plain NFC from plain NFD.
  let plain = format!("{{\"{NFC}\":1,\"{NFD}\":2}}");
  let mut cursor = Cursor::new(&plain, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));
  assert!(!cursor.key_is(&WORD_NFD));
  assert!(cursor.key_is(&WORD_NFC));
  assert_eq!(cursor.int::<u32>(), Ok(1));
  assert_eq!(cursor.next_member(), Ok(true));
  assert!(!cursor.key_is(&WORD_NFC));
  assert!(cursor.key_is(&WORD_NFD));
  assert_eq!(cursor.int::<u32>(), Ok(2));
  assert_eq!(cursor.next_member(), Ok(false));
  assert_eq!(cursor.end(), Ok(()));
}

#[test]
fn duplicate_plain_and_escaped_keys_read_in_input_order() {
  static TABLE: Names<1> = Names::new(["a"]).unwrap();
  let input = r#"{"a":1,"\u0061":2,"a":3}"#;

  let mut cursor = Cursor::new(input, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));
  let mut values = Vec::new();
  loop {
    let key = cursor.key().unwrap();
    assert!(key.is("a"));
    assert_eq!(TABLE.index_of(&key), Some(0));
    values.push(cursor.int::<u32>().unwrap());
    if !cursor.next_member().unwrap() {
      break;
    }
  }
  assert_eq!(cursor.end(), Ok(()));
  assert_eq!(values, [1, 2, 3]);

  // find visits each duplicate occurrence in order when earlier occurrences are declined.
  let mut cursor = Cursor::new(input, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));
  let mut visits = 0usize;
  assert_eq!(
    cursor.find(&TABLE, |idx| {
      assert_eq!(idx, 0);
      visits += 1;
      visits == 2
    }),
    Ok(Some(0))
  );
  assert_eq!(cursor.int::<u32>(), Ok(2));
  assert_eq!(cursor.next_member(), Ok(true));
  assert_eq!(cursor.find(&TABLE, |_| true), Ok(Some(0)));
  assert_eq!(cursor.int::<u32>(), Ok(3));
  assert_eq!(cursor.next_member(), Ok(false));
  assert_eq!(cursor.end(), Ok(()));
}

#[test]
fn sibling_containers_at_depth_limit_and_recovery_after_too_deep() {
  let siblings = if cfg!(miri) { 32usize } else { 512usize };
  for depth in [2u32, 8, 64] {
    let inner_depth = (depth - 1) as usize;
    let element = format!("{}0{}", "[".repeat(inner_depth), "]".repeat(inner_depth));
    let mut doc = String::from("[");
    for idx in 0..siblings {
      if idx > 0 {
        doc.push(',');
      }
      doc.push_str(&element);
    }
    doc.push(']');

    let limits = Limits::new().with_depth(depth);
    assert!(Checked::new(&doc, limits).is_ok(), "depth={depth}");

    let mut cursor = Cursor::new(&doc, limits);
    assert_eq!(cursor.enter_array(), Ok(true));
    for idx in 0..siblings {
      cursor.pass().unwrap();
      assert_eq!(cursor.next_element(), Ok(idx + 1 < siblings));
    }
    assert_eq!(cursor.depth(), 0);
    assert_eq!(cursor.end(), Ok(()));
  }

  // After TooDeep on an inner element, cursor position and depth stay unchanged so the caller
  // can still inspect state or recover at the enclosing level.
  let doc = "[[[]],1]";
  let limits = Limits::new().with_depth(2);
  let mut cursor = Cursor::new(doc, limits);
  assert_eq!(cursor.enter_array(), Ok(true));
  assert_eq!((cursor.at(), cursor.depth()), (1, 1));
  assert_eq!(cursor.check().map_err(fault), Err((ErrorKind::TooDeep, 2)));
  assert_eq!((cursor.at(), cursor.depth()), (1, 1));
  assert_eq!(cursor.pass().map_err(fault), Err((ErrorKind::TooDeep, 2)));
  assert_eq!((cursor.at(), cursor.depth()), (1, 1));

  // Entering the inner array succeeds at depth 2, and entering its child fails at depth 2 -> 3
  // without altering (at, depth).
  assert_eq!(cursor.enter_array(), Ok(true));
  assert_eq!((cursor.at(), cursor.depth()), (2, 2));
  assert_eq!(
    cursor.enter_array().map_err(fault),
    Err((ErrorKind::TooDeep, 2))
  );
  assert_eq!((cursor.at(), cursor.depth()), (2, 2));
}

#[test]
fn text_and_number_length_limits_exact_boundaries_and_pass_exemption() {
  // Text limits count raw bytes between quotes: exact limit passes, limit + 1 fails at opening '"'.
  let text_limits = Limits::new().with_text(6);
  let mut ok_plain = Cursor::new(r#""123456""#, text_limits);
  assert_eq!(ok_plain.text().unwrap().raw(), "123456");
  let mut bad_plain = Cursor::new(r#""1234567""#, text_limits);
  assert_eq!(
    bad_plain.text().map_err(fault),
    Err((ErrorKind::TextTooLong, 0))
  );
  assert_eq!(bad_plain.at(), 0);

  // Escaped string of 6 raw bytes (`\u0061`) fits limit 6; 7 raw bytes (`\u0061x`) exceeds it.
  let mut ok_esc = Cursor::new(r#""\u0061""#, text_limits);
  assert!(ok_esc.text().unwrap().is("a"));
  let mut bad_esc = Cursor::new(r#""\u0061x""#, text_limits);
  assert_eq!(
    bad_esc.text().map_err(fault),
    Err((ErrorKind::TextTooLong, 0))
  );
  assert_eq!(
    Checked::new(r#""\u0061x""#, text_limits).map_err(fault),
    Err((ErrorKind::TextTooLong, 0))
  );

  // Key length boundary.
  let mut ok_key = Cursor::new(r#"{"123456":0}"#, text_limits);
  assert_eq!(ok_key.enter_object(), Ok(true));
  assert_eq!(ok_key.key().unwrap().raw(), "123456");
  let mut bad_key = Cursor::new(r#"{"1234567":0}"#, text_limits);
  assert_eq!(bad_key.enter_object(), Ok(true));
  assert_eq!(
    bad_key.key().map_err(fault),
    Err((ErrorKind::TextTooLong, 1))
  );
  assert_eq!((bad_key.at(), bad_key.depth()), (1, 1));

  // Number limits count characters excluding quotes across bare, quoted, int, digits, and check.
  let num_limits = Limits::new().with_number(4);
  assert_eq!(Cursor::new("1234", num_limits).number(), Ok("1234"));
  assert_eq!(Cursor::new("1234", num_limits).int::<u32>(), Ok(1234));
  assert_eq!(
    Cursor::new("12.4", num_limits)
      .digits::<u64>()
      .unwrap()
      .digits(),
    124
  );
  assert_eq!(
    Cursor::new("\"1234\"", num_limits).quoted_number(),
    Ok("1234")
  );
  assert_eq!(
    Cursor::new("\"1234\"", num_limits).quoted_int::<u32>(),
    Ok(1234)
  );
  assert_eq!(
    Cursor::new("\"12.4\"", num_limits)
      .quoted_digits::<u64>()
      .unwrap()
      .digits(),
    124
  );
  assert!(Checked::new("1234", num_limits).is_ok());

  for (input, bare_err, quoted_err) in [("12345", true, false), ("\"12345\"", false, true)] {
    if bare_err {
      assert_eq!(
        Cursor::new(input, num_limits).number().map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
      assert_eq!(
        Cursor::new(input, num_limits).int::<u32>().map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
      assert_eq!(
        Cursor::new(input, num_limits)
          .digits::<u64>()
          .map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
      assert_eq!(
        Checked::new(input, num_limits).map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
    }
    if quoted_err {
      assert_eq!(
        Cursor::new(input, num_limits)
          .quoted_number()
          .map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
      assert_eq!(
        Cursor::new(input, num_limits)
          .quoted_int::<u32>()
          .map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
      assert_eq!(
        Cursor::new(input, num_limits)
          .quoted_digits::<u64>()
          .map_err(fault),
        Err((ErrorKind::NumberTooLong, 0))
      );
    }
  }

  // `pass` is exempt from text and number length limits.
  let tight = Limits::new().with_text(2).with_number(2);
  let long_doc = r#"{"long_key_exceeding_limit":"long_string_value","num":1234567890}"#;
  let mut cursor = Cursor::new(long_doc, tight);
  assert_eq!(cursor.pass(), Ok(()));
  assert_eq!(cursor.end(), Ok(()));
}
