//! Non-inlined (`#[inline(never)]`) benchmark entry points.
//!
//! Every entry function starts with `measured_read_` so Valgrind Callgrind's
//! `--toggle-collect='*measured_read_*'` counts instructions for the measured reader alone.

use std::mem::MaybeUninit;

use jsontext::{Checked, Cursor, Error, Limits, Room};
use serde::de::IgnoredAny;

use crate::shapes::{self, ReadError};
use crate::simd_json_readers::{self, SimdReadError, SimdReuse};
use crate::tape::{self, Tape, TapeError};

// ── pass & check

#[inline(never)]
pub fn measured_read_pass_jsontext(text: &str) -> Result<usize, Error> {
  let mut c = Cursor::new(text, Limits::new());
  c.pass()?;
  c.end()?;
  Ok(c.at())
}

#[inline(never)]
pub fn measured_read_check_jsontext(text: &str) -> Result<usize, Error> {
  Ok(Checked::new(text, Limits::new())?.as_str().len())
}

#[inline(never)]
pub fn measured_read_ignored_serde(text: &str) -> Result<usize, serde_json::Error> {
  let _: IgnoredAny = serde_json::from_str(text)?;
  Ok(text.len())
}

#[inline(never)]
pub fn measured_read_ignored_sonic(text: &str) -> Result<usize, sonic_rs::Error> {
  let _: IgnoredAny = sonic_rs::from_str(text)?;
  Ok(text.len())
}

#[inline(never)]
pub fn measured_read_check_simd_copy(
  text: &str,
  scratch: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) -> Result<usize, simd_json::Error> {
  simd_json_readers::check_copy(text, scratch, reuse)
}

#[inline(never)]
pub fn measured_read_check_simd_nocopy(
  padded: &mut [u8],
  len: usize,
  reuse: &mut SimdReuse,
) -> Result<usize, simd_json::Error> {
  simd_json_readers::check_padded(padded, len, reuse)
}

// ── tape

#[inline(never)]
pub fn measured_read_tape_jsontext(text: &str) -> Result<Tape, TapeError> {
  tape::read_jsontext(text, 64)
}

#[inline(never)]
pub fn measured_read_tape_simd_copy(
  text: &str,
  scratch: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) -> Result<u64, simd_json::Error> {
  simd_json_readers::tape_copy(text, scratch, reuse)
}

#[inline(never)]
pub fn measured_read_tape_simd_nocopy(
  padded: &mut [u8],
  len: usize,
  reuse: &mut SimdReuse,
) -> Result<u64, simd_json::Error> {
  simd_json_readers::tape_padded(padded, len, reuse)
}

// ── all-texts, all-by-table, all-numbers

macro_rules! def_all_readers {
  (
    $fn_js_guess:ident,
    $fn_js_table:ident,
    $fn_serde:ident,
    $fn_sonic:ident,
    $ty_mod:ident :: $ty_name:ident,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_js_guess<'a>(
      text: &'a str,
      room: &'a mut [MaybeUninit<u8>],
    ) -> Result<$ty_mod::$ty_name<'a>, ReadError> {
      $rd_mod::$rd_name::<true>(text, Room::uninit(room))
    }

    #[inline(never)]
    pub fn $fn_js_table<'a>(
      text: &'a str,
      room: &'a mut [MaybeUninit<u8>],
    ) -> Result<$ty_mod::$ty_name<'a>, ReadError> {
      $rd_mod::$rd_name::<false>(text, Room::uninit(room))
    }

    #[inline(never)]
    pub fn $fn_serde<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, serde_json::Error> {
      serde_json::from_str(text)
    }

    #[inline(never)]
    pub fn $fn_sonic<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, sonic_rs::Error> {
      sonic_rs::from_str(text)
    }
  };
}

macro_rules! def_num_readers {
  (
    $fn_js:ident,
    $fn_serde:ident,
    $fn_sonic:ident,
    $ty_mod:ident :: $ty_name:ident,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_js<'a>(
      text: &'a str,
      room: &'a mut [MaybeUninit<u8>],
    ) -> Result<$ty_mod::$ty_name<'a>, ReadError> {
      $rd_mod::$rd_name::<true>(text, Room::uninit(room))
    }

    #[inline(never)]
    pub fn $fn_serde<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, serde_json::Error> {
      serde_json::from_str(text)
    }

    #[inline(never)]
    pub fn $fn_sonic<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, sonic_rs::Error> {
      sonic_rs::from_str(text)
    }
  };
}

