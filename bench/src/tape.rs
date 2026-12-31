//! Tape reader over `jsontext::Cursor`: flat entries, decoded string arena, and O(k log k)
//! duplicate-key check on object close.

use jsontext::{Cursor, Error, Kind, Limits, Piece};

use crate::common::{CheckHasher, fold_str, mix_u64};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapeError {
  Json(Error),
  DuplicateKey(usize),
}

impl From<Error> for TapeError {
  #[inline]
  fn from(e: Error) -> Self {
    Self::Json(e)
  }
}

#[derive(Debug, Clone, Copy)]
struct Span {
  start: usize,
  end: usize,
}

#[derive(Debug, Clone, Copy)]
struct Extent {
  end: usize,
  len: usize,
}

#[derive(Debug, Clone, Copy)]
enum Entry {
  Null,
  Bool(bool),
  Number(Span),
  String(Span),
  Array(Extent),
  Object(Extent),
}

struct Frame {
  entry: usize,
  len: usize,
  object: bool,
  names: usize,
}

#[derive(Clone, Copy)]
struct Name {
  span: Span,
  at: usize,
}

#[derive(Debug, Clone)]
pub struct Tape {
  entries: Vec<Entry>,
  arena: String,
}

impl Tape {
  #[inline]
  fn after(&self, index: usize) -> usize {
    match self.entries[index] {
      Entry::Array(e) | Entry::Object(e) => e.end,
      Entry::Null | Entry::Bool(_) | Entry::Number(_) | Entry::String(_) => index + 1,
    }
  }

  #[inline]
  fn text(&self, span: Span) -> &str {
    &self.arena[span.start..span.end]
  }

  /// Lightweight O(1) root fold matching `fold_simd_tape`.
  pub fn fast_fold(&self) -> u64 {
    let mut acc = 0u64;
    match self.entries[0] {
      Entry::Null => mix_u64(acc, 1),
      Entry::Bool(b) => mix_u64(acc, 2 + u64::from(b)),
      Entry::Number(s) => fold_str(mix_u64(acc, 4), self.text(s)),
      Entry::String(s) => fold_str(mix_u64(acc, 5), self.text(s)),
      Entry::Array(e) => {
        acc = mix_u64(acc, 6 ^ (e.len as u64));
        if e.len > 0 {
          acc = fold_entry_shallow(self, 1, acc);
        }
        acc
      }
      Entry::Object(e) => {
        acc = mix_u64(acc, 7 ^ (e.len as u64));
        if e.len > 0 {
          if let Entry::String(k) = self.entries[1] {
            acc = fold_str(acc, self.text(k));
          }
          acc = fold_entry_shallow(self, 2, acc);
        }
        acc
      }
    }
  }

  pub fn check_hash(&self, h: &mut CheckHasher) {
    hash_entry(self, 0, h);
  }
}

fn fold_entry_shallow(tape: &Tape, idx: usize, acc: u64) -> u64 {
  match tape.entries[idx] {
    Entry::Null => mix_u64(acc, 10),
    Entry::Bool(b) => mix_u64(acc, 11 + u64::from(b)),
    Entry::Number(s) => fold_str(mix_u64(acc, 13), tape.text(s)),
    Entry::String(s) => fold_str(mix_u64(acc, 14), tape.text(s)),
    Entry::Array(e) => mix_u64(acc, 15 ^ (e.len as u64)),
    Entry::Object(e) => mix_u64(acc, 16 ^ (e.len as u64)),
  }
}

fn hash_entry(tape: &Tape, idx: usize, h: &mut CheckHasher) {
  match tape.entries[idx] {
    Entry::Null => h.feed_null(),
    Entry::Bool(b) => h.feed_bool(b),
    Entry::Number(s) => h.feed_num_raw(tape.text(s)),
    Entry::String(s) => h.feed_str(tape.text(s)),
    Entry::Array(e) => {
      h.feed_seq_len(e.len);
      let mut cur = idx + 1;
      for _ in 0..e.len {
        hash_entry(tape, cur, h);
        cur = tape.after(cur);
      }
    }
    Entry::Object(e) => {
      h.feed_obj_len(e.len);
      let mut cur = idx + 1;
      for _ in 0..e.len {
        let Entry::String(name) = tape.entries[cur] else {
          panic!("corrupt tape: expected key string");
        };
        h.feed_field(tape.text(name));
        let val = cur + 1;
        hash_entry(tape, val, h);
        cur = tape.after(val);
      }
    }
  }
}

