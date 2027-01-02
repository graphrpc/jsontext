use crate::exact::Number;

/// A number as digits and a scale: `digits · 10^-scale`, negated if [`is_negative`](Self::is_negative).
///
/// It is the number as it is written, and nothing is rounded: `1.50` has the digits 150 and the
/// scale 2, and is not equal to `1.5`. The scale can be negative: `1e3` has the digit 1 and the scale
/// -3. A number that a [`Cursor`](crate::Cursor) has read never has the scale `i32::MIN`, so its
/// scale can be negated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Digits<T> {
  negative: bool,
  digits: T,
  scale: i32,
}

impl<T: Unsigned> Digits<T> {
  /// The number `digits · 10^-scale`, or its negative.
  #[inline]
  pub const fn new(negative: bool, digits: T, scale: i32) -> Self {
    Self {
      negative,
      digits,
      scale,
    }
  }

  /// Whether a `-` stands in front of it. That can be so for zero, too.
  #[inline]
  pub const fn is_negative(&self) -> bool {
    self.negative
  }

  /// Its digits, the point left out.
  #[inline]
  pub const fn digits(&self) -> T {
    self.digits
  }

  /// How many of the digits stand behind the point.
  #[inline]
  pub const fn scale(&self) -> i32 {
    self.scale
  }
}

/// The integers that [`Cursor::int`](crate::Cursor::int) reads: `u8` to `u128` and `i8` to `i128`.
///
/// `usize` is not among them, because then it would depend on the processor whether a text is
/// accepted.
pub trait Int: sealed::Int {}

/// The integers that hold the digits of [`Digits`]: `u64` and `u128`.
pub trait Unsigned: Int {}

impl Unsigned for u64 {}
impl Unsigned for u128 {}

mod sealed {
  pub trait Int: Copy + itoa::Integer {
    /// The integer of this size, negated if `negative`. `None` if the type does not have it. An
    /// unsigned type has nothing with a `-`, not even zero.
    fn new(negative: bool, magnitude: u128) -> Option<Self>;
  }
}

macro_rules! unsigned {
  ($($int:ty),*) => {$(
    impl Int for $int {}

    impl sealed::Int for $int {
      #[inline]
      fn new(negative: bool, magnitude: u128) -> Option<Self> {
        if negative {
          return None;
        }
        <$int>::try_from(magnitude).ok()
      }
    }
  )*};
}

macro_rules! signed {
  ($($int:ty),*) => {$(
    impl Int for $int {}

    impl sealed::Int for $int {
      #[inline]
      fn new(negative: bool, magnitude: u128) -> Option<Self> {
        // The type has one more below zero than above.
        if magnitude > <$int>::MAX as u128 + u128::from(negative) {
          return None;
        }
        let int = magnitude as $int;
        Some(if negative { int.wrapping_neg() } else { int })
      }
    }
  )*};
}

unsigned!(u8, u16, u32, u64, u128);
signed!(i8, i16, i32, i64, i128);

const ONES: u128 = u128::MAX / 255;
const ZEROES: u128 = ONES * b'0' as u128;
const LOWS: u128 = ONES * 0x7F;
const TOPS: u128 = ONES * 0x80;

/// Marks every byte that is not a digit, without a carry between bytes.
#[inline(always)]
fn non_digits(word: u128) -> u128 {
  (((word ^ ZEROES) & LOWS).wrapping_add(ONES * 0x76) | word) & TOPS
}

/// Eight digit values, first in the lowest byte, as one integer.
#[inline(always)]
fn eight(mut word: u64) -> u64 {
  word = word.wrapping_mul(10).wrapping_add(word >> 8) & 0x00FF_00FF_00FF_00FF;
  word = word.wrapping_mul(100).wrapping_add(word >> 16) & 0x0000_FFFF_0000_FFFF;
  word.wrapping_mul(10_000).wrapping_add(word >> 32) & 0xFFFF_FFFF
}

/// The first `length` digits of `word`, with zeroes in front of them.
#[inline(always)]
fn value(word: u128, length: usize) -> u64 {
  let shift = 16usize.wrapping_sub(length).wrapping_mul(8) as u32;
  let aligned = (word ^ ZEROES).wrapping_shl(shift);
  eight(aligned as u64)
    .wrapping_mul(100_000_000)
    .wrapping_add(eight((aligned >> 64) as u64))
}

