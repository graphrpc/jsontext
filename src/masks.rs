//! Context-free masks for the last block looked at by a cursor.

use core::ops::ControlFlow;

use memspan::{Class, ClassSpec, Scanner, Tier, TierKind, WithTier};

use crate::{
  Error, ErrorKind, Kind, Limits,
  exact::{self, Closed, Result},
  inline,
  limits::ANY,
  names::Table,
  scan,
};

type Words = [u64; 3];
const NOWHERE: usize = usize::MAX / 2 + 1;
const ODD: u64 = 0xAAAA_AAAA_AAAA_AAAA;

/// Columns of the tier policy, in the order below.
#[derive(Clone, Copy)]
pub(crate) enum Operation {
  Pass,
  Leave,
  Finish,
  Find,
  Text,
}

// Rows: scalar, SSE2, AVX2, AVX-512, NEON, SIMD128. Each operation can be switched
// independently when its measurements are available. Unknown tiers use bytes.
const POLICY: [[bool; 5]; 6] = [
  [false, false, false, false, false],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
  [true, true, true, true, true],
];

// Scalar, SSE2, AVX2, AVX-512, NEON, SIMD128, Apple NEON. Zero disables text masks.
const TEXT_CUTOFF: [usize; 7] = [0, 0, 0, 0, 0, 0, 0];

#[inline]
fn text_cutoff(tier: Tier) -> usize {
  match tier.kind() {
    TierKind::Scalar => TEXT_CUTOFF[0],
    TierKind::Sse2 => TEXT_CUTOFF[1],
    TierKind::Avx2 => TEXT_CUTOFF[2],
    TierKind::Avx512 => TEXT_CUTOFF[3],
    TierKind::Neon if cfg!(target_vendor = "apple") => TEXT_CUTOFF[6],
    TierKind::Neon => TEXT_CUTOFF[4],
    TierKind::Simd128 => TEXT_CUTOFF[5],
    _ => 64,
  }
}

#[inline]
fn enabled(tier: Tier, operation: Operation) -> bool {
  let row = match tier.kind() {
    TierKind::Scalar => 0,
    TierKind::Sse2 => 1,
    TierKind::Avx2 => 2,
    TierKind::Avx512 => 3,
    TierKind::Neon => 4,
    TierKind::Simd128 => 5,
    _ => return false,
  };
  if matches!(operation, Operation::Text) && text_cutoff(tier) == 0 {
    return false;
  }
  POLICY
    .get(row)
    .and_then(|operations| operations.get(operation as usize))
    .copied()
    .unwrap_or(false)
}

struct Ends;
impl ClassSpec for Ends {
  const CLASS: Class = match Class::new(b"\"\\", &[(0, 0x1f)]) {
    Some(class) => class,
    None => panic!("ordered class"),
  };
}

struct Opens;
impl ClassSpec for Opens {
  const CLASS: Class = match Class::new(b"{[\\", &[]) {
    Some(class) => class,
    None => panic!("ordered class"),
  };
}

struct Closes;
impl ClassSpec for Closes {
  const CLASS: Class = match Class::new(b"}]", &[(0, 0x1f)]) {
    Some(class) => class,
    None => panic!("ordered class"),
  };
}

/// The words do not depend on a string or depth state, so they can be reused.
#[derive(Clone, Copy)]
pub(crate) struct Cache {
  base: usize,
  words: Words,
  #[cfg(test)]
  forced: Option<Option<Tier>>,
}

impl Cache {
  pub(crate) const fn new() -> Self {
    Self {
      base: NOWHERE,
      words: [0; 3],
      #[cfg(test)]
      forced: None,
    }
  }

  #[cfg(test)]
  pub(crate) fn force_tier(&mut self, tier: Option<Tier>) {
    self.forced = Some(tier);
  }

  #[inline]
  fn tier(&self, bytes: &[u8], operation: Operation) -> Option<Tier> {
    if bytes.len() < 64 {
      return None;
    }
    #[cfg(test)]
    if let Some(forced) = self.forced {
      return forced;
    }
    let tier = Tier::current();
    enabled(tier, operation).then_some(tier)
  }

  #[inline]
  fn text_worth_masking(&self, bytes: &[u8], at: usize, cutoff: usize) -> bool {
    let start = at.saturating_add(1);
    bytes.len().saturating_sub(start) >= cutoff || self.kept(start).is_some()
  }

  #[inline]
  fn text_tier(&self, bytes: &[u8], at: usize) -> Option<(Tier, usize)> {
    let tier = self.tier(bytes, Operation::Text)?;
    let cutoff = text_cutoff(tier).max(64);
    self
      .text_worth_masking(bytes, at, cutoff)
      .then_some((tier, cutoff))
  }