/// Read JSON into a `Tape` using `jsontext::Cursor`.
pub fn read_jsontext(input: &str, max_depth: u32) -> Result<Tape, TapeError> {
  let mut c = Cursor::new(input, Limits::new().with_depth(max_depth));
  let mut entries = Vec::new();
  let mut arena = String::with_capacity(input.len());
  let mut stack: Vec<Frame> = Vec::new();
  let mut names: Vec<Name> = Vec::new();

  'value: loop {
    match c.kind()? {
      Kind::Array => {
        let entry = entries.len();
        if c.enter_array()? {
          entries.push(Entry::Array(Extent { end: 0, len: 0 }));
          stack.push(Frame {
            entry,
            len: 0,
            object: false,
            names: names.len(),
          });
          continue 'value;
        }
        entries.push(Entry::Array(Extent {
          end: entry + 1,
          len: 0,
        }));
      }
      Kind::Object => {
        let entry = entries.len();
        if c.enter_object()? {
          entries.push(Entry::Object(Extent { end: 0, len: 0 }));
          stack.push(Frame {
            entry,
            len: 0,
            object: true,
            names: names.len(),
          });
          push_key(&mut c, &mut entries, &mut arena, &mut names)?;
          continue 'value;
        }
        entries.push(Entry::Object(Extent {
          end: entry + 1,
          len: 0,
        }));
      }
      Kind::Text => {
        #[cfg(feature = "current")]
        let span = {
          let start = arena.len();
          c.text_with(|piece| match piece {
            Piece::Run(run) => arena.push_str(run),
            Piece::Char(ch) => arena.push(ch),
          })?;
          Span {
            start,
            end: arena.len(),
          }
        };
        #[cfg(not(feature = "current"))]
        let span = push_text(c.text()?, &mut arena);
        entries.push(Entry::String(span));
      }
      Kind::Number => {
        let num = c.number()?;
        let start = arena.len();
        arena.push_str(num);
        entries.push(Entry::Number(Span {
          start,
          end: arena.len(),
        }));
      }
      Kind::Bool => {
        entries.push(Entry::Bool(c.bool()?));
      }
      Kind::Null => {
        let _ = c.null()?;
        entries.push(Entry::Null);
      }
    }

    loop {
      let Some(frame) = stack.last_mut() else {
        c.end()?;
        return Ok(Tape { entries, arena });
      };
      frame.len += 1;
      let object = frame.object;
      if object {
        if c.next_member()? {
          push_key(&mut c, &mut entries, &mut arena, &mut names)?;
          continue 'value;
        }
        let frame = stack.pop().unwrap();
        check_duplicates(&mut names[frame.names..], &arena)?;
        names.truncate(frame.names);
        entries[frame.entry] = Entry::Object(Extent {
          end: entries.len(),
          len: frame.len,
        });
      } else {
        if c.next_element()? {
          continue 'value;
        }
        let frame = stack.pop().unwrap();
        entries[frame.entry] = Entry::Array(Extent {
          end: entries.len(),
          len: frame.len,
        });
      }
    }
  }
}

#[inline(always)]
fn push_text(text: jsontext::Text<'_>, arena: &mut String) -> Span {
  let start = arena.len();
  if let Some(plain) = text.plain() {
    arena.push_str(plain);
  } else {
    push_text_escaped(text, arena);
  }
  Span {
    start,
    end: arena.len(),
  }
}

#[cold]
#[inline(never)]
fn push_text_escaped(text: jsontext::Text<'_>, arena: &mut String) {
  for piece in text.pieces() {
    match piece {
      Piece::Run(run) => arena.push_str(run),
      Piece::Char(ch) => arena.push(ch),
    }
  }
}

#[inline(always)]
fn push_key(
  c: &mut Cursor<'_>,
  entries: &mut Vec<Entry>,
  arena: &mut String,
  names: &mut Vec<Name>,
) -> Result<(), TapeError> {
  let key = c.key()?;
  let at = key.offset();
  let span = push_text(key, arena);
  entries.push(Entry::String(span));
  names.push(Name { span, at });
  Ok(())
}

fn check_duplicates(names: &mut [Name], arena: &str) -> Result<(), TapeError> {
  if names.len() < 2 {
    return Ok(());
  }
  let text = |name: &Name| &arena[name.span.start..name.span.end];
  names.sort_unstable_by(|a, b| text(a).cmp(text(b)).then(a.at.cmp(&b.at)));
  let mut first: Option<usize> = None;
  for pair in names.windows(2) {
    if text(&pair[0]) == text(&pair[1]) {
      first = Some(first.map_or(pair[1].at, |at| at.min(pair[1].at)));
    }
  }
  match first {
    Some(at) => Err(TapeError::DuplicateKey(at)),
    None => Ok(()),
  }
}

// ── Helpers for `simd_json::Tape` (identical root fold + full structural equality check)

