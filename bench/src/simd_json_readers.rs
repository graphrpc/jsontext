//! Direct `simd-json` tape readers for every benchmark shape and task.
//!
//! Uses `simd_json::fill_tape_padded` with `Buffers` and `Tape` allocations
//! retained across messages. The copy path writes immutable input bytes into a
//! reusable padded scratch buffer once; the no-copy path reads directly from a
//! caller-padded mutable slice.

use std::borrow::Cow;
use std::fmt;

use simd_json::{Buffers, Error as SimdError, INPUT_PADDING, Node, StaticNode, Tape};

use crate::common::{Decimal, NumPairs, Pairs, Str};
use crate::shapes::{
  AllLevels, AllLevelsFew, AllLevelsNum, Answer, AnswerBody, AnswerBodyFew, AnswerFew, EventItem,
  EventItemFew, EventItemNum, Events, EventsFew, EventsNum, FortyBody, FortyBodyFew, FortyBodyNum,
  FortyFew, FortyFields, FortyFieldsNum, LayerItem, LayerItemFew, LayerItemNum, Layers, LayersBody,
  LayersBodyFew, LayersBodyNum, LayersFew, LayersNum, LevelsBody, LevelsBodyFew, LevelsBodyNum,
  LevelsFourFew, Now1, Now1Num, Now3, Now3Num, Now5, Now5Num, Now7, Now7Num, Now10, Now10Num,
  Now21, Now21Num, NowFew, Reading1, Reading1Body, Reading1BodyNum, Reading1Num, Reading3,
  Reading3Body, Reading3BodyNum, Reading3Num, Reading5, Reading5Body, Reading5BodyNum, Reading5Num,
  Reading7, Reading7Body, Reading7BodyNum, Reading7Num, Reading10, Reading10Body, Reading10BodyNum,
  Reading10Num, Reading21, Reading21Body, Reading21BodyNum, Reading21Num, ReadingBodyFew,
  ReadingFew, ReadingItemFew, ReadingList, ReadingListFew, ReadingListNum, RegisterItem,
  RegisterWrap, Request, RequestFew, RequestNum, RequestVars, RequestVarsNum, Stations,
  StationsFew, StationsNum, Update, UpdateFew, UpdateNum,
};

#[derive(Debug)]
pub enum SimdReadError {
  Simd(SimdError),
  Missing,
  Duplicate,
  Shape,
}

impl fmt::Display for SimdReadError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::Simd(e) => write!(f, "{e}"),
      Self::Missing => f.write_str("missing required field"),
      Self::Duplicate => f.write_str("duplicate field"),
      Self::Shape => f.write_str("unexpected container shape"),
    }
  }
}

/// Reusable `simd-json` stage-1/2 buffers and tape vector kept between messages.
pub struct SimdReuse {
  buffers: Buffers,
  tape: Option<Tape<'static>>,
}

impl SimdReuse {
  pub fn new(max_len: usize) -> Self {
    Self {
      buffers: Buffers::new(max_len.max(128)),
      tape: Some(Tape(Vec::with_capacity(max_len / 4 + 16))),
    }
  }
}

#[inline(always)]
pub fn check_padded(
  padded: &mut [u8],
  len: usize,
  reuse: &mut SimdReuse,
) -> Result<usize, SimdError> {
  let mut tape = reuse.tape.take().unwrap_or_else(Tape::null).reset();
  let res = simd_json::fill_tape_padded(padded, len, &mut reuse.buffers, &mut tape);
  reuse.tape = Some(tape.reset());
  res?;
  Ok(len)
}

#[inline(always)]
pub fn check_copy(
  text: &str,
  scratch: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) -> Result<usize, SimdError> {
  let bytes = text.as_bytes();
  let len = bytes.len();
  let needed = len + INPUT_PADDING;
  if scratch.len() < needed {
    scratch.resize(needed, 0);
  }
  scratch[..len].copy_from_slice(bytes);
  check_padded(&mut scratch[..needed], len, reuse)
}

#[inline(always)]
pub fn tape_padded(padded: &mut [u8], len: usize, reuse: &mut SimdReuse) -> Result<u64, SimdError> {
  let mut tape = reuse.tape.take().unwrap_or_else(Tape::null).reset();
  let res = simd_json::fill_tape_padded(padded, len, &mut reuse.buffers, &mut tape);
  let out = res.map(|()| crate::tape::fold_simd_tape(&tape.0));
  reuse.tape = Some(tape.reset());
  out
}

#[inline(always)]
pub fn tape_copy(
  text: &str,
  scratch: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) -> Result<u64, SimdError> {
  let bytes = text.as_bytes();
  let len = bytes.len();
  let needed = len + INPUT_PADDING;
  if scratch.len() < needed {
    scratch.resize(needed, 0);
  }
  scratch[..len].copy_from_slice(bytes);
  tape_padded(&mut scratch[..needed], len, reuse)
}

