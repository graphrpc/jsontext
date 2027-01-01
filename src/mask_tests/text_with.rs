use super::{Cursor, Piece};

/// Compares the streaming reader with the checked text and its pieces at the same cursor.
pub fn compare(cursor: &Cursor<'_>) {
  let before = (cursor.at(), cursor.depth());
  let mut reference = cursor.clone();
  let expected = reference.text();
  let mut pieces = expected.as_ref().ok().map(|text| text.pieces());
  let mut streaming = cursor.clone();
  let actual = streaming.text_with(|piece| {
    if let Some(pieces) = pieces.as_mut() {
      let expected = pieces.next().expect("an extra piece was emitted");
      assert_eq!(piece, expected);
      if let (Piece::Run(run), Piece::Run(expected)) = (piece, expected) {
        assert_eq!(
          run.as_ptr(),
          expected.as_ptr(),
          "run was not borrowed from the input"
        );
      }
    }
  });
  if let Some(mut pieces) = pieces {
    assert_eq!(pieces.next(), None, "a piece was omitted");
  }
  assert_eq!(actual, expected.map(|_| ()));
  assert_eq!(
    (streaming.at(), streaming.depth()),
    (reference.at(), reference.depth())
  );
  if let Err(error) = actual {
    assert_eq!((streaming.at(), streaming.depth()), before);
    assert_eq!(streaming.text().err(), Some(error), "retry with text");
    assert_eq!((streaming.at(), streaming.depth()), before);
    assert_eq!(
      streaming.text_with(|_| {}),
      Err(error),
      "retry with text_with"
    );
    assert_eq!((streaming.at(), streaming.depth()), before);
  }
}
