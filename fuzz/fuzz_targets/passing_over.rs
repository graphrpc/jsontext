#![no_main]

#[path = "../support/reader.rs"]
mod reader;

use jsontext::{Cursor, Error, ErrorKind, Key, Kind, Limits, Names};
use libfuzzer_sys::fuzz_target;
use reader::{fault, plain, run};

static NAMES: Names<4> = Names::new(["a", "x", "z", ""]).unwrap();
static KEY_IN_NAMES: Names<8> = Names::new([
  "",
  "a",
  "x",
  "0123456",
  "01234567",
  "012345678",
  "0123456789abcde",
  "0123456789abcdef",
])
.unwrap();

struct Decisions(u64);

impl Decisions {
  fn take(&mut self, count: u64) -> u64 {
    self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
    (self.0 >> 32) % count
  }
}

struct Kept {
  text: String,
  open: Vec<bool>,
}

impl Kept {
  fn close(&mut self) {
    self
      .text
      .push(if self.open.pop().unwrap() { '}' } else { ']' });
  }

  fn cut(&mut self) {
    self.text.push_str(if *self.open.last().unwrap() {
      "\"\":null"
    } else {
      "null"
    });
  }
}

fn read_somehow(
  decisions: &mut Decisions,
  cursor: &mut Cursor<'_>,
  kept: &mut Kept,
) -> Result<(), Error> {
  loop {
    let kind = cursor.kind()?;
    let mut inside = false;
    if decisions.take(10) < 3 {
      run(cursor, Cursor::pass)?;
      kept.text.push_str("null");
    } else {
      match kind {
        Kind::Object | Kind::Array => {
          let object = kind == Kind::Object;
          kept.text.push(if object { '{' } else { '[' });
          kept.open.push(object);
          inside = run(cursor, |cursor| {
            if object {
              cursor.enter_object()
            } else {
              cursor.enter_array()
            }
          })?;
          if !inside {
            kept.close();
          }
        }
        Kind::Number => kept.text.push_str(run(cursor, Cursor::number)?),
        _ => kept.text.push_str(run(cursor, Cursor::check)?.as_str()),
      }
    }
    loop {
      if !inside {
        let Some(&object) = kept.open.last() else {
          return Ok(());
        };
        if decisions.take(20) == 0 {
          run(cursor, Cursor::leave)?;
          kept.close();
          continue;
        }
        let more = run(cursor, |cursor| {
          if object {
            cursor.next_member()
          } else {
            cursor.next_element()
          }
        })?;
        if !more {
          kept.close();
          continue;
        }
        kept.text.push(',');
      }
      inside = false;
      let object = kept.open.last() == Some(&true);
      match decisions.take(100) {
        0..=3 => {
          run(cursor, Cursor::finish)?;
          kept.cut();
          while !kept.open.is_empty() {
            kept.close();
          }
          return Ok(());
        }
        4..=11 => {
          run(cursor, Cursor::leave)?;
          kept.cut();
          kept.close();
          continue;
        }
        12..=29 if object => {
          let selection = decisions.take(16);
          let wanted = |number: usize| selection >> number & 1 == 1;
          if run(cursor, |cursor| cursor.find(&NAMES, wanted))?.is_none() {
            kept.cut();
            kept.close();
            continue;
          }
          kept.text.push_str("\"found\":");
        }
        30..=59 if object => match run(cursor, |cursor| cursor.key_in(&NAMES))? {
          Key::Known(number) => {
            kept.text.push('"');
            kept.text.push_str(["a", "x", "z", ""][number]);
            kept.text.push_str("\":");
          }
          Key::Other(name) => {
            kept.text.push('"');
            kept.text.push_str(name.raw());
            kept.text.push_str("\":");
          }
        },
        _ if object => {
          let name = run(cursor, Cursor::key)?;
          kept.text.push('"');
          kept.text.push_str(name.raw());
          kept.text.push_str("\":");
        }
        _ => {}
      }
      break;
    }
  }
}

