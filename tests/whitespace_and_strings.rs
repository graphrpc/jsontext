//! Edge cases for RFC 8259 whitespace, framing, strings, escapes, surrogates, and UTF-8.

use core::mem::MaybeUninit;

use jsontext::{Checked, Cursor, Error, ErrorKind, Limits, Piece, Room};

fn fault(error: Error) -> (ErrorKind, usize) {
  (error.kind(), error.offset())
}

#[test]
fn whitespace_runs_across_block_alignments_stop_at_token() {
  let blanks = [' ', '\t', '\n', '\r'];
  for &blank in &blanks {
    let run_lengths: &[usize] = if cfg!(miri) {
      &[0, 1, 15, 16, 32, 63, 64, 65]
    } else {
      &[0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 65, 96, 127, 128]
    };
    for &leading in run_lengths {
      for trailing in [0usize, 1, 16, 64] {
        let mut input = String::with_capacity(leading + trailing + 4);
        for _ in 0..leading {
          input.push(blank);
        }
        input.push_str("42");
        for _ in 0..trailing {
          input.push(blank);
        }
        let mut cursor = Cursor::new(&input, Limits::new());
        assert_eq!(cursor.at(), leading, "blank={blank:?} leading={leading}");
        assert_eq!(cursor.int::<u32>(), Ok(42));
        assert_eq!(cursor.at(), input.len());
        assert_eq!(cursor.end(), Ok(()));
      }
    }
  }

  // Tightly bounded whitespace-only runs across every alignment stop cleanly at slice end.
  for length in [0usize, 1, 15, 16, 31, 32, 63, 64, 65, 128] {
    let input = " \t\n\r".repeat(length / 4) + &" ".repeat(length % 4);
    let mut cursor = Cursor::new(&input, Limits::new());
    assert_eq!(cursor.at(), input.len());
    assert_eq!(
      cursor.check().map_err(fault),
      Err((ErrorKind::UnexpectedEnd, input.len()))
    );
  }
}

#[test]
fn non_rfc_whitespace_and_controls_outside_strings_rejected() {
  let bad_outside: &[(&str, usize)] = &[
    ("\x00{}", 0),
    ("\x0b{}", 0),
    ("\x0c{}", 0),
    ("\x1e{}", 0),
    ("\u{00a0}{}", 0),
    ("\u{2028}{}", 0),
    ("\u{2029}{}", 0),
    ("\u{2060}{}", 0),
    ("[\x0b1]", 1),
    ("[\x0c1]", 1),
    ("[\x1e1]", 1),
    ("[\u{00a0}1]", 1),
    ("[\u{2028}1]", 1),
    ("[\u{2029}1]", 1),
    ("[\u{feff}1]", 1),
    ("{\"a\"\x0b:1}", 4),
    ("{\"a\":\x0c1}", 5),
    ("{\"a\":1\u{feff}}", 6),
  ];
  for &(input, offset) in bad_outside {
    assert_eq!(
      Checked::new(input, Limits::new()).map_err(fault),
      Err((ErrorKind::UnexpectedByte, offset)),
      "{input:?}"
    );
  }

  for &(input, offset) in &[
    ("1\x0b", 1),
    ("1\x1e", 1),
    ("1\u{00a0}", 1),
    ("1\u{feff}", 1),
  ] {
    assert_eq!(
      Checked::new(input, Limits::new()).map_err(fault),
      Err((ErrorKind::TrailingContent, offset)),
      "{input:?}"
    );
  }
}

#[test]
fn comments_outside_strings_rejected_everywhere() {
  let rejected: &[(&str, ErrorKind, usize)] = &[
    ("// line\n1", ErrorKind::UnexpectedByte, 0),
    ("/* block */1", ErrorKind::UnexpectedByte, 0),
    ("# hash\n1", ErrorKind::UnexpectedByte, 0),
    ("[// line\n1]", ErrorKind::UnexpectedByte, 1),
    ("[/* block */1]", ErrorKind::UnexpectedByte, 1),
    ("[1 /* block */]", ErrorKind::UnexpectedByte, 3),
    ("{\"a\":/* block */1}", ErrorKind::UnexpectedByte, 5),
    ("{\"a\":1 // line\n}", ErrorKind::UnexpectedByte, 7),
    ("{\"a\":1}#hash", ErrorKind::TrailingContent, 7),
    ("1// trailing", ErrorKind::TrailingContent, 1),
    ("1/* trailing */", ErrorKind::TrailingContent, 1),
  ];
  for &(input, kind, offset) in rejected {
    assert_eq!(
      Checked::new(input, Limits::new()).map_err(fault),
      Err((kind, offset)),
      "{input:?}"
    );
  }

  let inside = r##"{"line":"// not a comment","block":"/* still text */","hash":"# ok"}"##;
  assert!(Checked::new(inside, Limits::new()).is_ok());
}

