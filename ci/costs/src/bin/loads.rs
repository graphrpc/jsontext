#![forbid(unsafe_code)]

use std::{hint::black_box, mem::MaybeUninit};

use jsontext::{Cursor, Limits, Room, Writer};

#[inline(never)]
fn short() -> usize {
  let mut cursor = Cursor::new(black_box(r#"{"a":"north","n":42}"#), Limits::new());
  assert!(cursor.enter_object().unwrap());
  let a = cursor.key().unwrap().raw().len() + cursor.text().unwrap().raw().len();
  assert!(cursor.next_member().unwrap());
  let n = cursor.key().unwrap().raw().len() + cursor.int::<u64>().unwrap() as usize;
  assert!(!cursor.next_member().unwrap());
  cursor.end().unwrap();
  black_box(a + n + cursor.at())
}

#[inline(never)]
fn nested() -> usize {
  let mut cursor = Cursor::new(
    black_box(r#"{"samples":[{"a":1},{"a":2}],"station":"north"}"#),
    Limits::new(),
  );
  assert!(cursor.enter_object().unwrap());
  let mut sum = cursor.key().unwrap().raw().len();
  assert!(cursor.enter_array().unwrap());
  cursor.pass().unwrap();
  assert!(cursor.next_element().unwrap());
  cursor.pass().unwrap();
  assert!(!cursor.next_element().unwrap());
  assert!(cursor.next_member().unwrap());
  sum += cursor.key().unwrap().raw().len() + cursor.text().unwrap().raw().len();
  assert!(!cursor.next_member().unwrap());
  cursor.end().unwrap();
  black_box(sum + cursor.at())
}

#[inline(never)]
fn writer() -> usize {
  let mut room = [MaybeUninit::uninit(); 256];
  let mut writer = Writer::new(Room::uninit(black_box(&mut room)));
  writer.raw(r#"{"station":"#).unwrap();
  writer.text(black_box("north\nfield")).unwrap();
  writer.raw(r#","count":"#).unwrap();
  writer.int(black_box(42_u64)).unwrap();
  writer.raw("}").unwrap();
  black_box(writer.finish().len())
}

#[inline(never)]
fn canary(source: &mut [u8; 8]) -> usize {
  *black_box(&mut source[0]) = black_box(1);
  *black_box(&mut source[1]) = black_box(2);
  *black_box(&mut source[2]) = black_box(3);
  *black_box(&mut source[3]) = black_box(4);
  *black_box(&mut source[4]) = black_box(5);
  *black_box(&mut source[5]) = black_box(6);
  *black_box(&mut source[6]) = black_box(7);
  *black_box(&mut source[7]) = black_box(8);
  black_box(u64::from_ne_bytes(*black_box(&*source)) as usize)
}

#[inline(never)]
fn start_marker() {
  black_box(11_u64);
}

#[inline(never)]
fn end_marker() {
  black_box(12_u64);
}

fn call(name: &str, source: &mut [u8; 8]) -> usize {
  match name {
    "short" => short(),
    "nested" => nested(),
    "writer" => writer(),
    "canary" => canary(source),
    _ => panic!("unknown case"),
  }
}

fn main() {
  let name = std::env::args().nth(1).expect("case name");
  let mut source = Box::new([0_u8; 8]);
  let expected = call(&name, &mut source);
  for _ in 0..5 {
    assert_eq!(call(&name, &mut source), expected);
  }
  println!(
    "{:x} {:x} {:x}",
    start_marker as *const () as usize,
    end_marker as *const () as usize,
    source.as_ptr() as usize
  );
  start_marker();
  let observed = call(&name, &mut source);
  end_marker();
  assert_eq!(observed, expected);
}