#[inline(always)]
pub fn with_tape<'a, T, F>(
  padded: &'a mut [u8],
  len: usize,
  reuse: &mut SimdReuse,
  read: F,
) -> Result<T, SimdReadError>
where
  F: FnOnce(&[Node<'a>]) -> Result<T, SimdReadError>,
{
  let mut tape: Tape<'a> = reuse.tape.take().unwrap_or_else(Tape::null).reset();
  if let Err(err) = simd_json::fill_tape_padded(padded, len, &mut reuse.buffers, &mut tape) {
    reuse.tape = Some(tape.reset());
    return Err(SimdReadError::Simd(err));
  }
  let res = read(&tape.0);
  reuse.tape = Some(tape.reset());
  res
}

#[inline(always)]
pub fn with_tape_copy<'a, T, F>(
  text: &str,
  scratch: &'a mut Vec<u8>,
  reuse: &mut SimdReuse,
  read: F,
) -> Result<T, SimdReadError>
where
  F: FnOnce(&[Node<'a>]) -> Result<T, SimdReadError>,
{
  let bytes = text.as_bytes();
  let len = bytes.len();
  let needed = len + INPUT_PADDING;
  if scratch.len() < needed {
    scratch.resize(needed, 0);
  }
  scratch[..len].copy_from_slice(bytes);
  with_tape(&mut scratch[..needed], len, reuse, read)
}

#[inline(always)]
fn once<T>(slot: Option<T>, val: T) -> Result<Option<T>, SimdReadError> {
  if slot.is_some() {
    Err(SimdReadError::Duplicate)
  } else {
    Ok(Some(val))
  }
}

#[inline(always)]
fn need<T>(slot: Option<T>) -> Result<T, SimdReadError> {
  slot.ok_or(SimdReadError::Missing)
}

struct TapeReader<'t, 'a> {
  nodes: &'t [Node<'a>],
  idx: usize,
}

impl<'t, 'a> TapeReader<'t, 'a> {
  #[inline(always)]
  fn new(nodes: &'t [Node<'a>]) -> Self {
    Self { nodes, idx: 0 }
  }

  #[inline(always)]
  fn next_node(&mut self) -> Result<Node<'a>, SimdReadError> {
    let node = *self.nodes.get(self.idx).ok_or(SimdReadError::Shape)?;
    self.idx += 1;
    Ok(node)
  }

  #[inline(always)]
  fn end(&self) -> Result<(), SimdReadError> {
    if self.idx == self.nodes.len() {
      Ok(())
    } else {
      Err(SimdReadError::Shape)
    }
  }

  #[inline(always)]
  fn enter_object(&mut self) -> Result<(usize, usize), SimdReadError> {
    match self.next_node()? {
      Node::Object { len, count } => Ok((len, self.idx + count)),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn enter_array(&mut self) -> Result<(usize, usize), SimdReadError> {
    match self.next_node()? {
      Node::Array { len, count } => Ok((len, self.idx + count)),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn key(&mut self) -> Result<&'a str, SimdReadError> {
    match self.next_node()? {
      Node::String(s) => Ok(s),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn text(&mut self) -> Result<Str<'a>, SimdReadError> {
    match self.next_node()? {
      Node::String(s) => Ok(Str(Cow::Borrowed(s))),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn dec(&mut self) -> Result<Decimal, SimdReadError> {
    match self.next_node()? {
      Node::String(s) => Decimal::parse_plain(s).ok_or(SimdReadError::Shape),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn u64(&mut self) -> Result<u64, SimdReadError> {
    match self.next_node()? {
      Node::Static(StaticNode::U64(n)) => Ok(n),
      Node::Static(StaticNode::I64(n)) => u64::try_from(n).map_err(|_| SimdReadError::Shape),
      _ => Err(SimdReadError::Shape),
    }
  }

  #[inline(always)]
  fn skip(&mut self) -> Result<(), SimdReadError> {
    match self.next_node()? {
      Node::Object { count, .. } | Node::Array { count, .. } => {
        self.idx += count;
        Ok(())
      }
      Node::String(_) | Node::Static(_) => Ok(()),
    }
  }

  #[inline(always)]
  fn leave(&mut self, end: usize) {
    self.idx = end;
  }

  #[inline(always)]
  fn str_pair(&mut self) -> Result<[Str<'a>; 2], SimdReadError> {
    let (len, _) = self.enter_array()?;
    if len != 2 {
      return Err(SimdReadError::Shape);
    }
    let a = self.text()?;
    let b = self.text()?;
    Ok([a, b])
  }

  #[inline(always)]
  fn dec_pair(&mut self) -> Result<[Decimal; 2], SimdReadError> {
    let (len, _) = self.enter_array()?;
    if len != 2 {
      return Err(SimdReadError::Shape);
    }
    let a = self.dec()?;
    let b = self.dec()?;
    Ok([a, b])
  }
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 1. answer
// ═══════════════════════════════════════════════════════════════════════════════════════════════

pub fn read_answer<'a>(nodes: &[Node<'a>]) -> Result<Answer<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => {
        let (blen, _) = r.enter_object()?;
        let (mut action, mut sensor) = (None, None);
        for _ in 0..blen {
          match r.key()? {
            "action" => action = once(action, r.text()?)?,
            "sensor" => sensor = once(sensor, r.text()?)?,
            _ => r.skip()?,
          }
        }
        body = once(
          body,
          AnswerBody {
            action: need(action)?,
            sensor: need(sensor)?,
          },
        )?;
      }
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(Answer {
    station: need(station)?,
    body: need(body)?,
  })
}

pub fn read_answer_few<'a>(nodes: &[Node<'a>]) -> Result<AnswerFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let mut sensor = None;
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (body_len, body_end) = r.enter_object()?;
      for _ in 0..body_len {
        if r.key()? == "sensor" {
          sensor = Some(r.text()?);
          r.leave(body_end);
          break;
        }
        r.skip()?;
      }
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(AnswerFew {
    body: AnswerBodyFew {
      sensor: need(sensor)?,
    },
  })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 2. reading & growing readings
// ═══════════════════════════════════════════════════════════════════════════════════════════════

#[inline(always)]
fn read_now_few<'a>(r: &mut TapeReader<'_, 'a>) -> Result<NowFew<'a>, SimdReadError> {
  let (len, end) = r.enter_object()?;
  let (mut dewfall, mut mean_mm) = (None, None);
  let mut remaining = 2u32;
  for _ in 0..len {
    match r.key()? {
      "dewfall" if dewfall.is_none() => {
        dewfall = Some(r.text()?);
        remaining -= 1;
        if remaining == 0 {
          r.leave(end);
          break;
        }
      }
      "meanMm" if mean_mm.is_none() => {
        mean_mm = Some(r.text()?);
        remaining -= 1;
        if remaining == 0 {
          r.leave(end);
          break;
        }
      }
      _ => r.skip()?,
    }
  }
  Ok(NowFew {
    dewfall: need(dewfall)?,
    mean_mm: need(mean_mm)?,
  })
}

pub fn read_reading_few<'a>(nodes: &[Node<'a>]) -> Result<ReadingFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let mut now = None;
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (body_len, body_end) = r.enter_object()?;
      for _ in 0..body_len {
        if r.key()? == "now" {
          now = Some(read_now_few(&mut r)?);
          r.leave(body_end);
          break;
        }
        r.skip()?;
      }
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(ReadingFew {
    body: ReadingBodyFew { now: need(now)? },
  })
}

pub fn read_reading_list_few<'a>(nodes: &[Node<'a>]) -> Result<ReadingListFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (arr_len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(arr_len);
  for _ in 0..arr_len {
    let (obj_len, obj_end) = r.enter_object()?;
    let mut now = None;
    for _ in 0..obj_len {
      if r.key()? == "now" {
        now = Some(read_now_few(&mut r)?);
        r.leave(obj_end);
        break;
      }
      r.skip()?;
    }
    out.push(ReadingItemFew { now: need(now)? });
  }
  r.end()?;
  Ok(ReadingListFew(out))
}