#[test]
fn non_utf8_encodings_and_boms_rejected() {
  // UTF-16BE with BOM, UTF-16LE with BOM, UTF-32LE with BOM, UTF-32BE with BOM.
  let invalid_utf8: &[&[u8]] = &[
    b"\xfe\xff\x00{\x00}",
    b"\xff\xfe{\x00}\x00",
    b"\xff\xfe\x00\x00{\x00\x00\x00}\x00\x00\x00",
    b"\x00\x00\xfe\xff\x00\x00\x00{\x00\x00\x00}",
  ];
  for &bytes in invalid_utf8 {
    let err = Cursor::from_utf8(bytes, Limits::new()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidUtf8, "{bytes:?}");
  }

  // BOM-less UTF-16LE/BE and UTF-32LE/BE ASCII documents embed NUL octets outside strings.
  let embedded_nul: &[(&[u8], usize)] = &[
    (b"{\x00}\x00", 1),
    (b"\x00{\x00}", 0),
    (b"{\x00\x00\x00}\x00\x00\x00", 1),
    (b"\x00\x00\x00{\x00\x00\x00}", 0),
  ];
  for &(bytes, offset) in embedded_nul {
    let mut cursor = Cursor::from_utf8(bytes, Limits::new()).unwrap();
    assert_eq!(
      cursor.check().map_err(fault),
      Err((ErrorKind::UnexpectedByte, offset)),
      "{bytes:?}"
    );
  }
}

#[test]
fn escaped_nul_preserved_in_object_keys_and_strings() {
  let input = r#"{"a\u0000b":"x\u0000y","\u0000":"z\u0000"}"#;
  let mut cursor = Cursor::new(input, Limits::new());
  assert_eq!(cursor.enter_object(), Ok(true));

  let key1 = cursor.key().unwrap();
  assert!(key1.is("a\0b"));
  assert!(!key1.is("a"));
  assert!(!key1.is("a\0"));
  assert_eq!(
    key1.pieces().collect::<Vec<_>>(),
    [Piece::Run("a"), Piece::Char('\0'), Piece::Run("b")]
  );
  let mut buf = [MaybeUninit::uninit(); 16];
  let (decoded_key, rest) = key1.unescape(Room::uninit(&mut buf)).unwrap();
  assert_eq!(decoded_key.as_bytes(), b"a\0b");

  let val1 = cursor.text().unwrap();
  assert!(val1.is("x\0y"));
  let (decoded_val, _) = val1.unescape(rest).unwrap();
  assert_eq!(decoded_val.as_bytes(), b"x\0y");

  assert_eq!(cursor.next_member(), Ok(true));
  let key2 = cursor.key().unwrap();
  assert!(key2.is("\0"));
  assert!(!key2.is(""));
  let val2 = cursor.text().unwrap();
  assert!(val2.is("z\0"));
  assert_eq!(cursor.next_member(), Ok(false));
  assert_eq!(cursor.end(), Ok(()));
}

#[test]
fn consecutive_and_mixed_case_surrogate_pairs_decode_exact_utf8() {
  let input = r#""pre\uD800\uDC00\uDBFF\uDFFF\ud83d\ude00\uD834\uDd1Epost""#;
  let expected = "pre\u{10000}\u{10ffff}\u{1f600}\u{1d11e}post";

  let mut cursor = Cursor::new(input, Limits::new());
  let text = cursor.text().unwrap();
  assert_eq!(cursor.end(), Ok(()));
  assert!(text.is(expected));

  let mut from_pieces = String::new();
  for piece in text.pieces() {
    match piece {
      Piece::Run(run) => from_pieces.push_str(run),
      Piece::Char(ch) => from_pieces.push(ch),
    }
  }
  assert_eq!(from_pieces, expected);

  let mut room = vec![MaybeUninit::uninit(); expected.len()];
  let (unescaped, spare) = text.unescape(Room::uninit(&mut room)).unwrap();
  assert_eq!(&*unescaped, expected);
  assert!(spare.is_empty());

  let mut cursor_with = Cursor::new(input, Limits::new());
  let mut emitted = String::new();
  cursor_with
    .text_with(|piece| match piece {
      Piece::Run(run) => emitted.push_str(run),
      Piece::Char(ch) => emitted.push(ch),
    })
    .unwrap();
  assert_eq!(emitted, expected);
}