  #[inline]
  fn kept(&self, at: usize) -> Option<(Words, usize, u64)> {
    if at.wrapping_sub(self.base) < 64 {
      let shift = (at.wrapping_sub(self.base) & 63) as u32;
      Some((self.words, self.base, u64::MAX.wrapping_shl(shift)))
    } else {
      None
    }
  }
}

#[inline(always)]
fn look<S: Scanner>(scan: S, bytes: &[u8], at: usize) -> Option<Words> {
  if let Some(block) = bytes.get(at..).and_then(|rest| rest.first_chunk::<64>()) {
    return Some([
      scan.class_mask::<Ends>(block),
      scan.class_mask::<Opens>(block),
      scan.class_mask::<Closes>(block),
    ]);
  }
  let remaining = bytes.len().checked_sub(at)?;
  if remaining == 0 || remaining >= 64 {
    return None;
  }
  let block = bytes.last_chunk::<64>()?;
  let shift = (64 - remaining) as u32;
  Some([
    scan.class_mask::<Ends>(block).wrapping_shr(shift),
    scan.class_mask::<Opens>(block).wrapping_shr(shift),
    scan.class_mask::<Closes>(block).wrapping_shr(shift),
  ])
}

#[inline(always)]
const fn prefix_xor(mut bits: u64) -> u64 {
  bits ^= bits << 1;
  bits ^= bits << 2;
  bits ^= bits << 4;
  bits ^= bits << 8;
  bits ^= bits << 16;
  bits ^= bits << 32;
  bits
}

struct Derived {
  quote: u64,
  within: u64,
  opens: u64,
  closes: u64,
  back: u64,
  in_string: u64,
  carry: u64,
}

#[inline(always)]
fn derive(words: Words, keep: u64, in_string: u64, mut carry: u64) -> Derived {
  let ends = words[0] & keep;
  let mut opens = words[1] & keep;
  let mut closes = words[2] & keep;
  let back = ends & opens;
  let mut quote = ends & !opens & !closes;
  if (back | carry) != 0 {
    let potential = back & !carry;
    let code = (((potential << 1) | ODD).wrapping_sub(potential)) ^ ODD;
    let taken = code ^ (back | carry);
    carry = (code & back) >> 63;
    quote &= !taken;
    opens &= !taken;
    closes &= !taken;
  }
  let within = prefix_xor(quote) ^ in_string;
  Derived {
    quote,
    within,
    opens: opens & !ends & !within,
    closes: closes & !ends & !within,
    back,
    in_string: ((within as i64) >> 63) as u64,
    carry,
  }
}

#[derive(Clone, Copy)]
enum Step {
  On(u32),
  End(usize),
  Deep(usize),
}

/// Inspect the openings before each close, including those after the last close.
#[inline(always)]
fn step(mut opens: u64, closes: u64, left: u32, most: u32) -> Step {
  let opening = opens.count_ones();
  let closing = closes.count_ones();
  if closing < left && left.saturating_add(opening) <= most {
    return Step::On(left.saturating_add(opening).wrapping_sub(closing));
  }
  let mut seen = 0u32;
  let mut rest = closes;
  loop {
    let low = rest & rest.wrapping_neg();
    let before = (opens & low.wrapping_sub(1)).count_ones();
    let level = left.wrapping_add(before).wrapping_sub(seen);
    if level > most {
      let count = most.saturating_add(seen).saturating_sub(left);
      for _ in 0..count {
        opens &= opens.wrapping_sub(1);
      }
      return Step::Deep(opens.trailing_zeros() as usize);
    }
    if low == 0 {
      return Step::On(level);
    }
    seen = seen.wrapping_add(1);
    if level == 1 {
      return Step::End(low.trailing_zeros() as usize);
    }
    rest ^= low;
  }
}

struct CloseState {
  left: u32,
  most: u32,
  in_string: u64,
  carry: u64,
}

impl CloseState {
  #[inline(always)]
  fn block(&mut self, words: Words, base: usize, keep: u64) -> ControlFlow<Result<usize>> {
    let derived = derive(words, keep, self.in_string, self.carry);
    match step(derived.opens, derived.closes, self.left, self.most) {
      Step::End(bit) => ControlFlow::Break(Ok(base.saturating_add(bit).saturating_add(1))),
      Step::Deep(bit) => ControlFlow::Break(Err(Error::new(
        ErrorKind::TooDeep,
        base.saturating_add(bit),
      ))),
      Step::On(left) => {
        self.left = left;
        self.in_string = derived.in_string;
        self.carry = derived.carry;
        ControlFlow::Continue(())
      }
    }
  }
}