macro_rules! def_few_readers {
  (
    $fn_js:ident,
    $fn_serde:ident,
    $fn_sonic:ident,
    $ty_mod:ident :: $ty_name:ident,
    $mask_ty:ty,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_js<'a>(
      text: &'a str,
      selected: $mask_ty,
      room: &'a mut [MaybeUninit<u8>],
    ) -> Result<$ty_mod::$ty_name<'a>, ReadError> {
      $rd_mod::$rd_name(text, selected, Room::uninit(room))
    }

    #[inline(never)]
    pub fn $fn_serde<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, serde_json::Error> {
      serde_json::from_str(text)
    }

    #[inline(never)]
    pub fn $fn_sonic<'a>(text: &'a str) -> Result<$ty_mod::$ty_name<'a>, sonic_rs::Error> {
      sonic_rs::from_str(text)
    }
  };
}

macro_rules! def_few_readers_owned {
  (
    $fn_js:ident,
    $fn_serde:ident,
    $fn_sonic:ident,
    $ty:ty,
    $mask_ty:ty,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_js(text: &str, selected: $mask_ty) -> Result<$ty, ReadError> {
      $rd_mod::$rd_name(text, selected)
    }

    #[inline(never)]
    pub fn $fn_serde(text: &str) -> Result<$ty, serde_json::Error> {
      serde_json::from_str(text)
    }

    #[inline(never)]
    pub fn $fn_sonic(text: &str) -> Result<$ty, sonic_rs::Error> {
      sonic_rs::from_str(text)
    }
  };
}

// answer
def_all_readers!(
  measured_read_all_texts_answer_jsontext,
  measured_read_all_by_table_answer_jsontext,
  measured_read_all_texts_answer_serde,
  measured_read_all_texts_answer_sonic,
  shapes::Answer,
  shapes::read_answer
);
def_few_readers!(
  measured_read_few_answer_jsontext,
  measured_read_few_answer_serde,
  measured_read_few_answer_sonic,
  shapes::AnswerFew,
  u64,
  shapes::read_answer_few
);

// reading-73 (Now1)
def_all_readers!(
  measured_read_all_texts_reading1_jsontext,
  measured_read_all_by_table_reading1_jsontext,
  measured_read_all_texts_reading1_serde,
  measured_read_all_texts_reading1_sonic,
  shapes::Reading1,
  shapes::read_reading1
);
def_num_readers!(
  measured_read_all_numbers_reading1_jsontext,
  measured_read_all_numbers_reading1_serde,
  measured_read_all_numbers_reading1_sonic,
  shapes::Reading1Num,
  shapes::read_reading1_num
);

// reading-110 (Now3)
def_all_readers!(
  measured_read_all_texts_reading3_jsontext,
  measured_read_all_by_table_reading3_jsontext,
  measured_read_all_texts_reading3_serde,
  measured_read_all_texts_reading3_sonic,
  shapes::Reading3,
  shapes::read_reading3
);
def_num_readers!(
  measured_read_all_numbers_reading3_jsontext,
  measured_read_all_numbers_reading3_serde,
  measured_read_all_numbers_reading3_sonic,
  shapes::Reading3Num,
  shapes::read_reading3_num
);
def_few_readers!(
  measured_read_few_reading3_jsontext,
  measured_read_few_reading3_serde,
  measured_read_few_reading3_sonic,
  shapes::ReadingFew,
  u64,
  shapes::read_reading_few_now3
);

