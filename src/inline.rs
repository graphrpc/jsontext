//! The inline halves of the cursor's operations: a few compares for what nearly always stands at a
//! token.
//!
//! Each of them accepts or is not sure, and `None` means not sure. None makes an error. What one
//! accepts, its exact half gives, too: the same answer at the same place. The tests hold every one
//! against its exact half at every token.

use crate::{
  exact::closing,
  names::{self, Table},
  scan,
};

/// The next token's first byte and its place, if it stands at `at` or behind one blank. Behind a
/// comma and a colon many writers leave one.
#[inline(always)]
pub(crate) fn near(bytes: &[u8], at: usize) -> Option<(u8, usize)> {
  match *bytes.get(at)? {
    byte if byte > b' ' => Some((byte, at)),
    b' ' => match *bytes.get(at + 1)? {
      byte if byte > b' ' => Some((byte, at + 1)),
      _ => None,
    },
    _ => None,
  }
}

const fn opening(object: bool) -> u8 {
  if object { b'{' } else { b'[' }
}

/// Passes an opening bracket, for which a level has to be free. Whether something is inside, and its
/// place; or the place behind the closing bracket, where white space may stand.
#[inline(always)]
pub(crate) fn enter(bytes: &[u8], at: usize, object: bool) -> Option<(bool, usize)> {
  if *bytes.get(at)? != opening(object) {
    return None;
  }
  let (found, first) = near(bytes, at + 1)?;
  if found == closing(object) {
    Some((false, first + 1))
  } else if !object || found == b'"' {
    Some((true, first))
  } else {
    None
  }
}

/// Passes what stands behind a value, when something is open. Whether another one follows, and its
/// place; or the place behind the closing bracket, where white space may stand.
#[inline(always)]
pub(crate) fn next(bytes: &[u8], at: usize, object: bool) -> Option<(bool, usize)> {
  let found = *bytes.get(at)?;
  if found == b',' {
    let (found, next) = near(bytes, at + 1)?;
    let fits = if object {
      found == b'"'
    } else {
      !matches!(found, b'}' | b']')
    };
    fits.then_some((true, next))
  } else {
    (found == closing(object)).then_some((false, at + 1))
  }
}

/// The closing quote of a text that has no escape and at most `limit` bytes, if it stands among the
/// 16 bytes behind the opening one. So many have to be left, whether the text needs them or not.
#[inline(always)]
pub(crate) fn text(bytes: &[u8], at: usize, limit: u32) -> Option<usize> {
  let [b'"', window @ ..] = bytes.get(at..)?.first_chunk::<17>()? else {
    return None;
  };
  let length = scan::text_in(window)?;
  (window.get(length) == Some(&b'"') && length as u32 <= limit).then_some(at + 1 + length)
}

/// A name as [`text`], with the colon right behind it. Its closing quote, and the place of the
/// value.
#[inline(always)]
pub(crate) fn key(bytes: &[u8], at: usize, limit: u32) -> Option<(usize, usize)> {
  let end = text(bytes, at, limit)?;
  if *bytes.get(end + 1)? != b':' {
    return None;
  }
  let (_, value) = near(bytes, end + 2)?;
  Some((end, value))
}

/// The outcome of [`known`]: a recognized plain name and the place of its value, an unrecognized
/// plain name and the place of its value, or `Unsure` (decides nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Known {
  Found(usize, usize),
  Other(usize),
  Unsure,
}

/// Looks up a short plain name at `at` and finds the place of its value. `Known::Unsure` decides
/// nothing.
#[inline(always)]
pub(crate) fn known(bytes: &[u8], at: usize, table: Table<'_>) -> Known {
  let Some(slice) = bytes.get(at..) else {
    return Known::Unsure;
  };
  let [b'"', rest @ ..] = slice else {
    return Known::Unsure;
  };
  let Some(head_bytes) = rest.first_chunk::<8>() else {
    return Known::Unsure;
  };
  let head = u64::from_le_bytes(*head_bytes);
  let marks = scan::stops(head);
  let (length, first, last, hash) = if marks != 0 {
    let length = (marks.trailing_zeros() / 8) as usize;
    let mask = (marks ^ marks.wrapping_sub(1)) >> 8;
    let first = head & mask;
    (
      length,
      first,
      first,
      names::mix(length as u64 + names::START, first),
    )
  } else {
    let Some(next_bytes) = rest.get(8..).and_then(|tail| tail.first_chunk::<8>()) else {
      return Known::Unsure;
    };
    let next = u64::from_le_bytes(*next_bytes);
    let next_marks = scan::stops(next);
    if next_marks == 0 {
      return Known::Unsure;
    }
    let tail = (next_marks.trailing_zeros() / 8) as usize;
    let length = 8 + tail;
    let mut hash = names::mix(length as u64 + names::START, head);
    let last = if tail == 0 {
      head
    } else {
      let Some(last_bytes) = rest.get(tail..).and_then(|slice| slice.first_chunk::<8>()) else {
        return Known::Unsure;
      };
      let last = u64::from_le_bytes(*last_bytes);
      hash = names::mix(hash, last);
      last
    };
    (length, head, last, hash)
  };
  if rest.get(length..).and_then(|tail| tail.first_chunk::<2>()) != Some(b"\":") {
    return Known::Unsure;
  }
  let Some((_, value)) = near(bytes, at + length + 3) else {
    return Known::Unsure;
  };
  match table.find_short(length, first, last, hash) {
    Some(number) => Known::Found(number, value),
    None => Known::Other(value),
  }
}

/// The place behind `word`, if it stands here.
#[inline(always)]
pub(crate) fn word(bytes: &[u8], at: usize, word: &[u8]) -> Option<usize> {
  let end = at.checked_add(word.len())?;
  let here = bytes.get(at..end)?;
  let equal = match word.len() {
    0 => true,
    1 => here.first()? == word.first()?,
    2 => here.first_chunk::<2>()? == word.first_chunk::<2>()?,
    3 => here.first_chunk::<3>()? == word.first_chunk::<3>()?,
    4..=7 => {
      u32::from_ne_bytes(*here.first_chunk()?) == u32::from_ne_bytes(*word.first_chunk()?)
        && u32::from_ne_bytes(*here.last_chunk()?) == u32::from_ne_bytes(*word.last_chunk()?)
    }
    _ => {
      let mut left = here;
      let mut expected = word;
      while expected.len() > 8 {
        let (first, rest) = left.split_first_chunk::<8>()?;
        let (wanted, behind) = expected.split_first_chunk::<8>()?;
        if u64::from_ne_bytes(*first) != u64::from_ne_bytes(*wanted) {
          return None;
        }
        left = rest;
        expected = behind;
      }
      u64::from_ne_bytes(*here.last_chunk()?) == u64::from_ne_bytes(*word.last_chunk()?)
    }
  };
  equal.then_some(end)
}

/// The place behind an array or an object with nothing inside, for which a level has to be free. It
/// is passed over, so any closing bracket will do.
#[inline(always)]
pub(crate) fn empty(bytes: &[u8], at: usize) -> Option<usize> {
  let brackets = bytes.get(at..)?.first_chunk::<2>()?;
  matches!(brackets, [b'{' | b'[', b'}' | b']']).then_some(at + 2)
}

/// The place behind the innermost bracket that is open, if it closes right here.
#[inline(always)]
pub(crate) fn close(bytes: &[u8], at: usize) -> Option<usize> {
  matches!(*bytes.get(at)?, b'}' | b']').then_some(at + 1)
}

#[cfg(test)]
mod tests;