macro_rules! define_now_tape_readers {
  (
    now_str: $now_str:ident,
    now_num: $now_num:ident,
    body_str: $body_str:ident,
    body_num: $body_num:ident,
    read_str: $read_str:ident,
    read_num: $read_num:ident,
    fn_now_str: $fn_now_str:ident,
    fn_now_num: $fn_now_num:ident,
    fn_read_str: $fn_read_str:ident,
    fn_read_num: $fn_read_num:ident,
    fields: [
      $( ($field:ident, $json:literal, $kind:ident) ),+ $(,)?
    ]
  ) => {
    #[inline(always)]
    fn $fn_now_str<'a>(r: &mut TapeReader<'_, 'a>) -> Result<$now_str<'a>, SimdReadError> {
      $( let mut $field = None; )+
      let (len, _) = r.enter_object()?;
      for _ in 0..len {
        match r.key()? {
          $( $json => $field = once($field, define_now_tape_readers!(@read_str $kind, r)?)?, )+
          _ => r.skip()?,
        }
      }
      Ok($now_str {
        $( $field: need($field)?, )+
      })
    }

    #[inline(always)]
    fn $fn_now_num(r: &mut TapeReader<'_, '_>) -> Result<$now_num, SimdReadError> {
      $( let mut $field = None; )+
      let (len, _) = r.enter_object()?;
      for _ in 0..len {
        match r.key()? {
          $( $json => $field = once($field, define_now_tape_readers!(@read_num $kind, r)?)?, )+
          _ => r.skip()?,
        }
      }
      Ok($now_num {
        $( $field: need($field)?, )+
      })
    }

    pub fn $fn_read_str<'a>(nodes: &[Node<'a>]) -> Result<$read_str<'a>, SimdReadError> {
      let mut r = TapeReader::new(nodes);
      let (len, _) = r.enter_object()?;
      let (mut station, mut body) = (None, None);
      for _ in 0..len {
        match r.key()? {
          "station" => station = once(station, r.text()?)?,
          "body" => {
            let (blen, _) = r.enter_object()?;
            let (mut sensor, mut now) = (None, None);
            for _ in 0..blen {
              match r.key()? {
                "sensor" => sensor = once(sensor, r.text()?)?,
                "now" => now = once(now, $fn_now_str(&mut r)?)?,
                _ => r.skip()?,
              }
            }
            body = once(
              body,
              $body_str {
                sensor: need(sensor)?,
                now: need(now)?,
              },
            )?;
          }
          _ => r.skip()?,
        }
      }
      r.end()?;
      Ok($read_str {
        station: need(station)?,
        body: need(body)?,
      })
    }

    pub fn $fn_read_num<'a>(nodes: &[Node<'a>]) -> Result<$read_num<'a>, SimdReadError> {
      let mut r = TapeReader::new(nodes);
      let (len, _) = r.enter_object()?;
      let (mut station, mut body) = (None, None);
      for _ in 0..len {
        match r.key()? {
          "station" => station = once(station, r.text()?)?,
          "body" => {
            let (blen, _) = r.enter_object()?;
            let (mut sensor, mut now) = (None, None);
            for _ in 0..blen {
              match r.key()? {
                "sensor" => sensor = once(sensor, r.text()?)?,
                "now" => now = once(now, $fn_now_num(&mut r)?)?,
                _ => r.skip()?,
              }
            }
            body = once(
              body,
              $body_num {
                sensor: need(sensor)?,
                now: need(now)?,
              },
            )?;
          }
          _ => r.skip()?,
        }
      }
      r.end()?;
      Ok($read_num {
        station: need(station)?,
        body: need(body)?,
      })
    }
  };

  (@read_str scalar, $r:ident) => { $r.text() };
  (@read_str pair, $r:ident) => { $r.str_pair() };
  (@read_num scalar, $r:ident) => { $r.dec() };
  (@read_num pair, $r:ident) => { $r.dec_pair() };
}

define_now_tape_readers!(
  now_str: Now1, now_num: Now1Num,
  body_str: Reading1Body, body_num: Reading1BodyNum,
  read_str: Reading1, read_num: Reading1Num,
  fn_now_str: read_now1, fn_now_num: read_now1_num,
  fn_read_str: read_reading1, fn_read_num: read_reading1_num,
  fields: [
    (mean_mm, "meanMm", scalar),
  ]
);

define_now_tape_readers!(
  now_str: Now3, now_num: Now3Num,
  body_str: Reading3Body, body_num: Reading3BodyNum,
  read_str: Reading3, read_num: Reading3Num,
  fn_now_str: read_now3, fn_now_num: read_now3_num,
  fn_read_str: read_reading3, fn_read_num: read_reading3_num,
  fields: [
    (dewfall, "dewfall", scalar),
    (mean_mm, "meanMm", scalar),
    (mid_mm, "midMm", scalar),
  ]
);

