use core::{iter::FusedIterator, mem::MaybeUninit};

use memspan::{Class, ClassSpec, Scanner, StrRoom, WithTier};

use crate::scan;

struct Backslash;

impl ClassSpec for Backslash {
  const CLASS: Class = Class::new(b"\\", &[]).unwrap();
}

struct Unescape<'a, 'b> {
  raw: &'a str,
  room: &'b mut [MaybeUninit<u8>],
}

impl<'b> WithTier for Unescape<'_, 'b> {
  type Output = Option<(&'b mut str, &'b mut [MaybeUninit<u8>])>;

  #[inline(always)]
  fn call<S: Scanner>(self, scan: S) -> Self::Output {
    let mut out = StrRoom::new(self.room);
    let mut rest = self.raw;
    while !rest.is_empty() {
      let copied = out.push_until_in::<Backslash, _>(scan, rest);
      if copied == rest.len() {
        return Some(out.into_parts());
      }
      rest = rest.get(copied..)?;
      let bytes = rest.as_bytes();
      if *bytes.first()? != b'\\' {
        return None;
      }
      let lit = match *bytes.get(1)? {
        b'"' => "\"",
        b'\\' => "\\",
        b'/' => "/",
        b'b' => "\u{8}",
        b'f' => "\u{c}",
        b'n' => "\n",
        b'r' => "\r",
        b't' => "\t",
        b'u' => {
          let (character, len) = character(bytes)?;
          let mut encoded = [0; 4];
          if !out.push(character.encode_utf8(&mut encoded)) {
            return None;
          }
          rest = rest.get(len..)?;
          continue;
        }
        _ => return None,
      };
      if !out.push(lit) {
        return None;
      }
      rest = rest.get(2..)?;
    }
    Some(out.into_parts())
  }
}

/// A text or a name that a [`Cursor`](crate::Cursor) has read, as it stands between its quotes.
///
/// Its escapes have been checked. So whatever is asked of it here cannot fail.
#[derive(Clone, Copy, Debug)]
pub struct Text<'a> {
  raw: &'a str,
  offset: usize,
  escaped: bool,
}

impl<'a> Text<'a> {
  pub(crate) const fn new(raw: &'a str, offset: usize, escaped: bool) -> Self {
    Self {
      raw,
      offset,
      escaped,
    }
  }

  /// What stands between the quotes, escapes as they are written.
  #[inline]
  pub const fn raw(&self) -> &'a str {
    self.raw
  }

  /// The place of the opening quote, in bytes from the beginning of the cursor's text. An error about
  /// what the text means can point here.
  #[inline]
  pub const fn offset(&self) -> usize {
    self.offset
  }

  /// Whether something in it is written with an escape.
  #[inline]
  pub const fn is_escaped(&self) -> bool {
    self.escaped
  }

  /// The text itself, lent, if nothing in it is written with an escape.
  #[inline]
  pub const fn plain(&self) -> Option<&'a str> {
    if self.escaped { None } else { Some(self.raw) }
  }

  /// Whether it means `other`, however it is written.
  ///
  /// To find a name among many, ask [`Names::index_of`](crate::Names::index_of) and not this in a
  /// row.
  ///
  /// ```
  /// use jsontext::{Cursor, Limits};
  ///
  /// let text = Cursor::new(r#""rain\u0020gauge""#, Limits::new()).text()?;
  /// assert!(text.is("rain gauge"));
  /// # Ok::<(), jsontext::Error>(())
  /// ```
  pub fn is(&self, other: &str) -> bool {
    if !self.escaped {
      return self.raw == other;
    }
    let mut rest = other;
    for piece in self.pieces() {
      let behind = match piece {
        Piece::Run(run) => rest.strip_prefix(run),
        Piece::Char(character) => rest.strip_prefix(character),
      };
      match behind {
        Some(behind) => rest = behind,
        None => return false,
      }
    }
    rest.is_empty()
  }

  /// What it means, piece by piece: the stretches without an escape, lent, and between them the
  /// characters that the escapes stand for.
  ///
  /// ```
  /// use jsontext::{Cursor, Limits, Piece};
  ///
  /// let text = Cursor::new(r#""two\nlines""#, Limits::new()).text()?;
  /// let pieces: Vec<_> = text.pieces().collect();
  /// assert_eq!(pieces, [Piece::Run("two"), Piece::Char('\n'), Piece::Run("lines")]);
  /// # Ok::<(), jsontext::Error>(())
  /// ```
  #[inline]
  pub const fn pieces(&self) -> Pieces<'a> {
    Pieces { rest: self.raw }
  }

  /// Unescapes this text into `room`, returning the written text and the remaining room.
  ///
  /// The length of [`raw`](Self::raw) is always enough. If the result does not fit, returns
  /// `None`; the contents of the room may have changed.
  ///
  /// ```
  /// use core::mem::MaybeUninit;
  /// use jsontext::{Cursor, Limits};
  ///
  /// let text = Cursor::new(r#""rain\u0020gauge""#, Limits::new()).text()?;
  /// let mut room = [MaybeUninit::uninit(); 20];
  /// let (written, rest) = text.unescape(&mut room).unwrap();
  /// assert_eq!(written, "rain gauge");
  /// assert_eq!(rest.len(), 10);
  /// # Ok::<(), jsontext::Error>(())
  /// ```
  pub fn unescape<'b>(
    &self,
    room: &'b mut [MaybeUninit<u8>],
  ) -> Option<(&'b mut str, &'b mut [MaybeUninit<u8>])> {
    if !self.escaped {
      let mut out = StrRoom::new(room);
      return out.push(self.raw).then(|| out.into_parts());
    }
    memspan::dispatch(Unescape {
      raw: self.raw,
      room,
    })
  }
}

