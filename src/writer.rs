use core::fmt;

use memspan::{Room, StrWriter};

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

/// Writes one JSON value into a [`Room`].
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
/// use jsontext::{Full, Room, Writer};
///
/// let mut bytes = [0u8; 64];
/// let mut out = Writer::new(Room::new(&mut bytes));
/// out.raw(r#"{"name":"#)?;
/// out.text("rain\ngauge")?;
/// out.raw(",\"count\":")?;
/// out.int(3u64)?;
/// out.raw("}")?;
/// assert_eq!(out.finish(), r#"{"name":"rain\ngauge","count":3}"#);
/// # Ok::<(), Full>(())
/// ```
pub struct Writer<'b> {
  out: StrWriter<'b>,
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

  /// Starts at the front of the room, with nothing written.
  #[inline]
  pub const fn new(room: &'b mut Room) -> Self {
    Self {
      out: StrWriter::new(room),
      #[cfg(debug_assertions)]
      balance: Balance::new(),
    }
  }

  /// The number of bytes written.
  #[inline]
  pub const fn len(&self) -> usize {
    self.out.len()
  }

  /// Whether nothing has been written.
  #[inline]
  pub const fn is_empty(&self) -> bool {
    self.out.is_empty()
  }

  /// How many more bytes fit.
  #[inline]
  pub const fn spare(&self) -> usize {
    self.out.spare()
  }

  /// Adds a constant part of a JSON template.
  ///
  /// The `'static` requirement keeps message text out of this door.
  ///
  /// ```compile_fail
  /// use jsontext::{Room, Writer};
  /// let mut bytes = [0u8; 16];
  /// let mut writer = Writer::new(Room::new(&mut bytes));
  /// let dynamic = String::from("null");
  /// writer.raw(&dynamic).unwrap();
  /// ```
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the whole part does not fit.
  pub fn raw(&mut self, json: &'static str) -> Result<(), Full> {
    if !self.out.push(json) {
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
    self.write_value(text.starts_with('"'), |out| out.push(text))
  }

  /// Adds a quoted and escaped text, as a value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the whole quoted text does not fit.
  pub fn text(&mut self, text: &str) -> Result<(), Full> {
    self.write_value(true, |out| {
      out.push("\"") && escape::write(out, text) == text.len() && out.push("\"")
    })
  }

  /// Adds escaped text without quotes inside an open JSON string.
  ///
  /// Returns the number of input bytes consumed; the last character and its escape are either
  /// written whole or not at all.
  pub fn text_part(&mut self, text: &str) -> usize {
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.inside(), "text part outside a JSON string");
    escape::write(&mut self.out, text)
  }

  /// Adds an integer as a JSON number.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the number does not fit.
  pub fn int<T: Int>(&mut self, value: T) -> Result<(), Full> {
    let mut buffer = itoa::Buffer::new();
    let text = buffer.format(value);
    self.write_value(false, |out| out.push(text))
  }

  /// Adds an integer between quotes, as a text value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the quoted number does not fit.
  pub fn quoted_int<T: Int>(&mut self, value: T) -> Result<(), Full> {
    let mut buffer = itoa::Buffer::new();
    let text = buffer.format(value);
    self.write_value(true, |out| {
      out.push("\"") && out.push(text) && out.push("\"")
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
    self.write_value(false, |out| decimal(out, value))
  }

  /// Adds an exact decimal between quotes, as a text value or an object name.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the quoted number does not fit.
  pub fn quoted_digits<T: Unsigned>(&mut self, value: Digits<T>) -> Result<(), Full> {
    self.write_value(true, |out| {
      out.push("\"") && decimal(out, value) && out.push("\"")
    })
  }

  /// Adds `true` or `false`.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the value does not fit.
  pub fn bool(&mut self, value: bool) -> Result<(), Full> {
    self.write_value(false, |out| out.push(if value { "true" } else { "false" }))
  }

  /// Adds `null`.
  ///
  /// # Errors
  ///
  /// Returns [`Full`] if the value does not fit.
  pub fn null(&mut self) -> Result<(), Full> {
    self.write_value(false, |out| out.push("null"))
  }

  /// Finishes the value and returns the written text.
  pub fn finish(self) -> &'b mut str {
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.is_whole(), "incomplete JSON value");
    self.out.into_parts().0
  }

  fn write_value(
    &mut self,
    string: bool,
    write: impl FnOnce(&mut StrWriter<'_>) -> bool,
  ) -> Result<(), Full> {
    let before = self.out.len();
    if !write(&mut self.out) {
      let _ = self.out.truncate(before);
      return Err(Full);
    }
    #[cfg(debug_assertions)]
    debug_assert!(self.balance.value(string), "JSON value in the wrong place");
    #[cfg(not(debug_assertions))]
    let _ = string;
    Ok(())
  }
}

fn decimal<T: Unsigned>(out: &mut StrWriter<'_>, value: Digits<T>) -> bool {
  let mut buffer = itoa::Buffer::new();
  let digits = buffer.format(value.digits());
  if value.is_negative() && !out.push("-") {
    return false;
  }
  let scale = value.scale();
  if !(0..=40).contains(&scale) {
    let mut power = itoa::Buffer::new();
    return out.push(digits) && out.push("e") && out.push(power.format(-i64::from(scale)));
  }
  let scale = scale as usize;
  if scale == 0 {
    return out.push(digits);
  }
  if scale < digits.len() {
    let split = digits.len() - scale;
    let (Some(whole), Some(fraction)) = (digits.get(..split), digits.get(split..)) else {
      return false;
    };
    return out.push(whole) && out.push(".") && out.push(fraction);
  }
  const ZEROES: &str = "0000000000000000000000000000000000000000";
  let Some(zeroes) = ZEROES.get(..scale - digits.len()) else {
    return false;
  };
  out.push("0.") && out.push(zeroes) && out.push(digits)
}

#[cfg(test)]
mod tests;
