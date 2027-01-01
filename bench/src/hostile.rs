//! Representative cursor access patterns, checked against independent fixture counts.

use std::{fs, hint::black_box, path::Path};

use jsontext::{Cursor, Error, Kind, Limits, Names};

static ABSENT: Names<1> = Names::new(["zz"]).unwrap();
static WANTED: Names<1> = Names::new(["a"]).unwrap();

type Reader = fn(&str) -> Result<usize, Error>;

fn value(cursor: &mut Cursor<'_>, count: &mut usize) -> Result<(), Error> {
  *count += 1;
  match cursor.kind()? {
    Kind::Object => {
      let mut more = cursor.enter_object()?;
      while more {
        cursor.key()?;
        *count += 1;
        value(cursor, count)?;
        more = cursor.next_member()?;
      }
    }
    Kind::Array => {
      let mut more = cursor.enter_array()?;
      while more {
        value(cursor, count)?;
        more = cursor.next_element()?;
      }
    }
    Kind::Text => {
      cursor.text()?;
    }
    Kind::Number => {
      cursor.number()?;
    }
    Kind::Bool => {
      cursor.bool()?;
    }
    Kind::Null => {
      cursor.null()?;
    }
  }
  Ok(())
}

fn early(cursor: &mut Cursor<'_>) -> Result<(), Error> {
  let level = cursor.depth();
  loop {
    match cursor.kind()? {
      Kind::Object => {
        if !cursor.enter_object()? {
          break;
        }
        cursor.key()?;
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
  Ok(())
}

fn execute(text: &str, mode: &str) -> Result<usize, Error> {
  let mut cursor = Cursor::new(text, Limits::new());
  let mut count = 0;
  match mode {
    "all" => value(&mut cursor, &mut count)?,
    "pass" => {
      cursor.pass()?;
      count = 1;
    }
    "find" => {
      if cursor.enter_object()? {
        assert_eq!(cursor.find(&ABSENT, |_| true)?, None);
      }
    }
    "each" | "field" | "early" => {
      let mut more = cursor.enter_array()?;
      while more {
        match mode {
          "each" => {
            cursor.pass()?;
            count += 1;
          }
          "field" => {
            let level = cursor.depth();
            if cursor.kind()? == Kind::Object && cursor.enter_object()? {
              if cursor.find(&WANTED, |_| true)?.is_some() {
                cursor.pass()?;
                count += 1;
              }
              while cursor.depth() > level {
                cursor.leave()?;
              }
            }
          }
          "early" => {
            early(&mut cursor)?;
            count += 1;
          }
          _ => unreachable!(),
        }
        more = cursor.next_element()?;
      }
    }
    _ => unreachable!(),
  }
  cursor.end()?;
  Ok(black_box(count))
}

macro_rules! measured {
  ($name:ident, $mode:literal) => {
    #[inline(never)]
    fn $name(text: &str) -> Result<usize, Error> {
      execute(black_box(text), $mode)
    }
  };
}

measured!(measured_read_hostile_all, "all");
measured!(measured_read_hostile_pass, "pass");
measured!(measured_read_hostile_find, "find");
measured!(measured_read_hostile_each, "each");
measured!(measured_read_hostile_field, "field");
measured!(measured_read_hostile_early, "early");

pub fn reader(row: &str) -> Option<Reader> {
  match row {
    "hostile-all" => Some(measured_read_hostile_all),
    "hostile-pass" => Some(measured_read_hostile_pass),
    "hostile-find" => Some(measured_read_hostile_find),
    "hostile-each" => Some(measured_read_hostile_each),
    "hostile-field" => Some(measured_read_hostile_field),
    "hostile-early" => Some(measured_read_hostile_early),
    _ => None,
  }
}

pub fn check(data: &Path) {
  for mode in ["all", "pass", "find", "each", "field", "early"] {
    let row = format!("hostile-{mode}");
    let read = reader(&row).unwrap();
    for kind in ["ordinary", "hostile"] {
      let stem = format!("{row}-{kind}");
      let text = fs::read_to_string(data.join(format!("{stem}.jsonl"))).unwrap();
      let checks = fs::read_to_string(data.join(format!("{stem}.chk"))).unwrap();
      let lines: Vec<_> = text.lines().collect();
      let expected: Vec<_> = checks.lines().collect();
      assert!(!lines.is_empty(), "{stem}: no messages");
      assert_eq!(lines.len(), expected.len(), "{stem}: count mismatch");
      for (i, (line, expected)) in lines.iter().zip(expected.iter()).enumerate() {
        serde_json::from_str::<serde_json::Value>(line).expect("invalid hostile fixture");
        assert_eq!(
          read(line).unwrap(),
          expected.parse::<usize>().unwrap(),
          "{stem}[{i}]"
        );
      }
    }
  }
}