/// The sixteen bytes at a number, after its opening quote if it has one.
#[inline(always)]
fn window(bytes: &[u8], at: usize, quoted: bool) -> Option<[u8; 16]> {
  let bytes = bytes.get(at..)?;
  let bytes = if quoted {
    bytes.strip_prefix(b"\"")?
  } else {
    bytes
  };
  Some(*bytes.first_chunk::<16>()?)
}

/// The short way accepts only complete integers; the exact way answers everything else.
#[inline(always)]
pub(crate) fn inline_int<T: Int>(
  bytes: &[u8],
  at: usize,
  limit: u32,
  quoted: bool,
) -> Option<(T, usize)> {
  let window = window(bytes, at, quoted)?;
  let mut word = u128::from_le_bytes(window);
  let negative = word as u8 == b'-';
  word >>= 8 * usize::from(negative);
  let digits = (non_digits(word).trailing_zeros() / 8) as usize;
  let length = digits + usize::from(negative);
  if digits == 0 || length >= 16 {
    return None;
  }
  if length > limit as usize {
    return None;
  }
  let end = word.checked_shr((8 * digits) as u32)? as u8;
  let incomplete = if quoted {
    end != b'"'
  } else {
    matches!(end, b'.' | b'e' | b'E')
  };
  if incomplete {
    return None;
  }
  if word as u8 == b'0' && digits > 1 {
    return None;
  }
  let integer = T::new(negative, u128::from(value(word, digits)))?;
  let behind = at
    .checked_add(length)?
    .checked_add(2 * usize::from(quoted))?;
  Some((integer, behind))
}

/// The short way accepts a complete decimal without a power.
#[inline(always)]
pub(crate) fn inline_digits<T: Unsigned>(
  bytes: &[u8],
  at: usize,
  limit: u32,
  quoted: bool,
) -> Option<(Digits<T>, usize)> {
  let window = window(bytes, at, quoted)?;
  let mut word = u128::from_le_bytes(window);
  let negative = word as u8 == b'-';
  let sign = usize::from(negative);
  word >>= 8 * sign;
  let room = if negative { 15 } else { 16 };
  let marks = non_digits(word) & (u128::MAX >> (8 * (16 - room)));
  let point = (marks.trailing_zeros() / 8) as usize;
  if point == 0 || point >= room {
    return None;
  }
  let (digits_word, end, scale) = if *window.get(point + sign)? == b'.' {
    let end = ((marks & marks.wrapping_sub(1)).trailing_zeros() / 8) as usize;
    if end == point + 1 || end >= room {
      return None;
    }
    let before = 1u128.checked_shl((8 * point) as u32)?.wrapping_sub(1);
    let without_point = (word & before)
      | word
        .checked_shr((8 * (point + 1)) as u32)?
        .checked_shl((8 * point) as u32)?;
    (without_point, end, (end - point - 1) as i32)
  } else {
    (word, point, 0)
  };
  let length = end + sign;
  if length > limit as usize {
    return None;
  }
  let last = word.checked_shr((8 * end) as u32)? as u8;
  let incomplete = if quoted {
    last != b'"'
  } else {
    matches!(last, b'.' | b'e' | b'E')
  };
  if incomplete {
    return None;
  }
  if digits_word as u8 == b'0' && point > 1 {
    return None;
  }
  let count = end - usize::from(scale != 0);
  let digits = T::new(false, u128::from(value(digits_word, count)))?;
  let behind = at
    .checked_add(length)?
    .checked_add(2 * usize::from(quoted))?;
  Some((Digits::new(negative, digits, scale), behind))
}

/// Up to eight bytes as a little-endian word. Only the first group and the group across a point can
/// have fewer than eight bytes.
fn little(bytes: &[u8]) -> Option<u64> {
  Some(u64::from_le_bytes(match bytes {
    [] => [0; 8],
    [a] => [*a, 0, 0, 0, 0, 0, 0, 0],
    [a, b] => [*a, *b, 0, 0, 0, 0, 0, 0],
    [a, b, c] => [*a, *b, *c, 0, 0, 0, 0, 0],
    [a, b, c, d] => [*a, *b, *c, *d, 0, 0, 0, 0],
    [a, b, c, d, e] => [*a, *b, *c, *d, *e, 0, 0, 0],
    [a, b, c, d, e, f] => [*a, *b, *c, *d, *e, *f, 0, 0],
    [a, b, c, d, e, f, g] => [*a, *b, *c, *d, *e, *f, *g, 0],
    [a, b, c, d, e, f, g, h] => [*a, *b, *c, *d, *e, *f, *g, *h],
    _ => return None,
  }))
}

