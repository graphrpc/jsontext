use core::mem::MaybeUninit;

use std::vec;

use crate::{Cursor, ErrorKind, Limits, Piece, Room, Text};

fn compare_text_with(source: &str, limits: Limits) {
  crate::mask_tests::text_with::compare(&Cursor::new(source, limits));
}

#[test]
fn unescape_fits_at_the_decoded_length() {
  let source = r#""a\"\\\/\b\f\n\r\t\u0000\u00e9\ud83d\ude00Z""#;
  let expected = "a\"\\/\u{8}\u{c}\n\r\t\0é😀Z";
  compare_text_with(source, Limits::new());
  let text = Cursor::new(source, Limits::new()).text().unwrap();
  assert!(text.raw().len() >= expected.len());

  for capacity in 0..=text.raw().len() + 1 {
    let mut room = vec![MaybeUninit::uninit(); capacity];
    match text.unescape(Room::uninit(&mut room)) {
      Some((written, spare)) => {
        assert!(capacity >= expected.len(), "capacity {capacity}");
        assert_eq!(written, expected, "capacity {capacity}");
        assert_eq!(spare.len(), capacity - expected.len());
      }
      None => assert!(capacity < expected.len(), "capacity {capacity}"),
    }
  }
}

#[test]
fn a_short_room_can_stop_inside_a_plain_character() {
  for source in [r#""é\n""#, r#""a漢\u0041""#, r#""😀\t""#] {
    compare_text_with(source, Limits::new());
    let text = Cursor::new(source, Limits::new()).text().unwrap();
    let mut room = [MaybeUninit::uninit(); 3];
    let capacity = if source.starts_with("\"a") { 2 } else { 1 };
    assert!(
      text.unescape(Room::uninit(&mut room[..capacity])).is_none(),
      "{source}"
    );
  }
}

