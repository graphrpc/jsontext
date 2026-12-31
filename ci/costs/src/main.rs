#![forbid(unsafe_code)]

use std::hint::black_box;
use std::time::Instant;

use jsontext::{Cursor, Error, Kind, Limits, Names};
use serde_json::json;

#[path = "../../../src/mask_tests/patterns.rs"]
mod patterns;

use patterns::{Reader, patterns};

const SIZE: usize = 2048;
static NOBODY: Names<1> = Names::new(["zz"]).unwrap();
static WANTED: Names<4> = Names::new(["a", "mm", "meanMm", "cm"]).unwrap();

struct Case {
  class: &'static str,
  reader: Reader,
  input: String,
  piece: String,
  expected_valid: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Outcome {
  at: usize,
  depth: u32,
  digest: usize,
  error: Option<Error>,
}

fn value(cursor: &mut Cursor<'_>, digest: &mut usize) -> Result<(), Error> {
  match cursor.kind()? {
    Kind::Object => {
      let mut more = cursor.enter_object()?;
      while more {
        *digest = digest.wrapping_add(cursor.key()?.raw().len());
        value(cursor, digest)?;
        more = cursor.next_member()?;
      }
    }
    Kind::Array => {
      let mut more = cursor.enter_array()?;
      while more {
        value(cursor, digest)?;
        more = cursor.next_element()?;
      }
    }
    Kind::Text => *digest = digest.wrapping_add(cursor.text()?.raw().len()),
    Kind::Number => *digest = digest.wrapping_add(cursor.number()?.len()),
    Kind::Bool => *digest = digest.wrapping_add(usize::from(cursor.bool()?)),
    Kind::Null => *digest = digest.wrapping_add(usize::from(cursor.null()?)),
  }
  Ok(())
}

fn element(cursor: &mut Cursor<'_>, reader: Reader, digest: &mut usize) -> Result<(), Error> {
  let level = cursor.depth();
  match reader {
    Reader::Each => cursor.pass()?,
    Reader::Field => {
      if cursor.kind()? != Kind::Object {
        cursor.pass()?;
      } else if cursor.enter_object()? {
        if cursor.find(&WANTED, |_| true)?.is_some() {
          cursor.pass()?;
          *digest = digest.wrapping_add(1);
        }
        while cursor.depth() > level {
          cursor.leave()?;
        }
      }
    }
    Reader::Early => {
      loop {
        match cursor.kind()? {
          Kind::Object => {
            if !cursor.enter_object()? {
              break;
            }
            *digest = digest.wrapping_add(cursor.key()?.raw().len());
          }
          Kind::Array => {
            if !cursor.enter_array()? {
              break;
            }
          }
          _ => {
            cursor.pass()?;
            break;
          }
        }
      }
      while cursor.depth() > level {
        cursor.leave()?;
      }
    }
    _ => unreachable!(),
  }
  Ok(())
}

fn items(cursor: &mut Cursor<'_>, reader: Reader, digest: &mut usize) -> Result<(), Error> {
  let object = match cursor.kind()? {
    Kind::Object => true,
    Kind::Array => false,
    _ => unreachable!("the enclosing value is a container"),
  };
  let mut more = if object {
    cursor.enter_object()?
  } else {
    cursor.enter_array()?
  };
  while more {
    if object {
      *digest = digest.wrapping_add(cursor.key()?.raw().len());
    }
    element(cursor, reader, digest)?;
    more = if object {
      cursor.next_member()?
    } else {
      cursor.next_element()?
    };
  }
  Ok(())
}

fn execute(case: &Case) -> Outcome {
  if matches!(case.reader, Reader::Short | Reader::Long) {
    let turns = if case.reader == Reader::Short {
      32
    } else {
      512
    };
    let mut sum = 0usize;
    for n in 0..turns {
      sum = black_box(sum.wrapping_add(black_box(n)));
    }
    return Outcome {
      at: 0,
      depth: 0,
      digest: sum,
      error: None,
    };
  }
  let mut cursor = Cursor::new(black_box(&case.input), Limits::new());
  let mut digest = 0usize;
  let result = match case.reader {
    Reader::All => value(&mut cursor, &mut digest).and_then(|()| cursor.end()),
    Reader::Pass => cursor.pass(),
    Reader::Find => cursor.enter_object().and_then(|more| {
      if more {
        let found = cursor.find(&NOBODY, |_| true)?;
        assert_eq!(found, None, "the selection is absent");
      }
      Ok(())
    }),
    Reader::Each | Reader::Field | Reader::Early => items(&mut cursor, case.reader, &mut digest),
    Reader::Short | Reader::Long => unreachable!(),
  };
  Outcome {
    at: cursor.at(),
    depth: cursor.depth(),
    digest,
    error: result.err(),
  }
}

// Callgrind collects only within `measure` and dumps at the case boundary.
#[inline(never)]
fn measure(case: &Case) -> Outcome {
  black_box(execute(black_box(case)))
}

#[inline(never)]
fn jsontext_case_boundary(index: usize) -> usize {
  black_box(index)
}

#[inline(never)]
fn publish_sample(index: usize, case: &Case, valid: bool, observed: Outcome) {
  let error = match observed.error {
    Some(error) => Some(format!("{:?}@{}", error.kind(), error.offset())),
    None => None,
  };
  println!(
    "{}",
    json!({"index": index, "class": case.class, "reader": case.reader.name(), "length": case.input.len(), "piece": case.piece, "valid": valid, "at": observed.at, "depth": observed.depth, "digest": observed.digest, "error": error})
  );
}

fn time_sample(case: &Case, expected: Outcome) -> (u64, u64) {
  let mut outcomes = [expected; 64];
  let (mut elapsed_ns, mut calls) = (0u64, 0u64);
  while elapsed_ns < 1_000_000 {
    let start = Instant::now();
    for outcome in &mut outcomes {
      *outcome = measure(case);
    }
    let batch_ns = u64::try_from(start.elapsed().as_nanos()).expect("timing overflow");
    assert!(batch_ns > 0, "timer did not advance");
    for observed in outcomes {
      assert_eq!(observed, expected, "timing changed the answer");
    }
    elapsed_ns = elapsed_ns.checked_add(batch_ns).expect("timing overflow");
    calls = calls
      .checked_add(outcomes.len() as u64)
      .expect("call overflow");
  }
  (elapsed_ns, calls)
}

fn publish_timing(
  index: usize,
  case: &Case,
  valid: bool,
  observed: Outcome,
  elapsed_ns: u64,
  calls: u64,
) {
  let error = match observed.error {
    Some(error) => Some(format!("{:?}@{}", error.kind(), error.offset())),
    None => None,
  };
  println!(
    "{}",
    json!({"index": index, "class": case.class, "reader": case.reader.name(), "length": case.input.len(), "piece": case.piece, "valid": valid, "at": observed.at, "depth": observed.depth, "digest": observed.digest, "error": error, "elapsed_ns": elapsed_ns, "calls": calls})
  );
}

fn ordinary(variant: usize, object: bool) -> String {
  let item = match variant % 4 {
    0 => format!(
      r#"{{"sensor":"gauge-{variant}","when":1766500000,"meanMm":"14.3161","range":["14.3","120.5"]}}"#
    ),
    1 => {
      format!(r#"{{"station":"north-{variant}","enabled":true,"samples":[12,13,15],"note":null}}"#)
    }
    2 => {
      format!(r#"{{"cm":14.3,"mm":"120.45","label":"field-{variant}","quality":{{"valid":true}}}}"#)
    }
    _ => format!(r#"{{"name":"gauge-{variant}","levels":[{{"a":1}},{{"a":2}}],"time":123456789}}"#),
  };
  let count = (SIZE / (item.len() + 1)).max(1);
  let list = format!("[{}]", vec![item; count].join(","));
  if object {
    format!(r#"{{"samples":{list},"station":"north"}}"#)
  } else {
    list
  }
}

fn cases() -> Vec<Case> {
  let mut cases = Vec::new();
  for reader in [Reader::Short, Reader::Long, Reader::Short] {
    cases.push(Case {
      class: "calibration",
      reader,
      input: String::new(),
      piece: String::new(),
      expected_valid: false,
    });
  }
  for reader in [
    Reader::All,
    Reader::Pass,
    Reader::Find,
    Reader::Each,
    Reader::Field,
    Reader::Early,
  ] {
    for variant in 0..9 {
      cases.push(Case {
        class: "ordinary",
        reader,
        input: ordinary(variant, reader == Reader::Find),
        piece: format!("ordinary-{variant}"),
        expected_valid: true,
      });
    }
  }
  let sets = patterns();
  assert_eq!(
    sets.iter().map(|(_, p)| p.len()).collect::<Vec<_>>(),
    [1218, 1518, 366, 1085, 1085, 1085]
  );
  for (reader, patterns) in sets {
    for p in patterns {
      let input = p.fill(SIZE);
      cases.push(Case {
        class: "hostile",
        reader,
        input,
        piece: format!("{}{}{}{}", p.open, p.piece, p.separator, p.close),
        expected_valid: p.expected_valid,
      });
    }
  }
  cases
}

fn main() {
  let timing = std::env::args().nth(1).as_deref() == Some("--time");
  let all = cases();
  for (index, case) in all.iter().enumerate() {
    let valid = if case.class == "calibration" {
      false
    } else {
      serde_json::from_str::<serde_json::Value>(&case.input).is_ok()
    };
    assert!(
      !case.expected_valid || valid,
      "invalid expected-valid input: {} {:?}",
      case.reader.name(),
      case.piece
    );
    let expected = execute(case);
    if valid {
      assert!(
        expected.error.is_none() && expected.depth == 0 && expected.at == case.input.len(),
        "valid input was not consumed: {} {:?} {expected:?}",
        case.reader.name(),
        case.piece
      );
    }
    if timing {
      let (elapsed_ns, calls) = time_sample(case, expected);
      publish_timing(index, case, valid, expected, elapsed_ns, calls);
      continue;
    }
    let observed = measure(case);
    assert_eq!(observed, expected, "measurement changed the answer");
    let index = jsontext_case_boundary(index);
    publish_sample(index, case, valid, observed);
  }
}
