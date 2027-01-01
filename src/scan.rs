//! The scanner: it looks at eight bytes at a step.
//!
//! A word is read with its first byte lowest, whatever the processor's own order is. A mark is the
//! top bit of a byte.

use memspan::{Class, ClassSpec, Scanner, Tier, TierKind, WithTier, first_of_class_16};

const ONES: u64 = 0x0101_0101_0101_0101;
const TOPS: u64 = ONES << 7;
const LOWS: u64 = !TOPS;

struct TextEnds;
impl ClassSpec for TextEnds {
  const CLASS: Class = Class::new(b"\"\\", &[(0, 0x1f)]).unwrap();
}

/// `byte` in each of the eight places.
const fn each(byte: u8) -> u64 {
  ONES * byte as u64
}

/// The eight bytes at `at`, if so many are left.
#[inline(always)]
fn word(bytes: &[u8], at: usize) -> Option<u64> {
  let (word, _) = bytes.get(at..)?.split_first_chunk()?;
  Some(u64::from_le_bytes(*word))
}

/// The place of the first byte at or behind `at` that `marks` marks in a word and that `is` for one
/// byte. The end of `bytes`, or a place behind it, if there is none.
#[inline(always)]
fn seek(bytes: &[u8], mut at: usize, marks: impl Fn(u64) -> u64, is: impl Fn(u8) -> bool) -> usize {
  while let Some(word) = word(bytes, at) {
    let marks = marks(word);
    if marks != 0 {
      return at + (marks.trailing_zeros() / 8) as usize;
    }
    at += 8;
  }
  while let Some(&byte) = bytes.get(at) {
    if is(byte) {
      break;
    }
    at += 1;
  }
  at
}

/// Marks the first quote, backslash or control byte. A mark above the first one may be wrong,
/// because a subtraction borrows from the next byte.
#[inline(always)]
pub(crate) const fn stops(word: u64) -> u64 {
  let quote = (word ^ each(b'"')).wrapping_sub(ONES);
  let backslash = (word ^ each(b'\\')).wrapping_sub(ONES);
  let control = word.wrapping_sub(each(0x20));
  (quote | backslash | control) & !word & TOPS
}

/// Marks every byte that is no digit, and no other.
const fn no_digits(word: u64) -> u64 {
  let above_nine = ((word ^ each(b'0')) & LOWS) + each(0x7F - 9);
  (above_nine | word) & TOPS
}

/// Marks every byte that is zero, and no other.
const fn zeros(word: u64) -> u64 {
  !(((word & LOWS) + LOWS) | word) & TOPS
}

/// Marks every byte that is no white space, and no other. The cheaper test in [`stops`] would not do:
/// a blank makes the `!` behind it look like one.
const fn no_blanks(word: u64) -> u64 {
  let blanks = zeros(word ^ each(b' '))
    | zeros(word ^ each(b'\t'))
    | zeros(word ^ each(b'\n'))
    | zeros(word ^ each(b'\r'));
  !blanks & TOPS
}

/// Whether `byte` cannot stand in a text as it is: a quote, a backslash or a control byte.
const fn is_stop(byte: u8) -> bool {
  matches!(byte, b'"' | b'\\' | 0..=0x1F)
}

struct TextRest<'a>(&'a [u8]);

impl WithTier for TextRest<'_> {
  type Output = usize;

  #[inline(always)]
  fn call<S: Scanner>(self, scan: S) -> usize {
    let (blocks, mut tail) = self.0.as_chunks::<64>();
    let mut offset = 0;
    for block in blocks {
      let mask = scan.class_mask::<TextEnds>(block);
      if mask != 0 {
        return offset + mask.trailing_zeros() as usize;
      }
      offset += 64;
    }
    if let Some((half, rest)) = tail.split_first_chunk::<32>() {
      let mask = scan.class_mask_32::<TextEnds>(half);
      if mask != 0 {
        return offset + mask.trailing_zeros() as usize;
      }
      offset += 32;
      tail = rest;
    }
    offset + seek(tail, 0, stops, is_stop)
  }
}

/// Where a text stops, at or behind `at`: a quote, a backslash or a control byte.
pub(crate) fn text(bytes: &[u8], at: usize) -> usize {
  text_with(bytes, at, None)
}

#[cold]
#[inline(never)]
fn text_dispatch(rest: &[u8], tier: Option<Tier>) -> usize {
  match tier {
    Some(tier) => tier.dispatch(TextRest(rest)),
    None => memspan::dispatch(TextRest(rest)),
  }
}

#[inline(always)]
fn text_with(bytes: &[u8], mut at: usize, tier: Option<Tier>) -> usize {
  let limit = at.saturating_add(48);
  while at < limit {
    let Some(word) = word(bytes, at) else {
      break;
    };
    let marks = stops(word);
    if marks != 0 {
      return at + (marks.trailing_zeros() / 8) as usize;
    }
    at += 8;
  }
  if at == limit {
    if let Some(rest) = bytes.get(at..) {
      if rest.len() >= 32 {
        return at + text_dispatch(rest, tier);
      }
      return at + seek(rest, 0, stops, is_stop);
    }
    return at;
  }
  while let Some(&byte) = bytes.get(at) {
    if is_stop(byte) {
      break;
    }
    at += 1;
  }
  at
}

/// The first backslash, if any.
#[inline(always)]
pub(crate) fn backslash(bytes: &[u8]) -> Option<usize> {
  let mut at = 0;
  for _ in 0..2 {
    let Some(word) = word(bytes, at) else {
      break;
    };
    let marks = zeros(word ^ each(b'\\'));
    if marks != 0 {
      return Some(at + (marks.trailing_zeros() / 8) as usize);
    }
    at += 8;
  }
  let rest = bytes.get(at..)?;
  let found = if rest.len() < 16 {
    rest.iter().position(|&byte| byte == b'\\')
  } else {
    memspan::skip_until(rest, b'\\')
  };
  found.map(|offset| at + offset)
}

/// The place of the first quote, backslash or control byte among 16 bytes.
#[inline(always)]
pub(crate) fn text_in(window: &[u8; 16]) -> Option<usize> {
  if !cfg!(target_vendor = "apple") && matches!(Tier::baseline().kind(), TierKind::Avx512) {
    text_in_class(window)
  } else {
    text_in_words(window)
  }
}

#[inline(always)]
fn text_in_class(window: &[u8; 16]) -> Option<usize> {
  let first = first_of_class_16::<TextEnds>(window);
  (first < 16).then_some(first)
}

#[inline(always)]
fn text_in_words(window: &[u8; 16]) -> Option<usize> {
  let ([low, high], _) = window.as_chunks::<8>() else {
    return None;
  };
  let marks = u128::from(stops(u64::from_le_bytes(*high))) << 64
    | u128::from(stops(u64::from_le_bytes(*low)));
  (marks != 0).then(|| (marks.trailing_zeros() / 8) as usize)
}

/// The first byte at or behind `at` that is no digit.
pub(crate) fn digits(bytes: &[u8], at: usize) -> usize {
  seek(bytes, at, no_digits, |byte| !byte.is_ascii_digit())
}

/// The first byte at or behind `at` that is no white space.
#[inline]
pub(crate) fn blanks(bytes: &[u8], at: usize) -> usize {
  // Between most tokens there is none.
  if bytes.get(at).is_none_or(|&byte| byte > b' ') {
    return at;
  }
  if bytes.get(at) == Some(&b' ') && bytes.get(at + 1).is_some_and(|&byte| byte > b' ') {
    return at + 1;
  }
  seek(bytes, at, no_blanks, |byte| {
    !matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
  })
}

#[cfg(test)]
mod tests;