// reading-150 (Now5)
def_all_readers!(
  measured_read_all_texts_reading5_jsontext,
  measured_read_all_by_table_reading5_jsontext,
  measured_read_all_texts_reading5_serde,
  measured_read_all_texts_reading5_sonic,
  shapes::Reading5,
  shapes::read_reading5
);
def_num_readers!(
  measured_read_all_numbers_reading5_jsontext,
  measured_read_all_numbers_reading5_serde,
  measured_read_all_numbers_reading5_sonic,
  shapes::Reading5Num,
  shapes::read_reading5_num
);
def_few_readers!(
  measured_read_few_reading5_jsontext,
  measured_read_few_reading5_serde,
  measured_read_few_reading5_sonic,
  shapes::ReadingFew,
  u64,
  shapes::read_reading_few_now5
);

// reading-200 (Now7)
def_all_readers!(
  measured_read_all_texts_reading7_jsontext,
  measured_read_all_by_table_reading7_jsontext,
  measured_read_all_texts_reading7_serde,
  measured_read_all_texts_reading7_sonic,
  shapes::Reading7,
  shapes::read_reading7
);
def_num_readers!(
  measured_read_all_numbers_reading7_jsontext,
  measured_read_all_numbers_reading7_serde,
  measured_read_all_numbers_reading7_sonic,
  shapes::Reading7Num,
  shapes::read_reading7_num
);
def_few_readers!(
  measured_read_few_reading7_jsontext,
  measured_read_few_reading7_serde,
  measured_read_few_reading7_sonic,
  shapes::ReadingFew,
  u64,
  shapes::read_reading_few_now7
);

// reading & reading-300-sp (Now10)
def_all_readers!(
  measured_read_all_texts_reading10_jsontext,
  measured_read_all_by_table_reading10_jsontext,
  measured_read_all_texts_reading10_serde,
  measured_read_all_texts_reading10_sonic,
  shapes::Reading10,
  shapes::read_reading10
);
def_num_readers!(
  measured_read_all_numbers_reading10_jsontext,
  measured_read_all_numbers_reading10_serde,
  measured_read_all_numbers_reading10_sonic,
  shapes::Reading10Num,
  shapes::read_reading10_num
);
def_few_readers!(
  measured_read_few_reading10_jsontext,
  measured_read_few_reading10_serde,
  measured_read_few_reading10_sonic,
  shapes::ReadingFew,
  u64,
  shapes::read_reading_few_now10
);

// reading-500 (Now21)
def_all_readers!(
  measured_read_all_texts_reading21_jsontext,
  measured_read_all_by_table_reading21_jsontext,
  measured_read_all_texts_reading21_serde,
  measured_read_all_texts_reading21_sonic,
  shapes::Reading21,
  shapes::read_reading21
);
def_num_readers!(
  measured_read_all_numbers_reading21_jsontext,
  measured_read_all_numbers_reading21_serde,
  measured_read_all_numbers_reading21_sonic,
  shapes::Reading21Num,
  shapes::read_reading21_num
);
def_few_readers!(
  measured_read_few_reading21_jsontext,
  measured_read_few_reading21_serde,
  measured_read_few_reading21_sonic,
  shapes::ReadingFew,
  u64,
  shapes::read_reading_few_now21
);

// reading list (1k, 2.6k, 21k, 66k)
def_all_readers!(
  measured_read_all_texts_reading_list_jsontext,
  measured_read_all_by_table_reading_list_jsontext,
  measured_read_all_texts_reading_list_serde,
  measured_read_all_texts_reading_list_sonic,
  shapes::ReadingList,
  shapes::read_reading_list
);
def_num_readers!(
  measured_read_all_numbers_reading_list_jsontext,
  measured_read_all_numbers_reading_list_serde,
  measured_read_all_numbers_reading_list_sonic,
  shapes::ReadingListNum,
  shapes::read_reading_list_num
);
def_few_readers!(
  measured_read_few_reading_list_jsontext,
  measured_read_few_reading_list_serde,
  measured_read_few_reading_list_sonic,
  shapes::ReadingListFew,
  u64,
  shapes::read_reading_list_few
);

// update
def_all_readers!(
  measured_read_all_texts_update_jsontext,
  measured_read_all_by_table_update_jsontext,
  measured_read_all_texts_update_serde,
  measured_read_all_texts_update_sonic,
  shapes::Update,
  shapes::read_update
);
def_num_readers!(
  measured_read_all_numbers_update_jsontext,
  measured_read_all_numbers_update_serde,
  measured_read_all_numbers_update_sonic,
  shapes::UpdateNum,
  shapes::read_update_num
);
def_few_readers_owned!(
  measured_read_few_update_jsontext,
  measured_read_few_update_serde,
  measured_read_few_update_sonic,
  shapes::UpdateFew,
  u64,
  shapes::read_update_few
);

