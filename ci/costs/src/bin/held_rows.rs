#![forbid(unsafe_code)]

use std::hint::black_box;
use std::mem::MaybeUninit;

use jsontext::{
  Checked, Cursor, Digits, Key, Limits, Names, Room, Word, Writer, escaped, is_template,
};
use serde_json::json;

const W_SENSOR: Word = Word::new("sensor").unwrap();
const W_STATION: Word = Word::new("station").unwrap();
const W_MEAN: Word = Word::new("mean").unwrap();
const W_RANGE: Word = Word::new("range").unwrap();
const W_NOTE: Word = Word::new("note").unwrap();
const W_TAG: Word = Word::new("tag").unwrap();

static NARROW_NAMES: Names<6> =
  Names::new(["sensor", "station", "mean", "range", "note", "tag"]).unwrap();

static WIDE_NAMES: Names<40> = Names::new([
  "f00", "f01", "f02", "f03", "f04", "f05", "f06", "f07", "f08", "f09", "f10", "f11", "f12", "f13",
  "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24", "f25", "f26", "f27",
  "f28", "f29", "f30", "f31", "f32", "f33", "f34", "f35", "f36", "f37", "f38", "f39",
])
.unwrap();

static TWELVE_NAMES: Names<12> = Names::new([
  "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda",
  "mu",
])
.unwrap();

static LEAVE_NAMES: Names<4> = Names::new(["head", "target", "tail", "extra"]).unwrap();

const VALID_TEMPLATE_A: &[&str] = &[r#"{"sensor":"#, r#","mean":"#, r#","ok":"#, "}"];
const VALID_TEMPLATE_B: &[&str] = &[r#"{"items":["#, ",", r#"],"meta":{"tag":"#, "}}"];
const INVALID_TEMPLATE: &[&str] = &[r#"{"sensor":"#, r#","mean":"#, "]}"];

#[derive(Clone, Copy)]
enum Workload {
  CalShort,
  CalLong,
  CalShortAgain,
  CalAllocCanary,
  ReadAllTextsGuess,
  ReadAllByTableNarrow,
  ReadAllByTableWide,
  ReadTextPlainShort,
  ReadTextPlain24,
  ReadTextPlain42,
  ReadTextPlain66,
  ReadTextPlain130,
  ReadTextPlainLong,
  ReadTextPlain300,
  ReadTextEscapedUnescape,
  ReadNumbersQuotedDigits,
  ReadNumbersInt,
  ReadFindFew,
  ReadFindFewWide,
  ReadPass,
  ReadCheck,
  ReadLeaveFinish,
  WritePlain,
  WritePlainBytes,
  WriteEscaped,
  WriteNumbers,
  EscapedIter,
  IsTemplateCheck,
}

struct Row {
  name: &'static str,
  class: &'static str,
  workload: Workload,
  inputs: Vec<String>,
  bytes: usize,
}

fn build_all_texts_ordered(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      format!(
        r#"{{"sensor":"gauge-{i:02}","station":"north-{i:02}","mean":"14.{i:04}","range":"wide","note":"steady","tag":"ok-{i:02}"}}"#
      )
    })
    .collect()
}

fn build_all_texts_shuffled(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| match i % 3 {
      0 => format!(
        r#"{{"tag":"ok-{i:02}","note":"steady","sensor":"gauge-{i:02}","mean":"14.{i:04}","station":"north-{i:02}","range":"wide"}}"#
      ),
      1 => format!(
        r#"{{"mean":"14.{i:04}","range":"wide","tag":"ok-{i:02}","station":"north-{i:02}","sensor":"gauge-{i:02}","note":"steady"}}"#
      ),
      _ => format!(
        r#"{{"station":"north-{i:02}","sensor":"gauge-{i:02}","note":"steady","tag":"ok-{i:02}","range":"wide","mean":"14.{i:04}"}}"#
      ),
    })
    .collect()
}

fn build_wide_objects(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      let mut out = String::from("{");
      for step in 0..40 {
        let idx = (step * 7 + i * 3) % 40;
        if step > 0 {
          out.push(',');
        }
        out.push_str(&format!(r#""f{idx:02}":"v{i:02}-{idx:02}""#));
      }
      out.push('}');
      out
    })
    .collect()
}

