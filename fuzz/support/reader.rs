#[path = "../../tests/common/plain.rs"]
pub mod plain;

use jsontext::{Cursor, Error, ErrorKind, Kind};
use plain::Token;

pub fn fault(error: Error) -> (ErrorKind, usize) {
  (error.kind(), error.offset())
}

pub fn run<'a, T>(
  cursor: &mut Cursor<'a>,
  operation: impl FnOnce(&mut Cursor<'a>) -> Result<T, Error>,
) -> Result<T, Error> {
  let before = (cursor.at(), cursor.depth());
  let result = operation(cursor);
  if result.is_err() {
    assert_eq!(
      (cursor.at(), cursor.depth()),
      before,
      "operation failed and moved"
    );
  }
  result
}

fn last(text: &str, at: usize) -> usize {
  text[..at].trim_end_matches([' ', '\t', '\n', '\r']).len() - 1
}

pub fn read(text: &str, cursor: &mut Cursor<'_>, tokens: &mut Vec<Token>) -> Result<(), Error> {
  let mut open = Vec::new();
  loop {
    let start = cursor.at();
    let mut more = false;
    match cursor.kind()? {
      kind @ (Kind::Object | Kind::Array) => {
        tokens.push(Token::Open(start));
        let object = kind == Kind::Object;
        more = run(cursor, |cursor| {
          if object {
            cursor.enter_object()
          } else {
            cursor.enter_array()
          }
        })?;
        if more {
          open.push(object);
        } else {
          tokens.push(Token::Close(last(text, cursor.at())));
        }
      }
      Kind::Text => {
        let value = run(cursor, Cursor::text)?;
        assert_eq!(value.offset(), start);
        tokens.push(Token::Text(start, start + value.raw().len() + 2));
      }
      Kind::Number => {
        let value = run(cursor, Cursor::number)?;
        tokens.push(Token::Number(start, start + value.len()));
      }
      Kind::Bool => {
        let value = run(cursor, Cursor::bool)?;
        tokens.push(Token::Word(start, start + if value { 4 } else { 5 }));
      }
      Kind::Null => {
        assert!(run(cursor, Cursor::null)?);
        tokens.push(Token::Word(start, start + 4));
      }
    }
    while !more {
      let Some(&object) = open.last() else {
        return Ok(());
      };
      let at = cursor.at();
      more = run(cursor, |cursor| {
        if object {
          cursor.next_member()
        } else {
          cursor.next_element()
        }
      })?;
      if !more {
        tokens.push(Token::Close(at));
        open.pop();
      }
    }
    if open.last() == Some(&true) {
      let name = run(cursor, Cursor::key)?;
      let start = name.offset();
      tokens.push(Token::Name(start, start + name.raw().len() + 2));
    }
  }
}

pub fn choices(data: &[u8]) -> u64 {
  data.iter().fold(0xcbf2_9ce4_8422_2325_u64, |state, &byte| {
    (state ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
  })
}