// layers
def_all_readers!(
  measured_read_all_texts_layers_jsontext,
  measured_read_all_by_table_layers_jsontext,
  measured_read_all_texts_layers_serde,
  measured_read_all_texts_layers_sonic,
  shapes::Layers,
  shapes::read_layers
);
def_num_readers!(
  measured_read_all_numbers_layers_jsontext,
  measured_read_all_numbers_layers_serde,
  measured_read_all_numbers_layers_sonic,
  shapes::LayersNum,
  shapes::read_layers_num
);
def_few_readers!(
  measured_read_few_layers_jsontext,
  measured_read_few_layers_serde,
  measured_read_few_layers_sonic,
  shapes::LayersFew,
  u64,
  shapes::read_layers_few
);

// forty-fields
def_all_readers!(
  measured_read_all_texts_forty_jsontext,
  measured_read_all_by_table_forty_jsontext,
  measured_read_all_texts_forty_serde,
  measured_read_all_texts_forty_sonic,
  shapes::FortyFields,
  shapes::read_forty
);
def_num_readers!(
  measured_read_all_numbers_forty_jsontext,
  measured_read_all_numbers_forty_serde,
  measured_read_all_numbers_forty_sonic,
  shapes::FortyFieldsNum,
  shapes::read_forty_num
);
def_few_readers!(
  measured_read_few_forty_jsontext,
  measured_read_few_forty_serde,
  measured_read_few_forty_sonic,
  shapes::FortyFew,
  u64,
  shapes::read_forty_few
);

// events
def_all_readers!(
  measured_read_all_texts_events_jsontext,
  measured_read_all_by_table_events_jsontext,
  measured_read_all_texts_events_serde,
  measured_read_all_texts_events_sonic,
  shapes::Events,
  shapes::read_events
);
def_num_readers!(
  measured_read_all_numbers_events_jsontext,
  measured_read_all_numbers_events_serde,
  measured_read_all_numbers_events_sonic,
  shapes::EventsNum,
  shapes::read_events_num
);
def_few_readers!(
  measured_read_few_events_jsontext,
  measured_read_few_events_serde,
  measured_read_few_events_sonic,
  shapes::EventsFew,
  u64,
  shapes::read_events_few
);

// request
def_all_readers!(
  measured_read_all_texts_request_jsontext,
  measured_read_all_by_table_request_jsontext,
  measured_read_all_texts_request_serde,
  measured_read_all_texts_request_sonic,
  shapes::Request,
  shapes::read_request
);
def_num_readers!(
  measured_read_all_numbers_request_jsontext,
  measured_read_all_numbers_request_serde,
  measured_read_all_numbers_request_sonic,
  shapes::RequestNum,
  shapes::read_request_num
);
def_few_readers!(
  measured_read_few_request_jsontext,
  measured_read_few_request_serde,
  measured_read_few_request_sonic,
  shapes::RequestFew,
  u64,
  shapes::read_request_few
);

// all-levels (map of 1,100 keys — no all-by-table)
#[inline(never)]
pub fn measured_read_all_texts_levels_jsontext<'a>(
  text: &'a str,
  room: &'a mut [MaybeUninit<u8>],
) -> Result<shapes::AllLevels<'a>, ReadError> {
  shapes::read_all_levels(text, Room::uninit(room))
}

#[inline(never)]
pub fn measured_read_all_texts_levels_serde<'a>(
  text: &'a str,
) -> Result<shapes::AllLevels<'a>, serde_json::Error> {
  serde_json::from_str(text)
}

#[inline(never)]
pub fn measured_read_all_texts_levels_sonic<'a>(
  text: &'a str,
) -> Result<shapes::AllLevels<'a>, sonic_rs::Error> {
  sonic_rs::from_str(text)
}