define_now_tape_readers!(
  now_str: Now5, now_num: Now5Num,
  body_str: Reading5Body, body_num: Reading5BodyNum,
  read_str: Reading5, read_num: Reading5Num,
  fn_now_str: read_now5, fn_now_num: read_now5_num,
  fn_read_str: read_reading5, fn_read_num: read_reading5_num,
  fields: [
    (dewfall, "dewfall", scalar),
    (prev_day_mm, "prevDayMm", scalar),
    (gauge_sum, "gaugeSum", scalar),
    (mean_mm, "meanMm", scalar),
    (mid_mm, "midMm", scalar),
  ]
);

define_now_tape_readers!(
  now_str: Now7, now_num: Now7Num,
  body_str: Reading7Body, body_num: Reading7BodyNum,
  read_str: Reading7, read_num: Reading7Num,
  fn_now_str: read_now7, fn_now_num: read_now7_num,
  fn_read_str: read_reading7, fn_read_num: read_reading7_num,
  fields: [
    (dewfall, "dewfall", scalar),
    (soil_moisture, "soilMoisture", scalar),
    (prev_day_mm, "prevDayMm", scalar),
    (seepage, "seepage", scalar),
    (gauge_sum, "gaugeSum", scalar),
    (mean_mm, "meanMm", scalar),
    (mid_mm, "midMm", scalar),
  ]
);

define_now_tape_readers!(
  now_str: Now10, now_num: Now10Num,
  body_str: Reading10Body, body_num: Reading10BodyNum,
  read_str: Reading10, read_num: Reading10Num,
  fn_now_str: read_now10, fn_now_num: read_now10_num,
  fn_read_str: read_reading10, fn_read_num: read_reading10_num,
  fields: [
    (dewfall, "dewfall", scalar),
    (soil_moisture, "soilMoisture", scalar),
    (prev_day_mm, "prevDayMm", scalar),
    (day_runoff, "dayRunoff", scalar),
    (seepage, "seepage", scalar),
    (gauge_sum, "gaugeSum", scalar),
    (mean_mm, "meanMm", scalar),
    (mid_mm, "midMm", scalar),
    (extremes, "extremes_", pair),
    (day_litres, "dayLitres_", scalar),
  ]
);

define_now_tape_readers!(
  now_str: Now21, now_num: Now21Num,
  body_str: Reading21Body, body_num: Reading21BodyNum,
  read_str: Reading21, read_num: Reading21Num,
  fn_now_str: read_now21, fn_now_num: read_now21_num,
  fn_read_str: read_reading21, fn_read_num: read_reading21_num,
  fields: [
    (dewfall, "dewfall", scalar),
    (soil_moisture, "soilMoisture", scalar),
    (prev_day_mm, "prevDayMm", scalar),
    (day_runoff, "dayRunoff", scalar),
    (seepage, "seepage", scalar),
    (gauge_sum, "gaugeSum", scalar),
    (mean_mm, "meanMm", scalar),
    (mid_mm, "midMm", scalar),
    (extremes, "extremes_", pair),
    (day_litres, "dayLitres_", scalar),
    (wind_kph, "windKph", scalar),
    (gust_kph, "gustKph", scalar),
    (humidity, "humidity", scalar),
    (pressure, "pressure", scalar),
    (solar_wm2, "solarWm2", scalar),
    (uv_index, "uvIndex", scalar),
    (rain_rate, "rainRate", scalar),
    (temp_min_c, "tempMinC", scalar),
    (temp_max_c, "tempMaxC", scalar),
    (dew_point_c, "dewPointC", scalar),
    (cloud_pct, "cloudPct", scalar),
  ]
);

pub fn read_reading_list<'a>(nodes: &[Node<'a>]) -> Result<ReadingList<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (arr_len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(arr_len);
  for _ in 0..arr_len {
    let (obj_len, _) = r.enter_object()?;
    let (mut sensor, mut now) = (None, None);
    for _ in 0..obj_len {
      match r.key()? {
        "sensor" => sensor = once(sensor, r.text()?)?,
        "now" => now = once(now, read_now10(&mut r)?)?,
        _ => r.skip()?,
      }
    }
    out.push(Reading10Body {
      sensor: need(sensor)?,
      now: need(now)?,
    });
  }
  r.end()?;
  Ok(ReadingList(out))
}