#[test]
fn results_and_remaining_room_are_disjoint() {
  compare_text_with(r#""r\u0061in""#, Limits::new());
  compare_text_with(r#""s\u006eow""#, Limits::new());
  let first = Cursor::new(r#""r\u0061in""#, Limits::new()).text().unwrap();
  let second = Cursor::new(r#""s\u006eow""#, Limits::new()).text().unwrap();
  let mut room = [MaybeUninit::uninit(); 10];
  let (rain, spare) = first.unescape(Room::uninit(&mut room)).unwrap();
  let (snow, spare) = second.unescape(spare).unwrap();
  assert_eq!(rain, "rain");
  assert_eq!(snow, "snow");
  assert_eq!(spare.len(), 2);
  rain.make_ascii_uppercase();
  assert_eq!(rain, "RAIN");
  assert_eq!(snow, "snow");
}

fn text(source: &str) -> Text<'_> {
  Cursor::new(source, Limits::new()).text().unwrap()
}

#[test]
fn texts_stand_one_behind_the_other() {
  let mut bytes = [0u8; 13];
  let begin = bytes.as_ptr();
  let (rain, room) = text(r#""r\u0061in""#)
    .unescape(Room::new(&mut bytes))
    .unwrap();
  let (empty, room) = text(r#""""#).unescape(room).unwrap();
  let (plain, room) = text(r#""plain""#).unescape(room).unwrap();
  let (line, room) = text(r#""\n""#).unescape(room).unwrap();
  assert_eq!(room.len(), 3);
  assert_eq!(rain, "rain");
  assert_eq!(empty, "");
  assert_eq!(plain, "plain");
  assert_eq!(line, "\n");
  assert_eq!(rain.as_ptr(), begin);
  assert_eq!(plain.as_ptr(), rain.as_bytes().as_ptr_range().end);
  assert_eq!(line.as_ptr(), plain.as_bytes().as_ptr_range().end);
  assert!(bytes.starts_with(b"rainplain\n"));
}

#[test]
fn a_room_is_whole_again_if_a_text_does_not_fit() {
  for (source, length) in [
    (r#""a plain text""#, 12),
    (r#""\u00e9\n\ud83d\ude00 and more""#, 16),
  ] {
    for capacity in 0..length {
      let mut bytes = vec![MaybeUninit::uninit(); capacity];
      let room = Room::uninit(&mut bytes);
      assert!(text(source).unescape(room).is_none(), "{capacity}");

      let filling = std::format!("\"{}\"", "x".repeat(capacity));
      let (written, rest) = text(&filling).unescape(room).unwrap();
      assert_eq!(written, text(&filling).raw());
      assert!(rest.is_empty());
    }
  }
}

#[test]
fn plain_and_empty_texts() {
  for expected in ["", "plain", "é漢😀"] {
    let source = std::format!("\"{expected}\"");
    compare_text_with(&source, Limits::new());
    let text = Cursor::new(&source, Limits::new()).text().unwrap();
    for capacity in 0..=expected.len() + 1 {
      let mut room = vec![MaybeUninit::uninit(); capacity];
      let result = text.unescape(Room::uninit(&mut room));
      assert_eq!(result.is_some(), capacity >= expected.len());
      if let Some((written, spare)) = result {
        assert_eq!(written, expected);
        assert_eq!(spare.len(), capacity - expected.len());
      }
    }
  }
}

#[test]
fn pieces_and_unescape_read_each_checked_escape() {
  for (source, expected) in [
    (r#""\"\\\/\b\f\n\r\t""#, "\"\\/\u{8}\u{c}\n\r\t"),
    (
      r#""\u0000\u007F\u00e9\uD7fF\uE000\uFFFF""#,
      "\0\u{7f}é\u{d7ff}\u{e000}\u{ffff}",
    ),
    (r#""\uD800\uDC00\uDBFF\uDFFF""#, "\u{10000}\u{10ffff}"),
    (r#""é\u4E2D\ud83d\ude00z""#, "é中😀z"),
  ] {
    compare_text_with(source, Limits::new());
    let text = Cursor::new(source, Limits::new()).text().unwrap();
    let mut joined = std::string::String::new();
    for piece in text.pieces() {
      match piece {
        Piece::Run(run) => joined.push_str(run),
        Piece::Char(character) => joined.push(character),
      }
    }
    assert_eq!(joined, expected, "{source}");
    assert!(text.is(expected), "{source}");
    let mut room = vec![MaybeUninit::uninit(); expected.len()];
    let (written, spare) = text.unescape(Room::uninit(&mut room)).unwrap();
    assert_eq!(written, expected, "{source}");
    assert!(spare.is_empty());
  }
}

#[test]
fn short_and_long_runs_keep_their_pieces() {
  for before in 0..=17 {
    for after in 0..=17 {
      let first = "a".repeat(before);
      let last = "é".repeat(after);
      let source = std::format!("\"{first}\\n{last}\"");
      compare_text_with(&source, Limits::new());
      let text = Cursor::new(&source, Limits::new()).text().unwrap();
      let mut expected = vec![];
      if !first.is_empty() {
        expected.push(Piece::Run(&first));
      }
      expected.push(Piece::Char('\n'));
      if !last.is_empty() {
        expected.push(Piece::Run(&last));
      }
      assert_eq!(text.pieces().collect::<std::vec::Vec<_>>(), expected);
      assert!(text.is(&std::format!("{first}\n{last}")));
    }
  }
}

#[test]
fn escaped_pieces_cross_word_and_search_boundaries() {
  for length in (0..=33).chain([63, 64, 65, 257]) {
    let prefix = std::format!("{}é漢😀", "a".repeat(length));
    let source = std::format!("\"{prefix}\\n\\uD83D\\uDE00\\\\\\\"end\"");
    let expected = std::format!("{prefix}\n😀\\\"end");
    compare_text_with(&source, Limits::new());
    let text = Cursor::new(&source, Limits::new()).text().unwrap();
    let mut pieces = text.pieces();
    for piece in [
      Piece::Run(prefix.as_str()),
      Piece::Char('\n'),
      Piece::Char('😀'),
      Piece::Char('\\'),
      Piece::Char('"'),
      Piece::Run("end"),
    ] {
      assert_eq!(pieces.next(), Some(piece), "length {length}");
    }
    assert_eq!(pieces.next(), None);
    assert_eq!(pieces.next(), None);
    assert!(text.is(&expected));
    assert!(!text.is(&std::format!("{expected}!")));
    let mut room = vec![MaybeUninit::uninit(); expected.len()];
    let (written, spare) = text.unescape(Room::uninit(&mut room)).unwrap();
    assert_eq!(&*written, expected.as_str());
    assert!(spare.is_empty());
  }
}

#[test]
fn invalid_surrogates_are_rejected_before_text_is_made() {
  for source in [r#""\uDE00""#, r#""\uD800x""#, r#""\uD800\u0041""#] {
    compare_text_with(source, Limits::new());
    let error = Cursor::new(source, Limits::new()).text().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::LoneSurrogate, "{source}");
    assert_eq!(error.offset(), 1, "{source}");
  }
}

#[test]
fn text_with_matches_text_at_boundaries_and_limits() {
  for value in [
    "",
    " ",
    "3",
    "}",
    "\"",
    "\"unfinished",
    "\"unfinished\\",
    "\"plain\ncontrol\"",
    r#""""#,
    r#""plain""#,
    r#""rain\u0020gauge""#,
    r#""\"\\\/\b\f\n\r\t\u0000\u00e9\ud83d\ude00""#,
    r#""é漢😀\uD800\uDC00\uDBFF\uDFFFz""#,
    r#""bad\q""#,
    r#""bad\u12""#,
    r#""\uD800x""#,
    r#""\uD800\u0041""#,
    r#""\uDC00""#,
  ] {
    for limit in [0, 1, 2, 6, 12, 20, u32::MAX] {
      let limits = Limits::new().with_text(limit);
      compare_text_with(value, limits);
      let nested = std::format!("[  {value} \t, 0]");
      let mut cursor = Cursor::new(&nested, limits);
      assert_eq!(cursor.enter_array(), Ok(true), "{nested:?}");
      crate::mask_tests::text_with::compare(&cursor);
    }
  }

  for length in (0..=17).chain([63, 64, 65, 95, 96, 97, 127, 128, 129, 191, 192, 193, 257]) {
    let source = std::format!(
      "[\"{}\\uD83D\\uDE00é{}\", 0]",
      "a".repeat(length),
      "z".repeat(17)
    );
    for limit in [0, 1, 16, 64, 128, u32::MAX] {
      let mut cursor = Cursor::new(&source, Limits::new().with_text(limit));
      assert_eq!(cursor.enter_array(), Ok(true));
      crate::mask_tests::text_with::compare(&cursor);
    }
  }

  for byte in 0..=0x1f {
    let source = std::format!("\"before{}after\"", char::from(byte));
    compare_text_with(&source, Limits::new());
  }

  for source in [
    r#""start\uD800\uDC00end""#,
    r#""start\uDBFF\uDFFFend""#,
    r#""start\uD800\uD800end""#,
    r#""start\uDC00end""#,
    r#""start\u12x4end""#,
    r#""start\uD800\uDCx0end""#,
  ] {
    for end in source
      .char_indices()
      .map(|(at, _)| at)
      .chain([source.len()])
    {
      for limit in [0, 4, u32::MAX] {
        compare_text_with(&source[..end], Limits::new().with_text(limit));
      }
    }
  }
}

#[test]
fn text_with_sink_and_cursor_on_error() {
  let source = "[\"é\\nXYZ\\q\",0]";
  let mut cursor = Cursor::new(source, Limits::new());
  assert_eq!(cursor.enter_array(), Ok(true));
  let before = (cursor.at(), cursor.depth());
  let mut pieces = vec![Piece::Char('!')];
  let checkpoint = pieces.len();
  let error = cursor.text_with(|piece| pieces.push(piece)).unwrap_err();
  assert_eq!(
    (error.kind(), error.offset()),
    (ErrorKind::InvalidEscape, source.find("\\q").unwrap())
  );
  assert_eq!(
    &pieces[checkpoint..],
    &[Piece::Run("é"), Piece::Char('\n'), Piece::Run("XYZ")]
  );
  assert_eq!((cursor.at(), cursor.depth()), before);
  pieces.truncate(checkpoint);
  assert_eq!(pieces, [Piece::Char('!')]);
  assert_eq!(cursor.text().unwrap_err(), error);
  assert_eq!((cursor.at(), cursor.depth()), before);

  let mut cursor = Cursor::new(r#""a\n""#, Limits::new().with_text(2));
  let mut partial = vec![];
  let error = cursor.text_with(|piece| partial.push(piece)).unwrap_err();
  assert_eq!((error.kind(), error.offset()), (ErrorKind::TextTooLong, 0));
  assert_eq!(partial, [Piece::Run("a"), Piece::Char('\n')]);
  assert_eq!((cursor.at(), cursor.depth()), (0, 0));

  for source in ["", "3", "}", r#""\q""#] {
    let mut calls = 0;
    let mut cursor = Cursor::new(source, Limits::new());
    assert!(cursor.text_with(|_| calls += 1).is_err(), "{source:?}");
    assert_eq!(calls, 0, "{source:?}");
    assert_eq!((cursor.at(), cursor.depth()), (0, 0), "{source:?}");
  }
}

#[test]
fn text_with_borrows_runs_after_cursor_is_dropped() {
  let source = r#""é\nlast""#;
  let pieces = {
    let mut cursor = Cursor::new(source, Limits::new());
    let mut pieces = vec![];
    cursor.text_with(|piece| pieces.push(piece)).unwrap();
    pieces
  };
  assert_eq!(
    pieces,
    [Piece::Run("é"), Piece::Char('\n'), Piece::Run("last")]
  );
  let Piece::Run(first) = pieces[0] else {
    panic!("first piece is not a run");
  };
  assert_eq!(first.as_ptr(), source[1..].as_ptr());
}

#[test]
fn unescape_runs_zero_to_forty_and_short_rooms() {
  let escapes: &[(&str, &str)] = &[
    (r#"\""#, "\""),
    (r"\\", "\\"),
    (r"\/", "/"),
    (r"\b", "\u{8}"),
    (r"\f", "\u{c}"),
    (r"\n", "\n"),
    (r"\r", "\r"),
    (r"\t", "\t"),
    (r"\u00e9", "é"),
    (r"\u4e2d", "中"),
    (r"\ud83d\ude00", "😀"),
  ];

  // Every run length from 0 to 40 bytes between each escape kind.
  for run_len in 0..=40 {
    let run = "a".repeat(run_len);
    let mut source = std::string::String::from("\"");
    let mut expected = std::string::String::new();
    for &(raw_esc, dec_esc) in escapes {
      source.push_str(&run);
      source.push_str(raw_esc);
      expected.push_str(&run);
      expected.push_str(dec_esc);
    }
    source.push_str(&run);
    source.push('"');
    expected.push_str(&run);

    let text = Cursor::new(&source, Limits::new()).text().unwrap();
    assert!(text.is(&expected), "run_len {run_len}");
    let mut exact_room = vec![MaybeUninit::uninit(); expected.len()];
    let (written, spare) = text.unescape(Room::uninit(&mut exact_room)).unwrap();
    assert_eq!(&*written, expected.as_str(), "run_len {run_len}");
    assert!(spare.is_empty(), "run_len {run_len}");

    let mut short_room = vec![MaybeUninit::uninit(); expected.len() - 1];
    assert!(
      text.unescape(Room::uninit(&mut short_room)).is_none(),
      "run_len {run_len}"
    );
  }

  // Room too small by 1 at every single byte position across runs, all eight short escapes,
  // and multi-byte unicode escapes.
  let run_lengths = [0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 40];
  let mut source = std::string::String::from("\"");
  let mut expected = std::string::String::new();
  for (&run_len, &(raw_esc, dec_esc)) in run_lengths.iter().zip(escapes) {
    let run = "x".repeat(run_len);
    source.push_str(&run);
    source.push_str(raw_esc);
    expected.push_str(&run);
    expected.push_str(dec_esc);
  }
  source.push_str("é漢😀\"");
  expected.push_str("é漢😀");

  let text = Cursor::new(&source, Limits::new()).text().unwrap();
  for capacity in 0..=expected.len() + 1 {
    let mut room = vec![MaybeUninit::uninit(); capacity];
    match text.unescape(Room::uninit(&mut room)) {
      Some((written, spare)) => {
        assert!(capacity >= expected.len(), "capacity {capacity}");
        assert_eq!(&*written, expected.as_str(), "capacity {capacity}");
        assert_eq!(spare.len(), capacity - expected.len());
      }
      None => assert!(capacity < expected.len(), "capacity {capacity}"),
    }
  }
}