#[inline(never)]
pub fn measured_read_all_numbers_levels_jsontext<'a>(
  text: &'a str,
  room: &'a mut [MaybeUninit<u8>],
) -> Result<shapes::AllLevelsNum<'a>, ReadError> {
  shapes::read_all_levels_num(text, Room::uninit(room))
}

#[inline(never)]
pub fn measured_read_all_numbers_levels_serde<'a>(
  text: &'a str,
) -> Result<shapes::AllLevelsNum<'a>, serde_json::Error> {
  serde_json::from_str(text)
}

#[inline(never)]
pub fn measured_read_all_numbers_levels_sonic<'a>(
  text: &'a str,
) -> Result<shapes::AllLevelsNum<'a>, sonic_rs::Error> {
  sonic_rs::from_str(text)
}

def_few_readers!(
  measured_read_few_levels_jsontext,
  measured_read_few_levels_serde,
  measured_read_few_levels_sonic,
  shapes::AllLevelsFew,
  u64,
  shapes::read_all_levels_few
);

#[inline(never)]
pub fn measured_read_few100_levels_jsontext<'a>(
  text: &'a str,
  selected: u128,
  room: &'a mut [MaybeUninit<u8>],
) -> Result<shapes::AllLevelsFew<'a>, ReadError> {
  shapes::read_all_levels_few100(text, selected, Room::uninit(room))
}

// stations
def_all_readers!(
  measured_read_all_texts_stations_jsontext,
  measured_read_all_by_table_stations_jsontext,
  measured_read_all_texts_stations_serde,
  measured_read_all_texts_stations_sonic,
  shapes::Stations,
  shapes::read_stations
);
def_num_readers!(
  measured_read_all_numbers_stations_jsontext,
  measured_read_all_numbers_stations_serde,
  measured_read_all_numbers_stations_sonic,
  shapes::StationsNum,
  shapes::read_stations_num
);
def_few_readers!(
  measured_read_few_stations_jsontext,
  measured_read_few_stations_serde,
  measured_read_few_stations_sonic,
  shapes::StationsFew,
  u64,
  shapes::read_stations_few
);

// ── simd-json tape readers (copy and no-copy)

macro_rules! def_simd_readers {
  (
    $fn_copy:ident,
    $fn_nocopy:ident,
    $ty_mod:ident :: $ty_name:ident,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_copy<'a>(
      text: &str,
      scratch: &'a mut Vec<u8>,
      reuse: &mut SimdReuse,
    ) -> Result<$ty_mod::$ty_name<'a>, SimdReadError> {
      simd_json_readers::with_tape_copy(text, scratch, reuse, $rd_mod::$rd_name)
    }

    #[inline(never)]
    pub fn $fn_nocopy<'a>(
      padded: &'a mut [u8],
      len: usize,
      reuse: &mut SimdReuse,
    ) -> Result<$ty_mod::$ty_name<'a>, SimdReadError> {
      simd_json_readers::with_tape(padded, len, reuse, $rd_mod::$rd_name)
    }
  };
}

macro_rules! def_simd_readers_owned {
  (
    $fn_copy:ident,
    $fn_nocopy:ident,
    $ty:ty,
    $rd_mod:ident :: $rd_name:ident
  ) => {
    #[inline(never)]
    pub fn $fn_copy(
      text: &str,
      scratch: &mut Vec<u8>,
      reuse: &mut SimdReuse,
    ) -> Result<$ty, SimdReadError> {
      simd_json_readers::with_tape_copy(text, scratch, reuse, $rd_mod::$rd_name)
    }

    #[inline(never)]
    pub fn $fn_nocopy(
      padded: &mut [u8],
      len: usize,
      reuse: &mut SimdReuse,
    ) -> Result<$ty, SimdReadError> {
      simd_json_readers::with_tape(padded, len, reuse, $rd_mod::$rd_name)
    }
  };
}

// answer
def_simd_readers!(
  measured_read_all_texts_answer_simd_copy,
  measured_read_all_texts_answer_simd_nocopy,
  shapes::Answer,
  simd_json_readers::read_answer
);
def_simd_readers!(
  measured_read_few_answer_simd_copy,
  measured_read_few_answer_simd_nocopy,
  shapes::AnswerFew,
  simd_json_readers::read_answer_few
);