fn compare_find(cursor: &Cursor<'_>, selection: u64) {
  let wanted = |number: usize| selection >> number & 1 == 1;
  let mut walked = cursor.clone();
  let mut expected_asked = Vec::new();
  let expected = loop {
    let name = run(&mut walked, Cursor::key).unwrap();
    let meaning: String = serde_json::from_str(&format!("\"{}\"", name.raw())).unwrap();
    if let Some(number) = ["a", "x", "z", ""].iter().position(|&name| name == meaning) {
      expected_asked.push(number);
      if wanted(number) {
        break Ok(Some(number));
      }
    }
    if let Err(error) = run(&mut walked, Cursor::check) {
      break Err(error);
    }
    match run(&mut walked, Cursor::next_member) {
      Ok(true) => {}
      Ok(false) => break Ok(None),
      Err(error) => break Err(error),
    }
  };
  let mut found = cursor.clone();
  let mut asked = Vec::new();
  let result = run(&mut found, |cursor| {
    cursor.find(&NAMES, |number| {
      asked.push(number);
      wanted(number)
    })
  });
  assert_eq!(result, expected);
  assert_eq!(asked, expected_asked);
  if result.is_ok() {
    assert_eq!((found.at(), found.depth()), (walked.at(), walked.depth()));
  }
}

fn compare_key_in<const N: usize>(cursor: &Cursor<'_>, names: &Names<N>) {
  let mut by_key = cursor.clone();
  let mut by_key_in = cursor.clone();
  let expected = run(&mut by_key, Cursor::key).map(|name| (names.index_of(&name), name));
  let actual = run(&mut by_key_in, |cursor| cursor.key_in(names));
  match (actual, expected) {
    (Ok(Key::Known(got)), Ok((Some(want), _))) => assert_eq!(got, want),
    (Ok(Key::Other(got)), Ok((None, want))) => {
      assert_eq!(
        (got.raw(), got.offset(), got.is_escaped()),
        (want.raw(), want.offset(), want.is_escaped())
      );
    }
    (Err(got), Err(want)) => assert_eq!(got, want),
    (got, want) => panic!("key_in disagreed: got {got:?}, expected {want:?}"),
  }
  assert_eq!(
    (by_key_in.at(), by_key_in.depth()),
    (by_key.at(), by_key.depth())
  );
}

fn walk(cursor: &mut Cursor<'_>, selection: u64) -> Result<(), Error> {
  let mut passed = cursor.clone();
  let mut checked = cursor.clone();
  let pass = run(&mut passed, Cursor::pass);
  let check = run(&mut checked, Cursor::check);
  match check {
    Ok(_) => {
      assert_eq!(pass, Ok(()));
      assert_eq!(
        (passed.at(), passed.depth()),
        (checked.at(), checked.depth())
      );
    }
    Err(error) if error.kind() == ErrorKind::TooDeep => assert_eq!(pass, Err(error)),
    Err(error) => panic!("valid value refused: {error:?}"),
  }
  match cursor.kind()? {
    Kind::Object => {
      let mut more = run(cursor, Cursor::enter_object)?;
      if more {
        compare_find(cursor, selection);
      }
      while more {
        compare_key_in(cursor, &NAMES);
        compare_key_in(cursor, &KEY_IN_NAMES);
        run(cursor, Cursor::key)?;
        walk(cursor, selection)?;
        more = run(cursor, Cursor::next_member)?;
      }
    }
    Kind::Array => {
      let mut more = run(cursor, Cursor::enter_array)?;
      while more {
        walk(cursor, selection)?;
        more = run(cursor, Cursor::next_element)?;
      }
    }
    _ => {
      run(cursor, Cursor::check)?;
    }
  }
  Ok(())
}

fuzz_target!(|data: &[u8]| {
  let data = &data[..data.len().min(2048)];
  let Ok(text) = std::str::from_utf8(data) else {
    return;
  };
  let bits = reader::choices(data);
  let limits = Limits::new().with_depth([0, 1, 2, 3, 5, 16, 64][bits as usize % 7]);
  let (_, baseline) = plain::read(text, Limits::new());
  let (_, limited) = plain::read(text, limits);
  let mut cursor = Cursor::new(text, limits);
  let mut kept = Kept {
    text: String::new(),
    open: Vec::new(),
  };
  let result =
    read_somehow(&mut Decisions(bits), &mut cursor, &mut kept).and_then(|()| cursor.end());
  if baseline.is_none() {
    assert_eq!(result.err().map(fault), limited, "{text:?}");
    let mut walking = Cursor::new(text, limits);
    let result = walk(&mut walking, bits).and_then(|()| walking.end());
    assert_eq!(result.err().map(fault), limited, "{text:?}");
  }
  if result.is_ok() {
    assert_eq!(cursor.depth(), 0);
    let (_, error) = plain::read(&kept.text, Limits::new());
    assert_eq!(error, None, "{text:?} left {:?}", kept.text);
  }
});