fn close_masks(
  cache: &mut Cache,
  bytes: &[u8],
  mut at: usize,
  left: u32,
  most: u32,
  tier: Tier,
) -> Result<usize> {
  let mut state = CloseState {
    left,
    most,
    in_string: 0,
    carry: 0,
  };
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  if let Some((words, base, keep)) = cache.kept(at) {
    if let ControlFlow::Break(answer) = state.block(words, base, keep) {
      return answer;
    }
    at = base.saturating_add(64);
  }
  struct Walk<'a> {
    cache: &'a mut Cache,
    bytes: &'a [u8],
    at: usize,
    state: CloseState,
  }
  impl WithTier for Walk<'_> {
    type Output = Result<usize>;
    #[inline(always)]
    fn call<S: Scanner>(mut self, scan: S) -> Self::Output {
      while self.at < self.bytes.len() {
        let Some(words) = look(scan, self.bytes, self.at) else {
          break;
        };
        self.cache.base = self.at;
        self.cache.words = words;
        if let ControlFlow::Break(answer) = self.state.block(words, self.at, u64::MAX) {
          return answer;
        }
        self.at = self.at.saturating_add(64);
      }
      Err(exact::end(self.bytes))
    }
  }
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  tier.dispatch(Walk {
    cache,
    bytes,
    at,
    state,
  })
}

pub(crate) fn close(
  cache: &mut Cache,
  bytes: &[u8],
  at: usize,
  left: u32,
  most: u32,
  operation: Operation,
) -> Result<usize> {
  match cache.tier(bytes, operation) {
    Some(tier) => close_masks(cache, bytes, at, left, most, tier),
    None => exact::close(bytes, at, left, most),
  }
}

enum StringStep {
  Done(Closed),
  Next(usize),
}

#[inline(always)]
fn string_block(
  ends: u64,
  keep: u64,
  base: usize,
  bytes: &[u8],
  escaped: &mut bool,
) -> Result<StringStep> {
  let mut marks = ends & keep;
  while marks != 0 {
    let at = base.saturating_add(marks.trailing_zeros() as usize);
    match exact::byte(bytes, at)? {
      b'"' => {
        return Ok(StringStep::Done(Closed {
          end: at,
          escaped: *escaped,
        }));
      }
      b'\\' => {
        *escaped = true;
        let behind = exact::escape(bytes, at)?;
        let shift = behind.saturating_sub(base);
        if shift >= 64 {
          return Ok(StringStep::Next(behind));
        }
        marks &= u64::MAX.wrapping_shl(shift as u32);
      }
      _ => return Err(Error::new(ErrorKind::ControlCharacter, at)),
    }
  }
  Ok(StringStep::Next(base.saturating_add(64)))
}

fn string_masks(
  cache: &mut Cache,
  bytes: &[u8],
  mut at: usize,
  mut escaped: bool,
  tier: Tier,
) -> Result<Closed> {
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  if let Some((words, base, keep)) = cache.kept(at) {
    match string_block(words[0], keep, base, bytes, &mut escaped)? {
      StringStep::Done(closed) => return Ok(closed),
      StringStep::Next(next) => at = next,
    }
  }
  struct Walk<'a> {
    cache: &'a mut Cache,
    bytes: &'a [u8],
    at: usize,
    escaped: bool,
  }
  impl WithTier for Walk<'_> {
    type Output = Result<Closed>;
    #[inline(always)]
    fn call<S: Scanner>(mut self, scan: S) -> Self::Output {
      while self.at < self.bytes.len() {
        let Some(words) = look(scan, self.bytes, self.at) else {
          break;
        };
        self.cache.base = self.at;
        self.cache.words = words;
        match string_block(words[0], u64::MAX, self.at, self.bytes, &mut self.escaped)? {
          StringStep::Done(closed) => return Ok(closed),
          StringStep::Next(next) => self.at = next,
        }
      }
      Err(exact::end(self.bytes))
    }
  }
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  tier.dispatch(Walk {
    cache,
    bytes,
    at,
    escaped,
  })
}