fn build_plain_short_arrays(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      let mut out = String::from("[");
      for j in 0..32 {
        if j > 0 {
          out.push(',');
        }
        out.push_str(&format!(r#""s{i:02}_{j:02}_abc""#));
      }
      out.push(']');
      out
    })
    .collect()
}

fn build_plain_fixed_arrays(count: usize, items: usize, len: usize) -> Vec<String> {
  const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_-";
  (0..count)
    .map(|i| {
      let mut out = String::from("[");
      for j in 0..items {
        if j > 0 {
          out.push(',');
        }
        out.push('"');
        let prefix = format!("{i:02}_{j:02}_");
        out.push_str(&prefix);
        for k in prefix.len()..len {
          out.push(ALPHABET[(i + j + k) % ALPHABET.len()] as char);
        }
        out.push('"');
      }
      out.push(']');
      out
    })
    .collect()
}

fn build_plain_long_arrays(count: usize) -> Vec<String> {
  let segment = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ_-";
  (0..count)
    .map(|i| {
      let mut out = String::from("[");
      for j in 0..4 {
        if j > 0 {
          out.push(',');
        }
        out.push('"');
        for _ in 0..3 {
          out.push_str(segment);
        }
        out.push_str(&format!("{i:02}_{j:02}"));
        out.push('"');
      }
      out.push(']');
      out
    })
    .collect()
}

fn build_escaped_arrays(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      format!(
        r#"["line one\nline two\t\"quoted\"\\path\\{i:02}","caf\u00e9 \u003d ready\r\nnext","emoji \uD83D\uDE00 and plain tail {i:02} with more bytes","a\"b\\c\/d\be\ff\ng\rh\ti-{i:02}"]"#
      )
    })
    .collect()
}

fn build_quoted_digits_arrays(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      let mut out = String::from("[");
      for j in 0..24 {
        if j > 0 {
          out.push(',');
        }
        let sign = if (i + j) % 5 == 0 { "-" } else { "" };
        out.push_str(&format!(
          r#""{sign}{}.{:04}""#,
          100 + i * 7 + j,
          (j * 137) % 10000
        ));
      }
      out.push(']');
      out
    })
    .collect()
}

fn build_numbers_int_arrays(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      let mut out = String::from("[");
      for j in 0..24 {
        if j > 0 {
          out.push(',');
        }
        let signed = if j % 2 == 0 {
          -((i as i64) * 100 + (j as i64) * 13 + 1)
        } else {
          (i as i64) * 1000 + (j as i64) * 29
        };
        let unsigned = (i as u64) * 500 + (j as u64) * 17 + 7;
        out.push_str(&format!("{signed},{unsigned}"));
      }
      out.push(']');
      out
    })
    .collect()
}

fn build_twelve_objects(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      format!(
        r#"{{"alpha":"a-{i}","beta":[1,2,3],"gamma":{{"k":"v-{i}","n":42}},"delta":"want-{i}","epsilon":true,"zeta":null,"eta":[true,false,null],"theta":"skip-{i}","iota":{{"nested":[10,20,30]}},"kappa":"pick-{i}","lambda":98765,"mu":"end-{i}"}}"#
      )
    })
    .collect()
}

fn build_nested_docs(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      format!(
        r#"{{"sensor":"gauge-{i:02}","active":true,"note":"line\n\"ok\" \u00e9","readings":[{{"t":176650000{i},"v":"14.{i:03}","flags":[true,false,null]}},{{"t":176650001{i},"v":"15.{i:03}","flags":[false,true,null]}}],"summary":{{"min":12,"max":19,"count":2}}}}"#
      )
    })
    .collect()
}

fn build_leave_finish_docs(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| {
      format!(
        r#"{{"outer":[{{"head":"skip-{i}","target":"hit-{i}","tail":{{"a":[1,2,3,4,5],"b":"ignored-{i}"}},"extra":[true,false,null]}},{{"head":"skip2-{i}","target":"hit2-{i}","tail":[10,20,30,40],"extra":{{"x":1,"y":2}}}}],"after":{{"ignored":[1,2,3,4,5,6,7,8]}}}}"#
      )
    })
    .collect()
}

fn build_write_plain_inputs(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| format!("north-station-sensor-{i:03}-steady-reading"))
    .collect()
}

fn build_write_escaped_inputs(count: usize) -> Vec<String> {
  (0..count)
    .map(|i| format!("sensor \"{i:02}\"\\path\nline\t\x01café-ready"))
    .collect()
}