fn fold_simd_node_shallow(node: simd_json::Node<'_>, acc: u64) -> u64 {
  use simd_json::{Node, StaticNode};
  match node {
    Node::Static(StaticNode::Null) => mix_u64(acc, 10),
    Node::Static(StaticNode::Bool(b)) => mix_u64(acc, 11 + u64::from(b)),
    Node::Static(StaticNode::I64(n)) => fold_str(mix_u64(acc, 13), &n.to_string()),
    Node::Static(StaticNode::U64(n)) => fold_str(mix_u64(acc, 13), &n.to_string()),
    Node::Static(StaticNode::F64(n)) => fold_str(mix_u64(acc, 13), &n.to_string()),
    Node::String(s) => fold_str(mix_u64(acc, 14), s),
    Node::Array { len, .. } => mix_u64(acc, 15 ^ (len as u64)),
    Node::Object { len, .. } => mix_u64(acc, 16 ^ (len as u64)),
  }
}

pub fn fold_simd_tape(nodes: &[simd_json::Node<'_>]) -> u64 {
  use simd_json::{Node, StaticNode};
  let mut acc = 0u64;
  let Some(&root) = nodes.first() else {
    return acc;
  };
  match root {
    Node::Static(StaticNode::Null) => mix_u64(acc, 1),
    Node::Static(StaticNode::Bool(b)) => mix_u64(acc, 2 + u64::from(b)),
    Node::Static(StaticNode::I64(n)) => fold_str(mix_u64(acc, 4), &n.to_string()),
    Node::Static(StaticNode::U64(n)) => fold_str(mix_u64(acc, 4), &n.to_string()),
    Node::Static(StaticNode::F64(n)) => fold_str(mix_u64(acc, 4), &n.to_string()),
    Node::String(s) => fold_str(mix_u64(acc, 5), s),
    Node::Array { len, .. } => {
      acc = mix_u64(acc, 6 ^ (len as u64));
      if len > 0 {
        acc = fold_simd_node_shallow(nodes[1], acc);
      }
      acc
    }
    Node::Object { len, .. } => {
      acc = mix_u64(acc, 7 ^ (len as u64));
      if len > 0 {
        if let Node::String(k) = nodes[1] {
          acc = fold_str(acc, k);
        }
        acc = fold_simd_node_shallow(nodes[2], acc);
      }
      acc
    }
  }
}

/// Deep node-by-node equality check between our `Tape` and `simd_json`'s tape.
pub fn assert_eq_simd_tape(ours: &Tape, nodes: &[simd_json::Node<'_>]) {
  let end = assert_eq_simd_node(ours, 0, nodes, 0);
  assert_eq!(end, nodes.len(), "trailing simd-json tape nodes");
}

fn assert_eq_simd_node(
  ours: &Tape,
  our_idx: usize,
  nodes: &[simd_json::Node<'_>],
  simd_idx: usize,
) -> usize {
  use simd_json::{Node, StaticNode};
  match (ours.entries[our_idx], nodes[simd_idx]) {
    (Entry::Null, Node::Static(StaticNode::Null)) => simd_idx + 1,
    (Entry::Bool(a), Node::Static(StaticNode::Bool(b))) => {
      assert_eq!(a, b);
      simd_idx + 1
    }
    (Entry::Number(a), Node::Static(StaticNode::U64(b))) => {
      assert_eq!(ours.text(a).parse::<u64>().unwrap(), b);
      simd_idx + 1
    }
    (Entry::Number(a), Node::Static(StaticNode::I64(b))) => {
      assert_eq!(ours.text(a).parse::<i64>().unwrap(), b);
      simd_idx + 1
    }
    (Entry::Number(a), Node::Static(StaticNode::F64(b))) => {
      assert_eq!(ours.text(a).parse::<f64>().unwrap(), b);
      simd_idx + 1
    }
    (Entry::String(a), Node::String(b)) => {
      assert_eq!(ours.text(a), b);
      simd_idx + 1
    }
    (Entry::Array(a), Node::Array { len, count }) => {
      assert_eq!(a.len, len);
      let mut our_cur = our_idx + 1;
      let mut simd_cur = simd_idx + 1;
      for _ in 0..len {
        simd_cur = assert_eq_simd_node(ours, our_cur, nodes, simd_cur);
        our_cur = ours.after(our_cur);
      }
      assert_eq!(simd_cur, simd_idx + 1 + count);
      simd_cur
    }
    (Entry::Object(a), Node::Object { len, count }) => {
      assert_eq!(a.len, len);
      let mut our_cur = our_idx + 1;
      let mut simd_cur = simd_idx + 1;
      for _ in 0..len {
        let Entry::String(our_k) = ours.entries[our_cur] else {
          panic!("corrupt tape: expected key string");
        };
        let Node::String(simd_k) = nodes[simd_cur] else {
          panic!("corrupt simd tape: expected key string");
        };
        assert_eq!(ours.text(our_k), simd_k);
        let our_val = our_cur + 1;
        simd_cur = assert_eq_simd_node(ours, our_val, nodes, simd_cur + 1);
        our_cur = ours.after(our_val);
      }
      assert_eq!(simd_cur, simd_idx + 1 + count);
      simd_cur
    }
    (a, b) => panic!("tape mismatch: ours={a:?}, simd={b:?}"),
  }
}