fn text_masks(
  cache: &mut Cache,
  bytes: &[u8],
  at: usize,
  limit: u32,
  tier: Tier,
  cutoff: usize,
) -> Result<Closed> {
  exact::want(bytes, at, Kind::Text)?;
  let start = at.saturating_add(1);
  let closed = if cache.kept(start).is_some() {
    string_masks(cache, bytes, start, false, tier)?
  } else {
    // An escape may begin before the boundary and end beyond it. Validate it in
    // full, then start the mask walk at the first byte not yet judged.
    let boundary = start.saturating_add(cutoff).min(bytes.len());
    let prefix = bytes.get(..boundary).unwrap_or(bytes);
    let mut place = start;
    let mut escaped = false;
    let mut found = None;
    while place < boundary {
      let stop = scan::text(prefix, place);
      if stop >= boundary {
        place = boundary;
        break;
      }
      match exact::byte(bytes, stop)? {
        b'"' => {
          found = Some(Closed { end: stop, escaped });
          break;
        }
        b'\\' => {
          escaped = true;
          place = exact::escape(bytes, stop)?;
        }
        _ => return Err(Error::new(ErrorKind::ControlCharacter, stop)),
      }
    }
    match found {
      Some(closed) => closed,
      None => string_masks(cache, bytes, place, escaped, tier)?,
    }
  };
  exact::keep(
    closed.end.saturating_sub(start),
    limit,
    ErrorKind::TextTooLong,
    at,
  )?;
  Ok(closed)
}

pub(crate) fn text(cache: &mut Cache, bytes: &[u8], at: usize, limit: u32) -> Result<Closed> {
  match cache.text_tier(bytes, at) {
    Some((tier, cutoff)) => text_masks(cache, bytes, at, limit, tier, cutoff),
    None => exact::text(bytes, at, limit),
  }
}

pub(crate) fn key(
  cache: &mut Cache,
  bytes: &[u8],
  at: usize,
  limit: u32,
) -> Result<(Closed, usize)> {
  let Some((tier, cutoff)) = cache.text_tier(bytes, at) else {
    return exact::key(bytes, at, limit);
  };
  let name = text_masks(cache, bytes, at, limit, tier, cutoff)?;
  let colon = scan::blanks(bytes, name.end.saturating_add(1));
  let value = scan::blanks(bytes, exact::expect(bytes, colon, b':')?);
  Ok((name, value))
}

pub(crate) fn name(
  cache: &mut Cache,
  bytes: &[u8],
  at: usize,
  depth: u32,
) -> Result<(Closed, usize)> {
  if depth == 0 || cache.tier(bytes, Operation::Text).is_none() {
    return exact::name(bytes, at, depth);
  }
  key(cache, bytes, at, ANY)
}

pub(crate) fn pass(
  cache: &mut Cache,
  bytes: &[u8],
  at: usize,
  depth: u32,
  limits: Limits,
) -> Result<usize> {
  match exact::kind(bytes, at)? {
    Kind::Object | Kind::Array if cache.tier(bytes, Operation::Pass).is_some() => {
      if depth >= limits.depth() {
        return Err(Error::new(ErrorKind::TooDeep, at));
      }
      close(
        cache,
        bytes,
        at.saturating_add(1),
        1,
        limits.depth() - depth,
        Operation::Pass,
      )
    }
    Kind::Text if cache.tier(bytes, Operation::Text).is_some() => {
      Ok(text(cache, bytes, at, ANY)?.end.saturating_add(1))
    }
    _ => exact::pass(bytes, at, depth, limits),
  }
}

struct FindState {
  left: u32,
  most: u32,
  in_string: u64,
  carry: u64,
  open_at: usize,
  open_back: bool,
}

enum FindStep {
  Found(Option<usize>, usize),
  Next,
}