// reading-73 (Now1)
def_simd_readers!(
  measured_read_all_texts_reading1_simd_copy,
  measured_read_all_texts_reading1_simd_nocopy,
  shapes::Reading1,
  simd_json_readers::read_reading1
);
def_simd_readers!(
  measured_read_all_numbers_reading1_simd_copy,
  measured_read_all_numbers_reading1_simd_nocopy,
  shapes::Reading1Num,
  simd_json_readers::read_reading1_num
);

// reading-110 (Now3)
def_simd_readers!(
  measured_read_all_texts_reading3_simd_copy,
  measured_read_all_texts_reading3_simd_nocopy,
  shapes::Reading3,
  simd_json_readers::read_reading3
);
def_simd_readers!(
  measured_read_all_numbers_reading3_simd_copy,
  measured_read_all_numbers_reading3_simd_nocopy,
  shapes::Reading3Num,
  simd_json_readers::read_reading3_num
);

// reading-150 (Now5)
def_simd_readers!(
  measured_read_all_texts_reading5_simd_copy,
  measured_read_all_texts_reading5_simd_nocopy,
  shapes::Reading5,
  simd_json_readers::read_reading5
);
def_simd_readers!(
  measured_read_all_numbers_reading5_simd_copy,
  measured_read_all_numbers_reading5_simd_nocopy,
  shapes::Reading5Num,
  simd_json_readers::read_reading5_num
);

// reading-200 (Now7)
def_simd_readers!(
  measured_read_all_texts_reading7_simd_copy,
  measured_read_all_texts_reading7_simd_nocopy,
  shapes::Reading7,
  simd_json_readers::read_reading7
);
def_simd_readers!(
  measured_read_all_numbers_reading7_simd_copy,
  measured_read_all_numbers_reading7_simd_nocopy,
  shapes::Reading7Num,
  simd_json_readers::read_reading7_num
);

// reading & reading-300-sp (Now10)
def_simd_readers!(
  measured_read_all_texts_reading10_simd_copy,
  measured_read_all_texts_reading10_simd_nocopy,
  shapes::Reading10,
  simd_json_readers::read_reading10
);
def_simd_readers!(
  measured_read_all_numbers_reading10_simd_copy,
  measured_read_all_numbers_reading10_simd_nocopy,
  shapes::Reading10Num,
  simd_json_readers::read_reading10_num
);

// reading-500 (Now21)
def_simd_readers!(
  measured_read_all_texts_reading21_simd_copy,
  measured_read_all_texts_reading21_simd_nocopy,
  shapes::Reading21,
  simd_json_readers::read_reading21
);
def_simd_readers!(
  measured_read_all_numbers_reading21_simd_copy,
  measured_read_all_numbers_reading21_simd_nocopy,
  shapes::Reading21Num,
  simd_json_readers::read_reading21_num
);

// reading few (shared across reading-110, 150, 200, reading, 300-sp, 500)
def_simd_readers!(
  measured_read_few_reading_simd_copy,
  measured_read_few_reading_simd_nocopy,
  shapes::ReadingFew,
  simd_json_readers::read_reading_few
);

// reading list (1k, 2.6k, 21k, 66k)
def_simd_readers!(
  measured_read_all_texts_reading_list_simd_copy,
  measured_read_all_texts_reading_list_simd_nocopy,
  shapes::ReadingList,
  simd_json_readers::read_reading_list
);
def_simd_readers!(
  measured_read_all_numbers_reading_list_simd_copy,
  measured_read_all_numbers_reading_list_simd_nocopy,
  shapes::ReadingListNum,
  simd_json_readers::read_reading_list_num
);
def_simd_readers!(
  measured_read_few_reading_list_simd_copy,
  measured_read_few_reading_list_simd_nocopy,
  shapes::ReadingListFew,
  simd_json_readers::read_reading_list_few
);