pub fn read_reading_list_num<'a>(nodes: &[Node<'a>]) -> Result<ReadingListNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (arr_len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(arr_len);
  for _ in 0..arr_len {
    let (obj_len, _) = r.enter_object()?;
    let (mut sensor, mut now) = (None, None);
    for _ in 0..obj_len {
      match r.key()? {
        "sensor" => sensor = once(sensor, r.text()?)?,
        "now" => now = once(now, read_now10_num(&mut r)?)?,
        _ => r.skip()?,
      }
    }
    out.push(Reading10BodyNum {
      sensor: need(sensor)?,
      now: need(now)?,
    });
  }
  r.end()?;
  Ok(ReadingListNum(out))
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 3. update
// ═══════════════════════════════════════════════════════════════════════════════════════════════

#[inline(always)]
fn read_str_pairs<'a>(r: &mut TapeReader<'_, 'a>) -> Result<Vec<[Str<'a>; 2]>, SimdReadError> {
  let (len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(len);
  for _ in 0..len {
    out.push(r.str_pair()?);
  }
  Ok(out)
}

#[inline(always)]
fn read_dec_pairs(r: &mut TapeReader<'_, '_>) -> Result<Vec<[Decimal; 2]>, SimdReadError> {
  let (len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(len);
  for _ in 0..len {
    out.push(r.dec_pair()?);
  }
  Ok(out)
}

pub fn read_update<'a>(nodes: &[Node<'a>]) -> Result<Update<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut k, mut k_ts, mut n, mut p_hi, mut p, mut x, mut y) =
    (None, None, None, None, None, None, None);
  for _ in 0..len {
    match r.key()? {
      "k" => k = once(k, r.text()?)?,
      "K" => k_ts = once(k_ts, r.u64()?)?,
      "n" => n = once(n, r.text()?)?,
      "P" => p_hi = once(p_hi, r.u64()?)?,
      "p" => p = once(p, r.u64()?)?,
      "x" => x = once(x, read_str_pairs(&mut r)?)?,
      "y" => y = once(y, read_str_pairs(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(Update {
    k: need(k)?,
    k_ts: need(k_ts)?,
    n: need(n)?,
    p_hi: need(p_hi)?,
    p: need(p)?,
    x: need(x)?,
    y: need(y)?,
  })
}

pub fn read_update_num<'a>(nodes: &[Node<'a>]) -> Result<UpdateNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut k, mut k_ts, mut n, mut p_hi, mut p, mut x, mut y) =
    (None, None, None, None, None, None, None);
  for _ in 0..len {
    match r.key()? {
      "k" => k = once(k, r.text()?)?,
      "K" => k_ts = once(k_ts, r.u64()?)?,
      "n" => n = once(n, r.text()?)?,
      "P" => p_hi = once(p_hi, r.u64()?)?,
      "p" => p = once(p, r.u64()?)?,
      "x" => x = once(x, read_dec_pairs(&mut r)?)?,
      "y" => y = once(y, read_dec_pairs(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(UpdateNum {
    k: need(k)?,
    k_ts: need(k_ts)?,
    n: need(n)?,
    p_hi: need(p_hi)?,
    p: need(p)?,
    x: need(x)?,
    y: need(y)?,
  })
}

pub fn read_update_few(nodes: &[Node<'_>]) -> Result<UpdateFew, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, end) = r.enter_object()?;
  let mut p = None;
  for _ in 0..len {
    if r.key()? == "p" {
      p = Some(r.u64()?);
      r.leave(end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(UpdateFew { p: need(p)? })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 4. layers
// ═══════════════════════════════════════════════════════════════════════════════════════════════

#[inline(always)]
fn read_layers_matrix<'a>(
  r: &mut TapeReader<'_, 'a>,
) -> Result<Vec<Vec<LayerItem<'a>>>, SimdReadError> {
  let (outer_len, _) = r.enter_array()?;
  let mut outer = Vec::with_capacity(outer_len);
  for _ in 0..outer_len {
    let (inner_len, _) = r.enter_array()?;
    let mut inner = Vec::with_capacity(inner_len);
    for _ in 0..inner_len {
      let (obj_len, _) = r.enter_object()?;
      let (mut cm, mut mm, mut n) = (None, None, None);
      for _ in 0..obj_len {
        match r.key()? {
          "cm" => cm = once(cm, r.text()?)?,
          "mm" => mm = once(mm, r.text()?)?,
          "n" => n = once(n, r.u64()?)?,
          _ => r.skip()?,
        }
      }
      inner.push(LayerItem {
        cm: need(cm)?,
        mm: need(mm)?,
        n: need(n)?,
      });
    }
    outer.push(inner);
  }
  Ok(outer)
}

#[inline(always)]
fn read_layers_matrix_num(
  r: &mut TapeReader<'_, '_>,
) -> Result<Vec<Vec<LayerItemNum>>, SimdReadError> {
  let (outer_len, _) = r.enter_array()?;
  let mut outer = Vec::with_capacity(outer_len);
  for _ in 0..outer_len {
    let (inner_len, _) = r.enter_array()?;
    let mut inner = Vec::with_capacity(inner_len);
    for _ in 0..inner_len {
      let (obj_len, _) = r.enter_object()?;
      let (mut cm, mut mm, mut n) = (None, None, None);
      for _ in 0..obj_len {
        match r.key()? {
          "cm" => cm = once(cm, r.dec()?)?,
          "mm" => mm = once(mm, r.dec()?)?,
          "n" => n = once(n, r.u64()?)?,
          _ => r.skip()?,
        }
      }
      inner.push(LayerItemNum {
        cm: need(cm)?,
        mm: need(mm)?,
        n: need(n)?,
      });
    }
    outer.push(inner);
  }
  Ok(outer)
}

pub fn read_layers<'a>(nodes: &[Node<'a>]) -> Result<Layers<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => {
        let (blen, _) = r.enter_object()?;
        let (mut sensor, mut when, mut layers) = (None, None, None);
        for _ in 0..blen {
          match r.key()? {
            "sensor" => sensor = once(sensor, r.text()?)?,
            "when" => when = once(when, r.u64()?)?,
            "layers" => layers = once(layers, read_layers_matrix(&mut r)?)?,
            _ => r.skip()?,
          }
        }
        body = once(
          body,
          LayersBody {
            sensor: need(sensor)?,
            when: need(when)?,
            layers: need(layers)?,
          },
        )?;
      }
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(Layers {
    station: need(station)?,
    body: need(body)?,
  })
}

pub fn read_layers_num<'a>(nodes: &[Node<'a>]) -> Result<LayersNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => {
        let (blen, _) = r.enter_object()?;
        let (mut sensor, mut when, mut layers) = (None, None, None);
        for _ in 0..blen {
          match r.key()? {
            "sensor" => sensor = once(sensor, r.text()?)?,
            "when" => when = once(when, r.u64()?)?,
            "layers" => layers = once(layers, read_layers_matrix_num(&mut r)?)?,
            _ => r.skip()?,
          }
        }
        body = once(
          body,
          LayersBodyNum {
            sensor: need(sensor)?,
            when: need(when)?,
            layers: need(layers)?,
          },
        )?;
      }
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(LayersNum {
    station: need(station)?,
    body: need(body)?,
  })
}

pub fn read_layers_few<'a>(nodes: &[Node<'a>]) -> Result<LayersFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let mut layers_out = None;
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (body_len, body_end) = r.enter_object()?;
      for _ in 0..body_len {
        if r.key()? == "layers" {
          let (mat_len, _) = r.enter_array()?;
          let mut outer = Vec::with_capacity(mat_len);
          for _ in 0..mat_len {
            let (row_len, _) = r.enter_array()?;
            let mut inner = Vec::with_capacity(row_len);
            for _ in 0..row_len {
              let (item_len, item_end) = r.enter_object()?;
              let mut cm = None;
              for _ in 0..item_len {
                if r.key()? == "cm" {
                  cm = Some(r.text()?);
                  r.leave(item_end);
                  break;
                }
                r.skip()?;
              }
              inner.push(LayerItemFew { cm: need(cm)? });
            }
            outer.push(inner);
          }
          layers_out = Some(outer);
          r.leave(body_end);
          break;
        }
        r.skip()?;
      }
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(LayersFew {
    body: LayersBodyFew {
      layers: need(layers_out)?,
    },
  })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 5. forty-fields
