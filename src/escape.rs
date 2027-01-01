use core::iter::FusedIterator;

use memspan::{Class, ClassSpec, StrWriter};

use crate::scan;

/// `text` as it stands between the quotes of a JSON text, piece by piece.
///
/// The pieces are stretches of `text`, lent, and between them the escapes: `\"`, `\\`, `\b`, `\f`,
/// `\n`, `\r` and `\t`, and `\u001f` in small letters for the other control characters. Nothing else
/// is escaped. The quotes are not among the pieces.
///
/// ```
/// let pieces: Vec<_> = jsontext::escaped("say \"rain\"\n").collect();
/// assert_eq!(pieces, ["say ", "\\\"", "rain", "\\\"", "\\n"]);
/// ```
///
/// All pieces together have at most six times as many bytes as `text`.
#[inline]
pub const fn escaped(text: &str) -> Escaped<'_> {
  Escaped { rest: text }
}

/// The pieces of an escaped text. See [`escaped`].
#[derive(Clone, Debug)]
pub struct Escaped<'a> {
  rest: &'a str,
}

/// The escape of each control character, by its number.
const CONTROL: [&str; 32] = [
  "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007", "\\b",
  "\\t", "\\n", "\\u000b", "\\f", "\\r", "\\u000e", "\\u000f", "\\u0010", "\\u0011", "\\u0012",
  "\\u0013", "\\u0014", "\\u0015", "\\u0016", "\\u0017", "\\u0018", "\\u0019", "\\u001a",
  "\\u001b", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
];

struct Ends;

impl ClassSpec for Ends {
  const CLASS: Class = Class::new(b"\"\\", &[(0, 0x1f)]).unwrap();
}

fn escape(byte: u8) -> Option<&'static str> {
  match byte {
    b'"' => Some("\\\""),
    b'\\' => Some("\\\\"),
    first => CONTROL.get(usize::from(first)).copied(),
  }
}

/// Writes as many whole source characters and complete escapes as fit.
pub(crate) fn write(out: &mut StrWriter<'_>, text: &str) -> usize {
  let mut rest = text;
  let mut consumed = 0usize;
  loop {
    let copied = out.push_until::<Ends>(rest);
    consumed = consumed.saturating_add(copied);
    let Some(behind) = rest.get(copied..) else {
      return consumed;
    };
    rest = behind;
    let Some(escape) = rest.as_bytes().first().copied().and_then(escape) else {
      return consumed;
    };
    if !out.push(escape) {
      return consumed;
    }
    consumed = consumed.saturating_add(1);
    // Every byte that requires an escape is ASCII, hence a character of one byte.
    let Some(behind) = rest.get(1..) else {
      return consumed;
    };
    rest = behind;
  }
}

impl<'a> Iterator for Escaped<'a> {
  type Item = &'a str;

  fn next(&mut self) -> Option<&'a str> {
    let bytes = self.rest.as_bytes();
    let escape = escape(*bytes.first()?);
    let (piece, behind) = match escape {
      Some(escape) => (escape, 1),
      None => {
        let stop = scan::text(bytes, 0);
        (self.rest.get(..stop)?, stop)
      }
    };
    self.rest = self.rest.get(behind..)?;
    Some(piece)
  }

  #[inline]
  fn size_hint(&self) -> (usize, Option<usize>) {
    (usize::from(!self.rest.is_empty()), Some(self.rest.len()))
  }
}

impl FusedIterator for Escaped<'_> {}

#[cfg(test)]
mod tests;
