//! Hostile patterns shared by the correctness and instruction-count checks.

use std::{borrow::ToOwned, collections::HashSet, format, string::String, vec, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reader {
  All,
  Pass,
  Find,
  Each,
  Field,
  Early,
  Short,
  Long,
}

impl Reader {
  pub(crate) fn name(self) -> &'static str {
    match self {
      Self::All => "all",
      Self::Pass => "pass",
      Self::Find => "find",
      Self::Each => "each",
      Self::Field => "field",
      Self::Early => "early",
      Self::Short => "short",
      Self::Long => "long",
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Pattern {
  pub(crate) piece: String,
  pub(crate) separator: &'static str,
  pub(crate) open: &'static str,
  pub(crate) close: &'static str,
  pub(crate) expected_valid: bool,
}

impl Pattern {
  pub(crate) fn fill(&self, size: usize) -> String {
    let count = ((size - 2) / (self.piece.len() + self.separator.len())).max(1);
    let mut text = String::with_capacity(size + self.open.len() + self.close.len());
    text.push_str(self.open);
    for n in 0..count {
      if n != 0 {
        text.push_str(self.separator);
      }
      text.push_str(&self.piece);
    }
    text.push_str(self.close);
    text
  }
}

pub(crate) fn patterns() -> Vec<(Reader, Vec<Pattern>)> {
  let mut valid: Vec<String> = [
    "0",
    r#""""#,
    "[]",
    "{}",
    r#""a""#,
    r#""\n""#,
    r#""\u0041""#,
    r#""0123456789abcdef""#,
    "[0]",
    "[ ]",
    r#"[""]"#,
    "[[]]",
    "[[],[]]",
    r#"{"":0}"#,
    r#"{"":""}"#,
    r#"["\n"]"#,
    r#"{"\n":0}"#,
    r#"{"\/":0}"#,
    r#"{"a":0}"#,
    r#"{"a":[]}"#,
    r#"{"b":0,"a":0}"#,
    r#"{"b":[],"a":0}"#,
    "[0,0]",
    "[0,[]]",
    "[[0,0],0]",
    "[[[0,0],0],0]",
    r#"["",0]"#,
    r#"{"":0,"":0}"#,
  ]
  .into_iter()
  .map(str::to_owned)
  .collect();
  valid.extend([
    format!("{}{}", "[".repeat(9), "]".repeat(9)),
    format!("[{}0]", "0,".repeat(30)),
    format!("[\"{}\"]", "x".repeat(50)),
    format!("[\"{}\"]", r"\\".repeat(30)),
    format!("\"{}\"", r"\n".repeat(40)),
    format!("0{}", " ".repeat(9)),
    " [ ] ".to_owned(),
    format!("[{}[]]", "[],".repeat(20)),
    r#"{"b":"b","b":"b"}"#.to_owned(),
    format!(
      "{}[],[],[],[],[],[],[],[],[],[],[],[]{}",
      "[".repeat(60),
      "]".repeat(60)
    ),
  ]);
  let mut members: Vec<String> = [
    r#""":0"#,
    r#""\/":0"#,
    r#""\n":0"#,
    r#""\n":"""#,
    r#""\u0061":0"#,
    r#""b":"b""#,
    r#""a":0"#,
    r#""\\":[]"#,
    r#""b":[]"#,
  ]
  .into_iter()
  .map(str::to_owned)
  .collect();
  members.extend([
    format!("\"{}\":0", r"\n".repeat(30)),
    r#""b":["","","",""]"#.to_owned(),
    r#""b":"","\n":[]"#.to_owned(),
  ]);
  let no_json = [
    "[]",
    "[][]",
    "[[]][]",
    "[}",
    "{]{]",
    r#""""#,
    r#""\n""#,
    r#"\""#,
    r#""b""b""#,
  ];
  let no_members = [
    r#""\/":"#,
    r#""\n":"#,
    r#""\"":"#,
    r#""":"#,
    r#""b":"#,
    r#""\u0062":"#,
    r#""\n""#,
    r#""""#,
    r#""":[]"#,
    r#""\n":[]"#,
    "[]",
    "[][]",
    r#""\n":"\n":[]"#,
    r#"["\n":]"#,
  ];
  let make = |piece: String, separator, open, close, expected_valid| Pattern {
    piece,
    separator,
    open,
    close,
    expected_valid,
  };
  let mut listed: Vec<_> = valid
    .iter()
    .cloned()
    .map(|p| make(p, ",", "[", "]", true))
    .collect();
  for a in &valid {
    for b in &valid {
      if a.len() + b.len() < 40 {
        listed.push(make(format!("{a},{b}"), ",", "[", "]", true));
      }
    }
  }
  let mut member_patterns: Vec<_> = members
    .iter()
    .cloned()
    .map(|p| make(p, ",", "{", "}", true))
    .collect();
  for a in &members {
    for b in &members {
      member_patterns.push(make(format!("{a},{b}"), ",", "{", "}", true));
    }
  }
  let mut raw: Vec<_> = no_json
    .iter()
    .map(|p| make((*p).to_owned(), "", "[", "]", false))
    .collect();
  for a in no_json {
    for b in no_json {
      raw.push(make(format!("{a}{b}"), "", "[", "]", false));
    }
  }
  let mut raw_members: Vec<_> = no_members
    .iter()
    .map(|p| make((*p).to_owned(), "", r#"{"b":0,"#, "}", false))
    .collect();
  for a in no_members {
    for b in no_members {
      raw_members.push(make(format!("{a}{b}"), "", r#"{"b":0,"#, "}", false));
    }
  }
  let mut elements = listed.clone();
  elements.extend(
    no_json
      .iter()
      .map(|p| make(format!("[{}]", p.repeat(3)), ",", "[", "]", false)),
  );
  elements.extend(
    no_members
      .iter()
      .map(|p| make(format!("{{{}}}", p.repeat(3)), ",", "[", "]", false)),
  );
  assert_eq!(
    [
      listed.len(),
      member_patterns.len(),
      raw.len(),
      raw_members.len(),
      elements.len()
    ],
    [1062, 156, 90, 210, 1085]
  );
  let unique: HashSet<_> = listed
    .iter()
    .chain(&member_patterns)
    .chain(&raw)
    .chain(&raw_members)
    .chain(&elements)
    .collect();
  assert_eq!(unique.len(), 1532);
  let mut read_all = listed.clone();
  read_all.extend(member_patterns.clone());
  let mut pass = read_all.clone();
  pass.extend(raw);
  pass.extend(raw_members.clone());
  let mut find = member_patterns;
  find.extend(raw_members);
  vec![
    (Reader::All, read_all),
    (Reader::Pass, pass),
    (Reader::Find, find),
    (Reader::Each, elements.clone()),
    (Reader::Field, elements.clone()),
    (Reader::Early, elements),
  ]
}