// ═══════════════════════════════════════════════════════════════════════════════════════════════

macro_rules! define_forty_tape_readers {
  ( $( ($field:ident, $json:literal, $kind:ident) ),+ $(,)? ) => {
    #[inline(always)]
    fn read_forty_body<'a>(r: &mut TapeReader<'_, 'a>) -> Result<FortyBody<'a>, SimdReadError> {
      $( let mut $field = None; )+
      let (len, _) = r.enter_object()?;
      for _ in 0..len {
        match r.key()? {
          $( $json => $field = once($field, define_forty_tape_readers!(@read_str $kind, r)?)?, )+
          _ => r.skip()?,
        }
      }
      Ok(FortyBody { $( $field: need($field)?, )+ })
    }

    #[inline(always)]
    fn read_forty_body_num(r: &mut TapeReader<'_, '_>) -> Result<FortyBodyNum, SimdReadError> {
      $( let mut $field = None; )+
      let (len, _) = r.enter_object()?;
      for _ in 0..len {
        match r.key()? {
          $( $json => $field = once($field, define_forty_tape_readers!(@read_num $kind, r)?)?, )+
          _ => r.skip()?,
        }
      }
      Ok(FortyBodyNum { $( $field: need($field)?, )+ })
    }
  };

  (@read_str int, $r:ident) => { $r.u64() };
  (@read_str dec, $r:ident) => { $r.text() };
  (@read_num int, $r:ident) => { $r.u64() };
  (@read_num dec, $r:ident) => { $r.dec() };
}

define_forty_tape_readers!(
  (f00, "f00Rate", int),
  (f01, "f01", dec),
  (f02, "f02Rate", int),
  (f03, "f03", dec),
  (f04, "f04", int),
  (f05, "f05Average24", dec),
  (f06, "f06Mm", int),
  (f07, "f07", dec),
  (f08, "f08", int),
  (f09, "f09Mm", dec),
  (f10, "f10", int),
  (f11, "f11Mm", dec),
  (f12, "f12", int),
  (f13, "f13", dec),
  (f14, "f14Mm", int),
  (f15, "f15Average24", dec),
  (f16, "f16Average24", int),
  (f17, "f17Mm", dec),
  (f18, "f18Mm", int),
  (f19, "f19Rate", dec),
  (f20, "f20Rate", int),
  (f21, "f21", dec),
  (f22, "f22Mm", int),
  (f23, "f23Average24", dec),
  (f24, "f24", int),
  (f25, "f25Rate", dec),
  (f26, "f26Average24", int),
  (f27, "f27", dec),
  (f28, "f28", int),
  (f29, "f29Average24", dec),
  (f30, "f30Rate", int),
  (f31, "f31Rate", dec),
  (f32, "f32Average24", int),
  (f33, "f33Rate", dec),
  (f34, "f34Average24", int),
  (f35, "f35Mm", dec),
  (f36, "f36Rate", int),
  (f37, "f37Average24", dec),
  (f38, "f38Average24", int),
  (f39, "f39Average24", dec),
);

pub fn read_forty<'a>(nodes: &[Node<'a>]) -> Result<FortyFields<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut kind, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "kind" => kind = once(kind, r.text()?)?,
      "body" => body = once(body, read_forty_body(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(FortyFields {
    kind: need(kind)?,
    body: need(body)?,
  })
}

pub fn read_forty_num<'a>(nodes: &[Node<'a>]) -> Result<FortyFieldsNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut kind, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "kind" => kind = once(kind, r.text()?)?,
      "body" => body = once(body, read_forty_body_num(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(FortyFieldsNum {
    kind: need(kind)?,
    body: need(body)?,
  })
}

pub fn read_forty_few<'a>(nodes: &[Node<'a>]) -> Result<FortyFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let (mut f05, mut f15, mut f25, mut f35) = (None, None, None, None);
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (body_len, body_end) = r.enter_object()?;
      let mut remaining = 4u32;
      for _ in 0..body_len {
        match r.key()? {
          "f05Average24" if f05.is_none() => {
            f05 = Some(r.text()?);
            remaining -= 1;
            if remaining == 0 {
              r.leave(body_end);
              break;
            }
          }
          "f15Average24" if f15.is_none() => {
            f15 = Some(r.text()?);
            remaining -= 1;
            if remaining == 0 {
              r.leave(body_end);
              break;
            }
          }
          "f25Rate" if f25.is_none() => {
            f25 = Some(r.text()?);
            remaining -= 1;
            if remaining == 0 {
              r.leave(body_end);
              break;
            }
          }
          "f35Mm" if f35.is_none() => {
            f35 = Some(r.text()?);
            remaining -= 1;
            if remaining == 0 {
              r.leave(body_end);
              break;
            }
          }
          _ => r.skip()?,
        }
      }
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(FortyFew {
    body: FortyBodyFew {
      f05: need(f05)?,
      f15: need(f15)?,
      f25: need(f25)?,
      f35: need(f35)?,
    },
  })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 6. events
// ═══════════════════════════════════════════════════════════════════════════════════════════════

