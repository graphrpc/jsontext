use core::{fmt, mem::MaybeUninit};

use memspan::StrRoom;

#[cfg(debug_assertions)]
use crate::template::Balance;
use crate::{Checked, Digits, Int, Unsigned, escape};

/// The value did not fit. Nothing of it was added to the written text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

impl fmt::Display for Full {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("the JSON value does not fit")
  }
}

impl core::error::Error for Full {}

/// Writes one JSON value into a caller's buffer.
///
/// Constant syntax goes through [`raw`](Self::raw), and values through the other methods.
/// A method returning [`Full`] leaves the written text unchanged. [`text_part`](Self::text_part)
/// instead writes as many whole characters as fit inside an already open JSON string.
///
/// In debug builds, a misplaced part or value, and a [`finish`](Self::finish) before the value is
/// complete, panic; this check follows at most 64 open brackets and stops once a 65th opens. A
/// constant template can also be checked by [`is_template`](crate::is_template).
///
/// ```
/// use core::mem::MaybeUninit;
/// use jsontext::{Full, Writer};
///
/// let mut bytes = [MaybeUninit::uninit(); 64];
/// let mut out = Writer::new(&mut bytes);
/// out.raw(r#"{"name":"#)?;
/// out.text("rain\ngauge")?;
/// out.raw(",\"count\":")?;
/// out.int(3u64)?;
/// out.raw("}")?;
/// assert_eq!(out.finish(), r#"{"name":"rain\ngauge","count":3}"#);
/// # Ok::<(), Full>(())
/// ```
pub struct Writer<'b> {
  room: StrRoom<'b>,
  #[cfg(debug_assertions)]
  balance: Balance,
}

impl<'b> Writer<'b> {
  /// The longest spelling of a `u64`.
  pub const U64_MAX_LEN: usize = 20;
  /// The longest spelling of an `i64`.
  pub const I64_MAX_LEN: usize = 20;
  /// The longest spelling of a `u128`.
  pub const U128_MAX_LEN: usize = 39;
  /// The longest spelling of an `i128`.
  pub const I128_MAX_LEN: usize = 40;
  /// The longest spelling of `Digits<u64>`.
  pub const DIGITS_U64_MAX_LEN: usize = 43;
  /// The longest spelling of `Digits<u128>`.
  pub const DIGITS_U128_MAX_LEN: usize = 52;
  /// The longest spelling of a boolean.
  pub const BOOL_MAX_LEN: usize = 5;
  /// The length of `null`.
  pub const NULL_LEN: usize = 4;
  /// The longest quoted spelling of a `u64`.
  pub const QUOTED_U64_MAX_LEN: usize = Self::U64_MAX_LEN + 2;
  /// The longest quoted spelling of an `i64`.
  pub const QUOTED_I64_MAX_LEN: usize = Self::I64_MAX_LEN + 2;
  /// The longest quoted spelling of a `u128`.
  pub const QUOTED_U128_MAX_LEN: usize = Self::U128_MAX_LEN + 2;
  /// The longest quoted spelling of an `i128`.
  pub const QUOTED_I128_MAX_LEN: usize = Self::I128_MAX_LEN + 2;
  /// The longest quoted spelling of `Digits<u64>`.
  pub const QUOTED_DIGITS_U64_MAX_LEN: usize = Self::DIGITS_U64_MAX_LEN + 2;
  /// The longest quoted spelling of `Digits<u128>`.
  pub const QUOTED_DIGITS_U128_MAX_LEN: usize = Self::DIGITS_U128_MAX_LEN + 2;

  /// The maximum length of a quoted text of `bytes` bytes, saturating at `usize::MAX`.
  #[inline]
  pub const fn max_text_len(bytes: usize) -> usize {
    bytes.saturating_mul(6).saturating_add(2)
  }

  /// Starts with an empty buffer.
  #[inline]
  pub const fn new(room: &'b mut [MaybeUninit<u8>]) -> Self {
    Self {
      room: StrRoom::new(room),
      #[cfg(debug_assertions)]
      balance: Balance::new(),
    }
  }

  /// The number of bytes written.
  #[inline]
  pub const fn len(&self) -> usize {
    self.room.len()
  }

  /// Whether nothing has been written.
  #[inline]
  pub const fn is_empty(&self) -> bool {
    self.room.is_empty()
  }

  /// How many more bytes fit.
  #[inline]
  pub const fn spare(&self) -> usize {
    self.room.spare()
  }