const ROW_SPECS: &[(&str, &str, Workload)] = &[
  ("cal_short", "calibration", Workload::CalShort),
  ("cal_long", "calibration", Workload::CalLong),
  ("cal_short_again", "calibration", Workload::CalShortAgain),
  ("cal_alloc_canary", "calibration", Workload::CalAllocCanary),
  ("read_all_texts_guess", "held", Workload::ReadAllTextsGuess),
  (
    "read_all_by_table_narrow",
    "held",
    Workload::ReadAllByTableNarrow,
  ),
  (
    "read_all_by_table_wide",
    "held",
    Workload::ReadAllByTableWide,
  ),
  (
    "read_text_plain_short",
    "held",
    Workload::ReadTextPlainShort,
  ),
  ("read_text_plain_24", "held", Workload::ReadTextPlain24),
  ("read_text_plain_42", "held", Workload::ReadTextPlain42),
  ("read_text_plain_66", "held", Workload::ReadTextPlain66),
  ("read_text_plain_130", "held", Workload::ReadTextPlain130),
  ("read_text_plain_long", "held", Workload::ReadTextPlainLong),
  ("read_text_plain_300", "held", Workload::ReadTextPlain300),
  (
    "read_text_escaped_unescape",
    "held",
    Workload::ReadTextEscapedUnescape,
  ),
  (
    "read_numbers_quoted_digits",
    "held",
    Workload::ReadNumbersQuotedDigits,
  ),
  ("read_numbers_int", "held", Workload::ReadNumbersInt),
  ("read_find_few", "held", Workload::ReadFindFew),
  ("read_find_few_wide", "held", Workload::ReadFindFewWide),
  ("read_pass", "held", Workload::ReadPass),
  ("read_check", "held", Workload::ReadCheck),
  ("read_leave_finish", "held", Workload::ReadLeaveFinish),
  ("write_plain", "held", Workload::WritePlain),
  ("write_plain_bytes", "held", Workload::WritePlainBytes),
  ("write_escaped", "held", Workload::WriteEscaped),
  ("write_numbers", "held", Workload::WriteNumbers),
  ("escaped_iter", "held", Workload::EscapedIter),
  ("is_template_check", "held", Workload::IsTemplateCheck),
];

fn build_row(name: &'static str, class: &'static str, workload: Workload) -> Row {
  let inputs = match workload {
    Workload::CalShort
    | Workload::CalLong
    | Workload::CalShortAgain
    | Workload::CalAllocCanary
    | Workload::WriteNumbers
    | Workload::IsTemplateCheck => Vec::new(),
    Workload::ReadAllTextsGuess => build_all_texts_ordered(32),
    Workload::ReadAllByTableNarrow => build_all_texts_shuffled(32),
    Workload::ReadAllByTableWide | Workload::ReadFindFewWide => build_wide_objects(12),
    Workload::ReadTextPlainShort => build_plain_short_arrays(20),
    Workload::ReadTextPlain24 => build_plain_fixed_arrays(16, 16, 24),
    Workload::ReadTextPlain42 => build_plain_fixed_arrays(12, 16, 42),
    Workload::ReadTextPlain66 => build_plain_fixed_arrays(12, 12, 66),
    Workload::ReadTextPlain130 => build_plain_fixed_arrays(8, 8, 130),
    Workload::ReadTextPlainLong => build_plain_long_arrays(8),
    Workload::ReadTextPlain300 => build_plain_fixed_arrays(8, 4, 300),
    Workload::ReadTextEscapedUnescape => build_escaped_arrays(24),
    Workload::ReadNumbersQuotedDigits => build_quoted_digits_arrays(24),
    Workload::ReadNumbersInt => build_numbers_int_arrays(24),
    Workload::ReadFindFew => build_twelve_objects(24),
    Workload::ReadPass | Workload::ReadCheck => build_nested_docs(24),
    Workload::ReadLeaveFinish => build_leave_finish_docs(24),
    Workload::WritePlain | Workload::WritePlainBytes => build_write_plain_inputs(32),
    Workload::WriteEscaped => build_write_escaped_inputs(32),
    Workload::EscapedIter => build_write_escaped_inputs(48),
  };
  let bytes = inputs.iter().map(String::len).sum();
  Row {
    name,
    class,
    workload,
    inputs,
    bytes,
  }
}

