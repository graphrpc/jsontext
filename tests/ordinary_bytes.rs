//! What the owner of ordinary bytes finds in them after a text was written there.

use jsontext::{Cursor, Limits, Piece, Room, Writer, escaped};

/// Stands in the bytes before anything is written. No text holds it, since it is no UTF-8.
const BEFORE: u8 = 0xFF;

#[test]
fn ordinary_bytes_stay_initialized() {
  let source = format!(r#""{}\u00e9\n\ud83d\ude00\"more\"""#, "long ".repeat(15));
  let text = Cursor::new(&source, Limits::new()).text().unwrap();
  let mut meaning = String::new();
  for piece in text.pieces() {
    match piece {
      Piece::Run(run) => meaning.push_str(run),
      Piece::Char(character) => meaning.push(character),
    }
  }
  let quoted = format!("\"{}\"", escaped(&meaning).collect::<String>());

  let step = if cfg!(miri) { 7 } else { 1 };
  for capacity in (0..=source.len() + 2).step_by(step) {
    let lent = 1..1 + capacity;
    let mut bytes = vec![BEFORE; capacity + 2];
    let fits = text.unescape(Room::new(&mut bytes[lent.clone()])).is_some();
    assert_eq!(fits, capacity >= meaning.len());
    check(&bytes, text.raw(), &meaning, fits);

    let mut bytes = vec![BEFORE; capacity + 2];
    let fits = Writer::new(Room::new(&mut bytes[lent]))
      .text(&meaning)
      .is_ok();
    assert_eq!(fits, capacity >= quoted.len());
    check(&bytes, &meaning, &quoted, fits);
  }
}

/// A scan may leave bytes of what it reads behind the text. Everything else stands as it was, and so
/// do the bytes on both sides, which were not lent.
fn check(bytes: &[u8], read: &str, written: &str, fits: bool) {
  assert_eq!(bytes.first(), Some(&BEFORE));
  assert_eq!(bytes.last(), Some(&BEFORE));
  for byte in bytes {
    let known = [read, written].map(|text| text.as_bytes().contains(byte));
    assert!(*byte == BEFORE || known.contains(&true));
  }
  if fits {
    assert!(bytes[1..].starts_with(written.as_bytes()));
  }
}