// update
def_simd_readers!(
  measured_read_all_texts_update_simd_copy,
  measured_read_all_texts_update_simd_nocopy,
  shapes::Update,
  simd_json_readers::read_update
);
def_simd_readers!(
  measured_read_all_numbers_update_simd_copy,
  measured_read_all_numbers_update_simd_nocopy,
  shapes::UpdateNum,
  simd_json_readers::read_update_num
);
def_simd_readers_owned!(
  measured_read_few_update_simd_copy,
  measured_read_few_update_simd_nocopy,
  shapes::UpdateFew,
  simd_json_readers::read_update_few
);

// layers
def_simd_readers!(
  measured_read_all_texts_layers_simd_copy,
  measured_read_all_texts_layers_simd_nocopy,
  shapes::Layers,
  simd_json_readers::read_layers
);
def_simd_readers!(
  measured_read_all_numbers_layers_simd_copy,
  measured_read_all_numbers_layers_simd_nocopy,
  shapes::LayersNum,
  simd_json_readers::read_layers_num
);
def_simd_readers!(
  measured_read_few_layers_simd_copy,
  measured_read_few_layers_simd_nocopy,
  shapes::LayersFew,
  simd_json_readers::read_layers_few
);

// forty-fields
def_simd_readers!(
  measured_read_all_texts_forty_simd_copy,
  measured_read_all_texts_forty_simd_nocopy,
  shapes::FortyFields,
  simd_json_readers::read_forty
);
def_simd_readers!(
  measured_read_all_numbers_forty_simd_copy,
  measured_read_all_numbers_forty_simd_nocopy,
  shapes::FortyFieldsNum,
  simd_json_readers::read_forty_num
);
def_simd_readers!(
  measured_read_few_forty_simd_copy,
  measured_read_few_forty_simd_nocopy,
  shapes::FortyFew,
  simd_json_readers::read_forty_few
);

// events
def_simd_readers!(
  measured_read_all_texts_events_simd_copy,
  measured_read_all_texts_events_simd_nocopy,
  shapes::Events,
  simd_json_readers::read_events
);
def_simd_readers!(
  measured_read_all_numbers_events_simd_copy,
  measured_read_all_numbers_events_simd_nocopy,
  shapes::EventsNum,
  simd_json_readers::read_events_num
);
def_simd_readers!(
  measured_read_few_events_simd_copy,
  measured_read_few_events_simd_nocopy,
  shapes::EventsFew,
  simd_json_readers::read_events_few
);

// request
def_simd_readers!(
  measured_read_all_texts_request_simd_copy,
  measured_read_all_texts_request_simd_nocopy,
  shapes::Request,
  simd_json_readers::read_request
);
def_simd_readers!(
  measured_read_all_numbers_request_simd_copy,
  measured_read_all_numbers_request_simd_nocopy,
  shapes::RequestNum,
  simd_json_readers::read_request_num
);
def_simd_readers!(
  measured_read_few_request_simd_copy,
  measured_read_few_request_simd_nocopy,
  shapes::RequestFew,
  simd_json_readers::read_request_few
);

// all-levels
def_simd_readers!(
  measured_read_all_texts_levels_simd_copy,
  measured_read_all_texts_levels_simd_nocopy,
  shapes::AllLevels,
  simd_json_readers::read_all_levels
);
def_simd_readers!(
  measured_read_all_numbers_levels_simd_copy,
  measured_read_all_numbers_levels_simd_nocopy,
  shapes::AllLevelsNum,
  simd_json_readers::read_all_levels_num
);
def_simd_readers!(
  measured_read_few_levels_simd_copy,
  measured_read_few_levels_simd_nocopy,
  shapes::AllLevelsFew,
  simd_json_readers::read_all_levels_few
);

// stations
def_simd_readers!(
  measured_read_all_texts_stations_simd_copy,
  measured_read_all_texts_stations_simd_nocopy,
  shapes::Stations,
  simd_json_readers::read_stations
);
def_simd_readers!(
  measured_read_all_numbers_stations_simd_copy,
  measured_read_all_numbers_stations_simd_nocopy,
  shapes::StationsNum,
  simd_json_readers::read_stations_num
);
def_simd_readers!(
  measured_read_few_stations_simd_copy,
  measured_read_few_stations_simd_nocopy,
  shapes::StationsFew,
  simd_json_readers::read_stations_few
);