/// One group, including a group that crosses from `whole` to `part`.
fn group(whole: &mut &[u8], part: &mut &[u8], length: usize) -> Option<u64> {
  if length == 0 || length > 8 {
    return None;
  }
  let before = length.min(whole.len());
  let (left, rest) = (*whole).split_at_checked(before)?;
  *whole = rest;
  let (right, rest) = (*part).split_at_checked(length.checked_sub(before)?)?;
  *part = rest;
  let low = little(left)?;
  let word = if before == 8 {
    low
  } else {
    low | little(right)?.checked_shl((8 * before) as u32)?
  };
  let shift = 8 * 8usize.checked_sub(length)?;
  let values = (word ^ ZEROES as u64).checked_shl(shift as u32)?;
  Some(eight(values))
}

/// The digits of `whole` and `part`, one behind the other, as a number. `None` if it is above
/// `u128::MAX`.
fn magnitude(mut whole: &[u8], mut part: &[u8]) -> Option<u128> {
  if let Some(first) = whole.iter().position(|&digit| digit != b'0') {
    whole = whole.get(first..)?;
  } else {
    whole = &[];
    let first = part
      .iter()
      .position(|&digit| digit != b'0')
      .unwrap_or(part.len());
    part = part.get(first..)?;
  }
  let length = whole.len().checked_add(part.len())?;
  if length > 39 {
    return None;
  }
  if length == 0 {
    return Some(0);
  }
  let count = match length % 8 {
    0 => 8,
    other => other,
  };
  let mut left = length.checked_sub(count)?;
  let first = group(&mut whole, &mut part, count)?;
  if length <= 19 {
    let mut value = first;
    while left != 0 {
      value = value
        .wrapping_mul(100_000_000)
        .wrapping_add(group(&mut whole, &mut part, 8)?);
      left = left.checked_sub(8)?;
    }
    return Some(u128::from(value));
  }
  let mut value = u128::from(first);
  while left != 0 {
    let digits = u128::from(group(&mut whole, &mut part, 8)?);
    value = if length == 39 && left == 8 {
      value.checked_mul(100_000_000)?.checked_add(digits)?
    } else {
      value.wrapping_mul(100_000_000).wrapping_add(digits)
    };
    left = left.checked_sub(8)?;
  }
  Some(value)
}

/// The power behind an `e`. `None` if it is beyond 64 bits.
fn power(bytes: &[u8]) -> Option<i128> {
  let (negative, digits) = match bytes.split_first() {
    Some((b'-', digits)) => (true, digits),
    Some((b'+', digits)) => (false, digits),
    _ => (false, bytes),
  };
  let power = digits.iter().try_fold(0u64, |power, digit| {
    power.checked_mul(10)?.checked_add(u64::from(digit & 0xF))
  })?;
  let power = i128::from(power);
  Some(if negative { -power } else { power })
}

impl Number {
  fn is_negative(self, bytes: &[u8]) -> bool {
    bytes.get(self.start) == Some(&b'-')
  }

  /// The digits in front of the point.
  fn whole(self, bytes: &[u8]) -> &[u8] {
    let first = self.start + usize::from(self.is_negative(bytes));
    bytes.get(first..self.whole).unwrap_or_default()
  }

  /// Whether it is written without a point and without a power.
  pub(crate) const fn is_integer(self) -> bool {
    self.whole == self.end
  }

  /// `None` if `T` does not have it.
  pub(crate) fn to_int<T: Int>(self, bytes: &[u8]) -> Option<T> {
    T::new(self.is_negative(bytes), magnitude(self.whole(bytes), &[])?)
  }

  /// `None` if `T` does not have the digits, or `i32` does not have the scale. The scale has to have
  /// a negative as well, so `i32::MIN` is none.
  pub(crate) fn to_digits<T: Unsigned>(self, bytes: &[u8]) -> Option<Digits<T>> {
    let part = bytes.get(self.whole + 1..self.part).unwrap_or_default();
    let power = match bytes.get(self.part + 1..self.end) {
      Some(bytes) => power(bytes)?,
      None => 0,
    };
    let scale = i32::try_from(part.len() as i128 - power).ok()?;
    scale.checked_neg()?;
    let mag = magnitude(self.whole(bytes), part)?;
    let digits = T::new(false, mag)?;
    Some(Digits::new(
      self.is_negative(bytes) && mag != 0,
      digits,
      scale,
    ))
  }
}

#[cfg(test)]
mod tests;