#[inline(always)]
fn read_events_vec<'a>(r: &mut TapeReader<'_, 'a>) -> Result<Vec<EventItem<'a>>, SimdReadError> {
  let (arr_len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(arr_len);
  for _ in 0..arr_len {
    let (obj_len, _) = r.enter_object()?;
    let (mut sensor, mut from, mut cm, mut mm, mut when, mut seal, mut num) =
      (None, None, None, None, None, None, None);
    for _ in 0..obj_len {
      match r.key()? {
        "sensor" => sensor = once(sensor, r.text()?)?,
        "from" => from = once(from, r.text()?)?,
        "cm" => cm = once(cm, r.text()?)?,
        "mm" => mm = once(mm, r.text()?)?,
        "when" => when = once(when, r.u64()?)?,
        "seal" => seal = once(seal, r.text()?)?,
        "num" => num = once(num, r.u64()?)?,
        _ => r.skip()?,
      }
    }
    out.push(EventItem {
      sensor: need(sensor)?,
      from: need(from)?,
      cm: need(cm)?,
      mm: need(mm)?,
      when: need(when)?,
      seal: need(seal)?,
      num: need(num)?,
    });
  }
  Ok(out)
}

#[inline(always)]
fn read_events_vec_num<'a>(
  r: &mut TapeReader<'_, 'a>,
) -> Result<Vec<EventItemNum<'a>>, SimdReadError> {
  let (arr_len, _) = r.enter_array()?;
  let mut out = Vec::with_capacity(arr_len);
  for _ in 0..arr_len {
    let (obj_len, _) = r.enter_object()?;
    let (mut sensor, mut from, mut cm, mut mm, mut when, mut seal, mut num) =
      (None, None, None, None, None, None, None);
    for _ in 0..obj_len {
      match r.key()? {
        "sensor" => sensor = once(sensor, r.text()?)?,
        "from" => from = once(from, r.text()?)?,
        "cm" => cm = once(cm, r.dec()?)?,
        "mm" => mm = once(mm, r.dec()?)?,
        "when" => when = once(when, r.u64()?)?,
        "seal" => seal = once(seal, r.text()?)?,
        "num" => num = once(num, r.u64()?)?,
        _ => r.skip()?,
      }
    }
    out.push(EventItemNum {
      sensor: need(sensor)?,
      from: need(from)?,
      cm: need(cm)?,
      mm: need(mm)?,
      when: need(when)?,
      seal: need(seal)?,
      num: need(num)?,
    });
  }
  Ok(out)
}

pub fn read_events<'a>(nodes: &[Node<'a>]) -> Result<Events<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => body = once(body, read_events_vec(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(Events {
    station: need(station)?,
    body: need(body)?,
  })
}

pub fn read_events_num<'a>(nodes: &[Node<'a>]) -> Result<EventsNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut body) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => body = once(body, read_events_vec_num(&mut r)?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(EventsNum {
    station: need(station)?,
    body: need(body)?,
  })
}

pub fn read_events_few<'a>(nodes: &[Node<'a>]) -> Result<EventsFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let mut body = None;
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (arr_len, _) = r.enter_array()?;
      let mut out = Vec::with_capacity(arr_len);
      for _ in 0..arr_len {
        let (obj_len, obj_end) = r.enter_object()?;
        let (mut cm, mut mm) = (None, None);
        let mut remaining = 2u32;
        for _ in 0..obj_len {
          match r.key()? {
            "cm" if cm.is_none() => {
              cm = Some(r.text()?);
              remaining -= 1;
              if remaining == 0 {
                r.leave(obj_end);
                break;
              }
            }
            "mm" if mm.is_none() => {
              mm = Some(r.text()?);
              remaining -= 1;
              if remaining == 0 {
                r.leave(obj_end);
                break;
              }
            }
            _ => r.skip()?,
          }
        }
        out.push(EventItemFew {
          cm: need(cm)?,
          mm: need(mm)?,
        });
      }
      body = Some(out);
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(EventsFew { body: need(body)? })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 7. request
// ═══════════════════════════════════════════════════════════════════════════════════════════════

pub fn read_request<'a>(nodes: &[Node<'a>]) -> Result<Request<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut query, mut variables, mut op) = (None, None, None);
  for _ in 0..len {
    match r.key()? {
      "query" => query = once(query, r.text()?)?,
      "variables" => {
        let (vlen, _) = r.enter_object()?;
        let (mut id, mut n) = (None, None);
        for _ in 0..vlen {
          match r.key()? {
            "id" => id = once(id, r.text()?)?,
            "n" => n = once(n, r.u64()?)?,
            _ => r.skip()?,
          }
        }
        variables = once(
          variables,
          RequestVars {
            id: need(id)?,
            n: need(n)?,
          },
        )?;
      }
      "operationName" => op = once(op, r.text()?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(Request {
    query: need(query)?,
    variables: need(variables)?,
    operation_name: need(op)?,
  })
}

pub fn read_request_num<'a>(nodes: &[Node<'a>]) -> Result<RequestNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut query, mut variables, mut op) = (None, None, None);
  for _ in 0..len {
    match r.key()? {
      "query" => query = once(query, r.text()?)?,
      "variables" => {
        let (vlen, _) = r.enter_object()?;
        let (mut id, mut n) = (None, None);
        for _ in 0..vlen {
          match r.key()? {
            "id" => id = once(id, r.dec()?)?,
            "n" => n = once(n, r.u64()?)?,
            _ => r.skip()?,
          }
        }
        variables = once(
          variables,
          RequestVarsNum {
            id: need(id)?,
            n: need(n)?,
          },
        )?;
      }
      "operationName" => op = once(op, r.text()?)?,
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(RequestNum {
    query: need(query)?,
    variables: need(variables)?,
    operation_name: need(op)?,
  })
}

pub fn read_request_few<'a>(nodes: &[Node<'a>]) -> Result<RequestFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, end) = r.enter_object()?;
  let mut op = None;
  for _ in 0..len {
    if r.key()? == "operationName" {
      op = Some(r.text()?);
      r.leave(end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(RequestFew {
    operation_name: need(op)?,
  })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 8. all-levels
// ═══════════════════════════════════════════════════════════════════════════════════════════════

pub fn read_all_levels<'a>(nodes: &[Node<'a>]) -> Result<AllLevels<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut levels) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => {
        let (blen, _) = r.enter_object()?;
        for _ in 0..blen {
          match r.key()? {
            "levels" => {
              let (llen, _) = r.enter_object()?;
              let mut out = Vec::with_capacity(llen);
              for _ in 0..llen {
                let k = r.text()?;
                let v = r.text()?;
                out.push((k, v));
              }
              levels = once(levels, Pairs(out))?;
            }
            _ => r.skip()?,
          }
        }
      }
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(AllLevels {
    station: need(station)?,
    body: LevelsBody {
      levels: need(levels)?,
    },
  })
}