#[test]
fn raw_and_escaped_special_scalars_preserved_verbatim() {
  let raw_expected = "\u{7f}\u{2028}\u{2029}\u{feff}\u{fffd}\u{fdd0}\u{fdef}\u{fffe}\u{ffff}\u{10fffe}\u{10ffff}///*#*/";
  let raw_input = format!("\"{raw_expected}\"");
  let mut cursor = Cursor::new(&raw_input, Limits::new());
  let text = cursor.text().unwrap();
  assert_eq!(cursor.end(), Ok(()));
  assert_eq!(text.plain(), Some(raw_expected));
  assert!(text.is(raw_expected));
  let mut room = vec![MaybeUninit::uninit(); raw_expected.len()];
  let (decoded, spare) = text.unescape(Room::uninit(&mut room)).unwrap();
  assert_eq!(&*decoded, raw_expected);
  assert!(spare.is_empty());

  let escaped_input =
    r#""\u007f\u2028\u2029\ufeff\ufffd\ufdd0\ufdef\ufffe\uffff\udbff\udffe\udbff\udfff""#;
  let escaped_expected =
    "\u{7f}\u{2028}\u{2029}\u{feff}\u{fffd}\u{fdd0}\u{fdef}\u{fffe}\u{ffff}\u{10fffe}\u{10ffff}";
  let mut cursor = Cursor::new(escaped_input, Limits::new());
  let text = cursor.text().unwrap();
  assert_eq!(cursor.end(), Ok(()));
  assert!(text.is(escaped_expected));
  let mut room = vec![MaybeUninit::uninit(); escaped_expected.len()];
  let (decoded, spare) = text.unescape(Room::uninit(&mut room)).unwrap();
  assert_eq!(&*decoded, escaped_expected);
  assert!(spare.is_empty());
}

#[test]
fn unescaped_control_bytes_rejected_at_earliest_offset_across_blocks() {
  let alignments: &[usize] = if cfg!(miri) {
    &[0, 1, 15, 16, 63, 64, 65]
  } else {
    &[0, 1, 7, 8, 15, 16, 31, 32, 62, 63, 64, 65, 70]
  };
  let controls: &[u8] = if cfg!(miri) {
    &[0x00, 0x09, 0x0a, 0x0d, 0x1f]
  } else {
    &[
      0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
      0x0f, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d,
      0x1e, 0x1f,
    ]
  };

  for &prefix_len in alignments {
    let prefix = "a".repeat(prefix_len);
    for &ctrl in controls {
      let mut value_input = format!("\"{prefix}");
      value_input.push(char::from(ctrl));
      value_input.push_str("tail\"");
      let expected = Err((ErrorKind::ControlCharacter, 1 + prefix_len));
      assert_eq!(
        Cursor::new(&value_input, Limits::new())
          .text()
          .map_err(fault),
        expected,
        "prefix_len={prefix_len} ctrl={ctrl:#04x}"
      );
      assert_eq!(
        Checked::new(&value_input, Limits::new()).map_err(fault),
        expected,
        "check prefix_len={prefix_len} ctrl={ctrl:#04x}"
      );

      let key_input = format!("{{{value_input}:0}}");
      let mut cursor = Cursor::new(&key_input, Limits::new());
      assert_eq!(cursor.enter_object(), Ok(true));
      assert_eq!(
        cursor.key().map_err(fault),
        Err((ErrorKind::ControlCharacter, 2 + prefix_len)),
        "key prefix_len={prefix_len} ctrl={ctrl:#04x}"
      );
    }
  }

  // When two control bytes appear across a 64-byte boundary, report the earliest one.
  for first_pos in [0usize, 15, 31, 62, 63, 64] {
    let input = format!(
      "\"{}\x09{}\x0a{}\"",
      "x".repeat(first_pos),
      "y".repeat(70),
      "z".repeat(10)
    );
    assert_eq!(
      Cursor::new(&input, Limits::new()).text().map_err(fault),
      Err((ErrorKind::ControlCharacter, 1 + first_pos)),
      "first_pos={first_pos}"
    );
  }
}