fn run_workload(row: &Row, room: &mut [MaybeUninit<u8>; 4096], bytes: &mut [u8; 4096]) -> usize {
  match row.workload {
    Workload::CalShort | Workload::CalShortAgain => {
      let mut sum = 0usize;
      for n in 0..32usize {
        sum = black_box(sum.wrapping_add(black_box(n)));
      }
      sum
    }
    Workload::CalLong => {
      let mut sum = 0usize;
      for n in 0..512usize {
        sum = black_box(sum.wrapping_add(black_box(n)));
      }
      sum
    }
    Workload::CalAllocCanary => {
      let mut buf = Vec::<u8>::with_capacity(black_box(64));
      buf.push(black_box(42));
      let len = black_box(buf.len());
      drop(black_box(buf));
      len
    }
    Workload::ReadAllTextsGuess => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_object().expect("enter_object");
        for word in [&W_SENSOR, &W_STATION, &W_MEAN, &W_RANGE, &W_NOTE, &W_TAG] {
          if more && cursor.key_is(word) {
            let text = cursor.text().expect("text");
            digest = digest.wrapping_add(text.plain().expect("plain").len());
            more = cursor.next_member().expect("next_member");
          }
        }
        assert!(!more);
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadAllByTableNarrow => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_object().expect("enter_object");
        while more {
          match cursor.key_in(&NARROW_NAMES).expect("key_in") {
            Key::Known(id) => {
              let text = cursor.text().expect("text");
              digest = digest.wrapping_add(id + text.raw().len());
            }
            Key::Other(name) => {
              digest = digest.wrapping_add(name.raw().len());
              cursor.pass().expect("pass");
            }
          }
          more = cursor.next_member().expect("next_member");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadAllByTableWide => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_object().expect("enter_object");
        while more {
          match cursor.key_in(&WIDE_NAMES).expect("key_in") {
            Key::Known(id) => {
              let text = cursor.text().expect("text");
              digest = digest.wrapping_add(id + text.raw().len());
            }
            Key::Other(name) => {
              digest = digest.wrapping_add(name.raw().len());
              cursor.pass().expect("pass");
            }
          }
          more = cursor.next_member().expect("next_member");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadTextPlainShort
    | Workload::ReadTextPlain24
    | Workload::ReadTextPlain42
    | Workload::ReadTextPlain66
    | Workload::ReadTextPlain130
    | Workload::ReadTextPlainLong
    | Workload::ReadTextPlain300 => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_array().expect("enter_array");
        while more {
          let text = cursor.text().expect("text");
          digest = digest.wrapping_add(text.plain().expect("plain").len());
          more = cursor.next_element().expect("next_element");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadTextEscapedUnescape => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_array().expect("enter_array");
        while more {
          let text = cursor.text().expect("text");
          let (decoded, _) = text.unescape(Room::uninit(room)).expect("unescape");
          digest = digest.wrapping_add(decoded.len());
          more = cursor.next_element().expect("next_element");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadNumbersQuotedDigits => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_array().expect("enter_array");
        while more {
          let digits = cursor.quoted_digits::<u64>().expect("quoted_digits");
          digest = digest
            .wrapping_add(digits.digits() as usize)
            .wrapping_add(digits.scale() as usize)
            .wrapping_add(usize::from(digits.is_negative()));
          more = cursor.next_element().expect("next_element");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadNumbersInt => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_array().expect("enter_array");
        let mut flip = false;
        while more {
          if !flip {
            let value = cursor.int::<i64>().expect("int i64");
            digest = digest.wrapping_add(value as usize);
          } else {
            let value = cursor.int::<u64>().expect("int u64");
            digest = digest.wrapping_add(value as usize);
          }
          flip = !flip;
          more = cursor.next_element().expect("next_element");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadFindFew => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_object().expect("enter_object");
        let mut mask = (1u16 << 3) | (1u16 << 9);
        while more && mask != 0 {
          match cursor
            .find(&TWELVE_NAMES, |id| (mask & (1u16 << id)) != 0)
            .expect("find")
          {
            Some(id) => {
              mask &= !(1u16 << id);
              let text = cursor.text().expect("text");
              digest = digest.wrapping_add(id + text.raw().len());
              more = cursor.next_member().expect("next_member");
            }
            None => more = false,
          }
        }
        if cursor.depth() > 0 {
          cursor.leave().expect("leave");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadFindFewWide => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        let mut more = cursor.enter_object().expect("enter_object");
        let mut mask = (1u64 << 5) | (1u64 << 21) | (1u64 << 37);
        while more && mask != 0 {
          match cursor
            .find(&WIDE_NAMES, |id| (mask & (1u64 << id)) != 0)
            .expect("find")
          {
            Some(id) => {
              mask &= !(1u64 << id);
              let text = cursor.text().expect("text");
              digest = digest.wrapping_add(id + text.raw().len());
              more = cursor.next_member().expect("next_member");
            }
            None => more = false,
          }
        }
        if cursor.depth() > 0 {
          cursor.leave().expect("leave");
        }
        cursor.end().expect("end");
      }
      digest
    }
    Workload::ReadPass => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        cursor.pass().expect("pass");
        cursor.end().expect("end");
        digest = digest.wrapping_add(cursor.at());
      }
      digest
    }
    Workload::ReadCheck => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let checked = Checked::new(black_box(input.as_str()), Limits::new()).expect("check");
        digest = digest.wrapping_add(checked.as_str().len());
      }
      digest
    }
    Workload::ReadLeaveFinish => {
      let mut digest = 0usize;
      for input in &row.inputs {
        let mut cursor = Cursor::new(black_box(input.as_str()), Limits::new());
        assert!(cursor.enter_object().expect("enter_object"));
        digest = digest.wrapping_add(cursor.key().expect("key").raw().len());
        let mut more = cursor.enter_array().expect("enter_array");
        if more {
          assert!(cursor.enter_object().expect("enter_item"));
          let found = cursor.find(&LEAVE_NAMES, |id| id == 1).expect("find");
          assert_eq!(found, Some(1));
          digest = digest.wrapping_add(cursor.text().expect("text").raw().len());
          cursor.leave().expect("leave");
          more = cursor.next_element().expect("next_element");
          if more {
            assert!(cursor.enter_object().expect("enter_item_2"));
            let found = cursor.find(&LEAVE_NAMES, |id| id == 1).expect("find_2");
            assert_eq!(found, Some(1));
            digest = digest.wrapping_add(cursor.text().expect("text_2").raw().len());
          }
        }
        cursor.finish().expect("finish");
        cursor.end().expect("end");
        digest = digest.wrapping_add(cursor.at());
      }
      digest
    }
    Workload::WritePlain => {
      let mut digest = 0usize;
      for (i, label) in row.inputs.iter().enumerate() {
        let mut writer = Writer::new(Room::uninit(room));
        writer.raw(r#"{"station":"#).expect("raw");
        writer.text(black_box(label.as_str())).expect("text");
        writer.raw(r#","active":"#).expect("raw");
        writer.bool(i % 2 == 0).expect("bool");
        writer.raw(r#","note":"#).expect("raw");
        writer.null().expect("null");
        writer.raw("}").expect("raw");
        digest = digest.wrapping_add(writer.finish().len());
      }
      digest
    }
    Workload::WritePlainBytes => {
      let mut digest = 0usize;
      for (i, label) in row.inputs.iter().enumerate() {
        let mut writer = Writer::new(Room::new(bytes));
        writer.raw(r#"{"station":"#).expect("raw");
        writer.text(black_box(label.as_str())).expect("text");
        writer.raw(r#","active":"#).expect("raw");
        writer.bool(i % 2 == 0).expect("bool");
        writer.raw(r#","note":"#).expect("raw");
        writer.null().expect("null");
        writer.raw("}").expect("raw");
        digest = digest.wrapping_add(writer.finish().len());
      }
      digest
    }
    Workload::WriteEscaped => {
      let mut digest = 0usize;
      for text in &row.inputs {
        let mut writer = Writer::new(Room::uninit(room));
        writer.raw(r#"{"message":"#).expect("raw");
        writer.text(black_box(text.as_str())).expect("text");
        writer.raw("}").expect("raw");
        digest = digest.wrapping_add(writer.finish().len());
      }
      digest
    }
    Workload::WriteNumbers => {
      let mut digest = 0usize;
      for i in 0..64usize {
        let mut writer = Writer::new(Room::uninit(room));
        let signed = -((i as i64) * 1009 + 7);
        let unsigned = (i as u64) * 7919 + 42;
        let d = Digits::new(i % 3 == 0, 143161 + (i as u64) * 17, 4);
        writer.raw(r#"{"s":"#).expect("raw");
        writer.int(black_box(signed)).expect("int");
        writer.raw(r#","u":"#).expect("raw");
        writer.quoted_int(black_box(unsigned)).expect("quoted_int");
        writer.raw(r#","d":"#).expect("raw");
        writer.digits(black_box(d)).expect("digits");
        writer.raw(r#","qd":"#).expect("raw");
        writer.quoted_digits(black_box(d)).expect("quoted_digits");
        writer.raw("}").expect("raw");
        digest = digest.wrapping_add(writer.finish().len());
      }
      digest
    }
    Workload::EscapedIter => {
      let mut digest = 0usize;
      for text in &row.inputs {
        for piece in escaped(black_box(text.as_str())) {
          digest = digest.wrapping_add(piece.len());
        }
      }
      digest
    }
    Workload::IsTemplateCheck => {
      let mut digest = 0usize;
      for _ in 0..64 {
        digest = digest.wrapping_add(usize::from(is_template(black_box(VALID_TEMPLATE_A))));
        digest = digest.wrapping_add(usize::from(is_template(black_box(VALID_TEMPLATE_B))));
        digest = digest.wrapping_add(usize::from(is_template(black_box(INVALID_TEMPLATE))));
      }
      digest
    }
  }
}

fn usage() -> ! {
  eprintln!("usage: held-rows --list | --only <row> --iterations <n>");
  std::process::exit(2);
}

fn verify_row(row: &Row, room: &mut [MaybeUninit<u8>; 4096], bytes: &mut [u8; 4096]) -> usize {
  if matches!(
    row.workload,
    Workload::ReadAllTextsGuess
      | Workload::ReadAllByTableNarrow
      | Workload::ReadAllByTableWide
      | Workload::ReadTextPlainShort
      | Workload::ReadTextPlain24
      | Workload::ReadTextPlain42
      | Workload::ReadTextPlain66
      | Workload::ReadTextPlain130
      | Workload::ReadTextPlainLong
      | Workload::ReadTextPlain300
      | Workload::ReadTextEscapedUnescape
      | Workload::ReadNumbersQuotedDigits
      | Workload::ReadNumbersInt
      | Workload::ReadFindFew
      | Workload::ReadFindFewWide
      | Workload::ReadPass
      | Workload::ReadCheck
      | Workload::ReadLeaveFinish
  ) {
    for input in &row.inputs {
      assert!(
        serde_json::from_str::<serde_json::Value>(input).is_ok(),
        "invalid test input in {}",
        row.name
      );
    }
  }
  let digest = run_workload(row, room, bytes);
  assert!(digest > 0, "zero digest in {}", row.name);
  digest
}

fn main() {
  let mut args = std::env::args().skip(1);
  let mut room = [MaybeUninit::uninit(); 4096];
  let mut bytes = [0u8; 4096];
  match args.next().as_deref() {
    Some("--list") => {
      if args.next().is_some() {
        usage();
      }
      for (index, &(name, class, workload)) in ROW_SPECS.iter().enumerate() {
        let row = build_row(name, class, workload);
        let digest = verify_row(&row, &mut room, &mut bytes);
        println!(
          "{}",
          json!({
            "index": index,
            "name": row.name,
            "class": row.class,
            "bytes": row.bytes,
            "items": row.inputs.len(),
            "digest": digest,
          })
        );
      }
    }
    Some("--only") => {
      let Some(name) = args.next() else {
        usage();
      };
      if args.next().as_deref() != Some("--iterations") {
        usage();
      }
      let Some(raw_iters) = args.next() else {
        usage();
      };
      if args.next().is_some() {
        usage();
      }
      let iterations: usize = raw_iters.parse().unwrap_or_else(|_| usage());
      if iterations == 0 {
        usage();
      }
      let Some(&(row_name, class, workload)) = ROW_SPECS.iter().find(|&&(n, _, _)| n == name)
      else {
        eprintln!("unknown row `{name}`");
        std::process::exit(2);
      };
      let row = build_row(row_name, class, workload);
      let mut acc = 0usize;
      for _ in 0..iterations {
        acc = acc.wrapping_add(black_box(run_workload(
          black_box(&row),
          black_box(&mut room),
          black_box(&mut bytes),
        )));
      }
      println!("{acc:016x}");
    }
    _ => usage(),
  }
}