pub fn read_all_levels_num<'a>(nodes: &[Node<'a>]) -> Result<AllLevelsNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_object()?;
  let (mut station, mut levels) = (None, None);
  for _ in 0..len {
    match r.key()? {
      "station" => station = once(station, r.text()?)?,
      "body" => {
        let (blen, _) = r.enter_object()?;
        for _ in 0..blen {
          match r.key()? {
            "levels" => {
              let (llen, _) = r.enter_object()?;
              let mut out = Vec::with_capacity(llen);
              for _ in 0..llen {
                let k = r.text()?;
                let v = r.dec()?;
                out.push((k, v));
              }
              levels = once(levels, NumPairs(out))?;
            }
            _ => r.skip()?,
          }
        }
      }
      _ => r.skip()?,
    }
  }
  r.end()?;
  Ok(AllLevelsNum {
    station: need(station)?,
    body: LevelsBodyNum {
      levels: need(levels)?,
    },
  })
}

pub fn read_all_levels_few<'a>(nodes: &[Node<'a>]) -> Result<AllLevelsFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (outer_len, outer_end) = r.enter_object()?;
  let (mut k0, mut k1, mut k2, mut k3) = (None, None, None, None);
  for _ in 0..outer_len {
    if r.key()? == "body" {
      let (body_len, body_end) = r.enter_object()?;
      for _ in 0..body_len {
        if r.key()? == "levels" {
          let (lvl_len, lvl_end) = r.enter_object()?;
          let mut remaining = 4u32;
          for _ in 0..lvl_len {
            match r.key()? {
              "BY100" if k0.is_none() => {
                k0 = Some(r.text()?);
                remaining -= 1;
                if remaining == 0 {
                  r.leave(lvl_end);
                  break;
                }
              }
              "LCZ325" if k1.is_none() => {
                k1 = Some(r.text()?);
                remaining -= 1;
                if remaining == 0 {
                  r.leave(lvl_end);
                  break;
                }
              }
              "DFRF550" if k2.is_none() => {
                k2 = Some(r.text()?);
                remaining -= 1;
                if remaining == 0 {
                  r.leave(lvl_end);
                  break;
                }
              }
              "TU775" if k3.is_none() => {
                k3 = Some(r.text()?);
                remaining -= 1;
                if remaining == 0 {
                  r.leave(lvl_end);
                  break;
                }
              }
              _ => r.skip()?,
            }
          }
          r.leave(body_end);
          break;
        }
        r.skip()?;
      }
      r.leave(outer_end);
      break;
    }
    r.skip()?;
  }
  r.end()?;
  Ok(AllLevelsFew {
    body: LevelsBodyFew {
      levels: LevelsFourFew {
        k0: need(k0)?,
        k1: need(k1)?,
        k2: need(k2)?,
        k3: need(k3)?,
      },
    },
  })
}

// ═══════════════════════════════════════════════════════════════════════════════════════════════
// 9. stations
// ═══════════════════════════════════════════════════════════════════════════════════════════════

#[inline(always)]
fn read_register_wrap<'a>(r: &mut TapeReader<'_, 'a>) -> Result<RegisterWrap<'a>, SimdReadError> {
  let (len, _) = r.enter_object()?;
  let mut register = None;
  for _ in 0..len {
    match r.key()? {
      "register" => {
        let (arr_len, _) = r.enter_array()?;
        let mut out = Vec::with_capacity(arr_len);
        for _ in 0..arr_len {
          let (obj_len, _) = r.enter_object()?;
          let (mut name, mut elev, mut cnt) = (None, None, None);
          for _ in 0..obj_len {
            match r.key()? {
              "name" => name = once(name, r.text()?)?,
              "elevationM" => elev = once(elev, r.u64()?)?,
              "sensorCount" => cnt = once(cnt, r.u64()?)?,
              _ => r.skip()?,
            }
          }
          out.push(RegisterItem {
            name: need(name)?,
            elevation_m: need(elev)?,
            sensor_count: need(cnt)?,
          });
        }
        register = once(register, out)?;
      }
      _ => r.skip()?,
    }
  }
  Ok(RegisterWrap {
    register: need(register)?,
  })
}

pub fn read_stations<'a>(nodes: &[Node<'a>]) -> Result<Stations<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_array()?;
  if len != 2 {
    return Err(SimdReadError::Shape);
  }
  let reg = read_register_wrap(&mut r)?;
  let (nows_len, _) = r.enter_array()?;
  let mut nows = Vec::with_capacity(nows_len);
  for _ in 0..nows_len {
    nows.push(read_now10(&mut r)?);
  }
  r.end()?;
  Ok(Stations(reg, nows))
}

pub fn read_stations_num<'a>(nodes: &[Node<'a>]) -> Result<StationsNum<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_array()?;
  if len != 2 {
    return Err(SimdReadError::Shape);
  }
  let reg = read_register_wrap(&mut r)?;
  let (nows_len, _) = r.enter_array()?;
  let mut nows = Vec::with_capacity(nows_len);
  for _ in 0..nows_len {
    nows.push(read_now10_num(&mut r)?);
  }
  r.end()?;
  Ok(StationsNum(reg, nows))
}

pub fn read_stations_few<'a>(nodes: &[Node<'a>]) -> Result<StationsFew<'a>, SimdReadError> {
  let mut r = TapeReader::new(nodes);
  let (len, _) = r.enter_array()?;
  if len != 2 {
    return Err(SimdReadError::Shape);
  }
  r.skip()?;
  let (nows_len, _) = r.enter_array()?;
  let mut nows = Vec::with_capacity(nows_len);
  for _ in 0..nows_len {
    nows.push(read_now_few(&mut r)?);
  }
  r.end()?;
  Ok(StationsFew(nows))
}