#[test]
fn overlong_utf8_sequences_rejected_at_exact_offset() {
  let cases: &[&[u8]] = &[
    b"\xc0\x80",             // 2-byte overlong NUL
    b"\xc0\xaf",             // 2-byte overlong '/'
    b"\xc1\xbf",             // 2-byte overlong 0x7F
    b"\xe0\x80\xaf",         // 3-byte overlong '/'
    b"\xe0\x9f\xbf",         // 3-byte overlong U+07FF
    b"\xf0\x80\x80\xaf",     // 4-byte overlong '/'
    b"\xf0\x8f\xbf\xbf",     // 4-byte overlong U+FFFF
    b"\xf8\x88\x80\x80\x80", // legacy 5-byte sequence
    b"\xfc\x80\x80\x80\x80\x80",
  ];
  for &seq in cases {
    for prefix_len in [0usize, 15, 64] {
      let mut bytes = Vec::with_capacity(prefix_len + seq.len() + 4);
      bytes.push(b'"');
      bytes.extend(core::iter::repeat_n(b'a', prefix_len));
      bytes.extend_from_slice(seq);
      bytes.push(b'"');
      assert_eq!(
        Cursor::from_utf8(&bytes, Limits::new())
          .map(drop)
          .map_err(fault),
        Err((ErrorKind::InvalidUtf8, 1 + prefix_len)),
        "seq={seq:?} prefix_len={prefix_len}"
      );
    }
  }
}

#[test]
fn raw_utf8_surrogates_and_above_max_scalar_rejected_with_valid_neighbors() {
  let rejected: &[&[u8]] = &[
    b"\xed\xa0\x80",     // U+D800 (first surrogate)
    b"\xed\xad\xbf",     // U+DB7F
    b"\xed\xb0\x80",     // U+DC00
    b"\xed\xbf\xbf",     // U+DFFF (last surrogate)
    b"\xf4\x90\x80\x80", // U+110000 (first code point past U+10FFFF)
    b"\xf4\xbf\xbf\xbf", // U+13FFFF
    b"\xf5\x80\x80\x80", // invalid lead byte 0xF5
  ];
  for &seq in rejected {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"{\"k\":\"");
    bytes.extend_from_slice(seq);
    bytes.extend_from_slice(b"\"}");
    assert_eq!(
      Cursor::from_utf8(&bytes, Limits::new())
        .map(drop)
        .map_err(fault),
      Err((ErrorKind::InvalidUtf8, 6)),
      "seq={seq:?}"
    );
  }

  let valid_neighbors: &[(&[u8], char)] = &[
    (b"\xed\x9f\xbf", '\u{d7ff}'),
    (b"\xee\x80\x80", '\u{e000}'),
    (b"\xf4\x8f\xbf\xbf", '\u{10ffff}'),
  ];
  for &(seq, expected_char) in valid_neighbors {
    let mut bytes = Vec::new();
    bytes.push(b'"');
    bytes.extend_from_slice(seq);
    bytes.push(b'"');
    let mut cursor = Cursor::from_utf8(&bytes, Limits::new()).unwrap();
    let text = cursor.text().unwrap();
    assert_eq!(cursor.end(), Ok(()));
    let expected = expected_char.to_string();
    assert!(text.is(&expected), "char={expected_char:?}");
  }
}

#[test]
fn truncated_utf8_sequences_rejected_across_block_boundaries() {
  let truncated: &[&[u8]] = &[
    b"\xc2",         // 2-byte lead without continuation
    b"\xe2",         // 3-byte lead alone
    b"\xe2\x82",     // 3-byte missing 3rd byte
    b"\xf0",         // 4-byte lead alone
    b"\xf0\x9f",     // 4-byte missing 2 bytes
    b"\xf0\x9f\x98", // 4-byte missing last byte
    b"\xe9",         // lone Latin-1 byte
  ];
  let offsets: &[usize] = &[0, 14, 15, 16, 30, 31, 32, 62, 63, 64];
  for &seq in truncated {
    for &prefix_len in offsets {
      // Truncated right before closing quote.
      let mut quoted = Vec::with_capacity(prefix_len + seq.len() + 2);
      quoted.push(b'"');
      quoted.extend(core::iter::repeat_n(b'x', prefix_len));
      quoted.extend_from_slice(seq);
      quoted.push(b'"');
      assert_eq!(
        Cursor::from_utf8(&quoted, Limits::new())
          .map(drop)
          .map_err(fault),
        Err((ErrorKind::InvalidUtf8, 1 + prefix_len)),
        "quoted seq={seq:?} prefix_len={prefix_len}"
      );

      // Truncated right at EOF without closing quote.
      let mut at_eof = Vec::with_capacity(prefix_len + seq.len() + 1);
      at_eof.push(b'"');
      at_eof.extend(core::iter::repeat_n(b'x', prefix_len));
      at_eof.extend_from_slice(seq);
      assert_eq!(
        Cursor::from_utf8(&at_eof, Limits::new())
          .map(drop)
          .map_err(fault),
        Err((ErrorKind::InvalidUtf8, 1 + prefix_len)),
        "eof seq={seq:?} prefix_len={prefix_len}"
      );
    }
  }
}