  /// Adds a constant part of a JSON template.
  ///
  /// The `'static` requirement keeps message text out of this door.
  ///
  /// ```compile_fail
  /// use core::mem::MaybeUninit;
  /// use jsontext::Writer;
  /// let mut bytes = [MaybeUninit::uninit(); 16];
  /// let mut writer = Writer::new(&mut bytes);
  /// let dynamic = String::from("null");
  /// writer.raw(&dynamic).unwrap();
  /// ```
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the whole part does not fit.
  pub fn raw(&mut self, json: &'static str) -> Result<(), Full> {
    if !self.room.push(json) {
      return Err(Full);
    }
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.raw(json), "invalid JSON template part");
    Ok(())
  }

  /// Adds an already checked JSON value, preserving its spelling.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the value does not fit.
  pub fn value(&mut self, value: Checked<'_>) -> Result<(), Full> {
    let text = value.as_str();
    self.write_value(text.starts_with('"'), |room| room.push(text))
  }

  /// Adds a quoted and escaped text, as a value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the whole quoted text does not fit.
  pub fn text(&mut self, text: &str) -> Result<(), Full> {
    self.write_value(true, |room| {
      room.push("\"") && escape::write(room, text) == text.len() && room.push("\"")
    })
  }

  /// Adds escaped text without quotes inside an open JSON string.
  ///
  /// Returns the number of input bytes consumed; the last character and its escape are either
  /// written whole or not at all.
  pub fn text_part(&mut self, text: &str) -> usize {
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.inside(), "text part outside a JSON string");
    escape::write(&mut self.room, text)
  }

  /// Adds an integer as a JSON number.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the number does not fit.
  pub fn int<T: Int>(&mut self, value: T) -> Result<(), Full> {
    let mut buffer = itoa::Buffer::new();
    let text = buffer.format(value);
    self.write_value(false, |room| room.push(text))
  }

  /// Adds an integer between quotes, as a text value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the quoted number does not fit.
  pub fn quoted_int<T: Int>(&mut self, value: T) -> Result<(), Full> {
    let mut buffer = itoa::Buffer::new();
    let text = buffer.format(value);
    self.write_value(true, |room| {
      room.push("\"") && room.push(text) && room.push("\"")
    })
  }

  /// Adds an exact decimal as a JSON number.
  ///
  /// Scales from zero through 40 use a decimal point when needed; other scales use a power of ten.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the number does not fit.
  pub fn digits<T: Unsigned>(&mut self, value: Digits<T>) -> Result<(), Full> {
    self.write_value(false, |room| decimal(room, value))
  }

  /// Adds an exact decimal between quotes, as a text value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the quoted number does not fit.
  pub fn quoted_digits<T: Unsigned>(&mut self, value: Digits<T>) -> Result<(), Full> {
    self.write_value(true, |room| {
      room.push("\"") && decimal(room, value) && room.push("\"")
    })
  }

  /// Adds `true` or `false`.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the value does not fit.
  pub fn bool(&mut self, value: bool) -> Result<(), Full> {
    self.write_value(false, |room| {
      room.push(if value { "true" } else { "false" })
    })
  }

  /// Adds `null`.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the value does not fit.
  pub fn null(&mut self) -> Result<(), Full> {
    self.write_value(false, |room| room.push("null"))
  }

  /// Finishes the value and returns the written text.
  pub fn finish(self) -> &'b mut str {
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.is_whole(), "incomplete JSON value");
    self.room.into_parts().0
  }

  fn write_value(
    &mut self,
    string: bool,
    write: impl FnOnce(&mut StrRoom<'_>) -> bool,
  ) -> Result<(), Full> {
    let before = self.room.len();
    if !write(&mut self.room) {
      let _ = self.room.truncate(before);
      return Err(Full);
    }
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.value(string), "JSON value in the wrong place");
    #[cfg(not(debug_assertions))]
    let _ = string;
    Ok(())
  }
}

fn decimal<T: Unsigned>(room: &mut StrRoom<'_>, value: Digits<T>) -> bool {
  let mut buffer = itoa::Buffer::new();
  let digits = buffer.format(value.digits());
  if value.is_negative() && !room.push("-") {
    return false;
  }
  let scale = value.scale();
  if !(0..=40).contains(&scale) {
    let mut power = itoa::Buffer::new();
    return room.push(digits) && room.push("e") && room.push(power.format(-i64::from(scale)));
  }
  let scale = scale as usize;
  if scale == 0 {
    return room.push(digits);
  }
  if scale < digits.len() {
    let split = digits.len() - scale;
    let (Some(whole), Some(fraction)) = (digits.get(..split), digits.get(split..)) else {
      return false;
    };
    return room.push(whole) && room.push(".") && room.push(fraction);
  }
  const ZEROES: &str = "0000000000000000000000000000000000000000";
  let Some(zeroes) = ZEROES.get(..scale - digits.len()) else {
    return false;
  };
  room.push("0.") && room.push(zeroes) && room.push(digits)
}

#[cfg(test)]
mod tests;