impl FindState {
  #[inline(always)]
  fn block(
    &mut self,
    words: Words,
    base: usize,
    keep: u64,
    bytes: &[u8],
    names: Table<'_>,
  ) -> Result<FindStep> {
    let d = derive(words, keep, self.in_string, self.carry);
    let step = step(d.opens, d.closes, self.left, self.most);
    let before = match step {
      Step::On(_) => u64::MAX,
      Step::End(bit) | Step::Deep(bit) => 1u64.checked_shl(bit as u32).unwrap_or(0).wrapping_sub(1),
    };
    let mut shut = d.quote & !d.within & before;
    let flat = ((d.opens | d.closes) & before) == 0;
    if self.left == 1 || !flat {
      let starts = d.quote & d.within;
      while shut != 0 {
        let low = shut & shut.wrapping_neg();
        shut ^= low;
        let earlier = low.wrapping_sub(1);
        if !flat {
          let level = self
            .left
            .wrapping_add((d.opens & earlier).count_ones())
            .wrapping_sub((d.closes & earlier).count_ones());
          if level != 1 {
            continue;
          }
        }
        let end = base.saturating_add(low.trailing_zeros() as usize);
        let start = starts & earlier;
        let (open, escaped) = if start != 0 {
          let bit = 63 - start.leading_zeros() as usize;
          (
            base.saturating_add(bit),
            (d.back & earlier).wrapping_shr(bit as u32) != 0,
          )
        } else {
          (self.open_at, self.open_back || (d.back & earlier) != 0)
        };
        if let Some((number, value)) = exact::known(bytes, open, Closed { end, escaped }, names) {
          return Ok(FindStep::Found(Some(number), value));
        }
      }
    }
    match step {
      Step::End(bit) => Ok(FindStep::Found(
        None,
        scan::blanks(bytes, base.saturating_add(bit).saturating_add(1)),
      )),
      Step::Deep(bit) => Err(Error::new(ErrorKind::TooDeep, base.saturating_add(bit))),
      Step::On(left) => {
        self.left = left;
        if d.in_string != 0 {
          let starts = d.quote & d.within;
          let ends = d.quote & !d.within;
          if starts != 0 && starts.leading_zeros() < ends.leading_zeros() {
            let bit = 63 - starts.leading_zeros() as usize;
            self.open_at = base.saturating_add(bit);
            self.open_back = d.back.wrapping_shr(bit as u32) != 0;
          } else {
            self.open_back |= d.back != 0;
          }
        }
        self.in_string = d.in_string;
        self.carry = d.carry;
        Ok(FindStep::Next)
      }
    }
  }
}

#[inline(never)]
fn find_next(
  cache: &mut Cache,
  bytes: &[u8],
  mut at: usize,
  most: u32,
  names: Table<'_>,
  tier: Tier,
) -> Result<(Option<usize>, usize)> {
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  let mut state = FindState {
    left: 1,
    most,
    in_string: 0,
    carry: 0,
    open_at: 0,
    open_back: false,
  };
  if let Some((words, base, keep)) = cache.kept(at) {
    match state.block(words, base, keep, bytes, names)? {
      FindStep::Found(number, value) => return Ok((number, value)),
      FindStep::Next => at = base.saturating_add(64),
    }
  }
  struct Walk<'a, 'n> {
    cache: &'a mut Cache,
    bytes: &'a [u8],
    at: usize,
    state: FindState,
    names: Table<'n>,
  }
  impl WithTier for Walk<'_, '_> {
    type Output = Result<(Option<usize>, usize)>;
    #[inline(always)]
    fn call<S: Scanner>(mut self, scan: S) -> Self::Output {
      while self.at < self.bytes.len() {
        let Some(words) = look(scan, self.bytes, self.at) else {
          break;
        };
        self.cache.base = self.at;
        self.cache.words = words;
        match self
          .state
          .block(words, self.at, u64::MAX, self.bytes, self.names)?
        {
          FindStep::Found(number, value) => return Ok((number, value)),
          FindStep::Next => self.at = self.at.saturating_add(64),
        }
      }
      Err(exact::end(self.bytes))
    }
  }
  if at >= bytes.len() {
    return Err(exact::end(bytes));
  }
  tier.dispatch(Walk {
    cache,
    bytes,
    at,
    state,
    names,
  })
}

#[inline]
pub(crate) fn find(
  cache: &mut Cache,
  bytes: &[u8],
  mut at: usize,
  depth: u32,
  limits: Limits,
  names: Table<'_>,
  wanted: &mut impl FnMut(usize) -> bool,
) -> Result<(Option<usize>, usize)> {
  let Some(tier) = cache.tier(bytes, Operation::Find) else {
    return exact::find(bytes, at, depth, limits, names, wanted);
  };
  let most = limits.depth() - depth + 1;
  loop {
    if let Some(end) = inline::text(bytes, at, ANY)
      && let Some((true, open)) = inline::next(bytes, end.saturating_add(1), true)
      && let Some((end, value)) = inline::key(bytes, open, ANY).or_else(|| {
        if bytes.len().saturating_sub(open) >= 17 {
          return None;
        }
        let (name, value) = exact::key(bytes, open, ANY).ok()?;
        (!name.escaped).then_some((name.end, value))
      })
      && let Some(raw) = bytes.get(open.saturating_add(1)..end)
    {
      if let Some(number) = names.find(raw, false)
        && wanted(number)
      {
        return Ok((Some(number), value));
      }
      at = value;
      continue;
    }
    let (number, value) = find_next(cache, bytes, at, most, names, tier)?;
    match number {
      Some(number) if !wanted(number) => {
        // The name's closing quote, colon and intervening blanks are behind `value`,
        // so the next walk starts outside a string at the same depth.
        at = value;
      }
      _ => return Ok((number, value)),
    }
  }
}

#[cfg(test)]
mod tests;