/// A hexadecimal digit of an escape that the cursor has already checked.
#[inline]
fn digit(byte: u8) -> u32 {
  u32::from(byte & 0x0f) + if byte & 0x40 == 0 { 0 } else { 9 }
}

/// Four checked hexadecimal digits.
#[inline]
fn unit(bytes: &[u8]) -> Option<u32> {
  let [a, b, c, d, ..] = bytes else {
    return None;
  };
  Some(digit(*a) << 12 | digit(*b) << 8 | digit(*c) << 4 | digit(*d))
}

/// Decodes an escape of a `Text`; unlike names passed over, these have all been checked already.
#[inline]
fn character(bytes: &[u8]) -> Option<(char, usize)> {
  let (character, behind) = match *bytes.get(1)? {
    b'"' => ('"', 2),
    b'\\' => ('\\', 2),
    b'/' => ('/', 2),
    b'b' => ('\u{8}', 2),
    b'f' => ('\u{c}', 2),
    b'n' => ('\n', 2),
    b'r' => ('\r', 2),
    b't' => ('\t', 2),
    b'u' => {
      let first = unit(bytes.get(2..)?)?;
      let (scalar, behind) = if (0xD800..=0xDBFF).contains(&first) {
        let low = unit(bytes.get(8..)?)?;
        (0x1_0000 + ((first & 0x3FF) << 10) + (low & 0x3FF), 12)
      } else {
        (first, 6)
      };
      (char::from_u32(scalar)?, behind)
    }
    _ => return None,
  };
  Some((character, behind))
}

/// One piece of a [`Text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
  /// A stretch that means what it says.
  Run(&'a str),
  /// The character that an escape stands for, or two of them that are a surrogate pair.
  Char(char),
}

/// The pieces of a [`Text`]. See [`Text::pieces`].
#[derive(Clone, Debug)]
pub struct Pieces<'a> {
  rest: &'a str,
}

impl<'a> Iterator for Pieces<'a> {
  type Item = Piece<'a>;

  #[inline]
  fn next(&mut self) -> Option<Piece<'a>> {
    let bytes = self.rest.as_bytes();
    let (piece, behind) = if *bytes.first()? == b'\\' {
      let (character, behind) = character(bytes)?;
      (Piece::Char(character), behind)
    } else {
      let behind = scan::backslash(bytes).unwrap_or(bytes.len());
      (Piece::Run(self.rest.get(..behind)?), behind)
    };
    self.rest = self.rest.get(behind..)?;
    Some(piece)
  }

  #[inline]
  fn size_hint(&self) -> (usize, Option<usize>) {
    (usize::from(!self.rest.is_empty()), Some(self.rest.len()))
  }
}

impl FusedIterator for Pieces<'_> {}

#[cfg(test)]
mod tests;
