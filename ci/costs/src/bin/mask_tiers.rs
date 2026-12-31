#![forbid(unsafe_code)]

use std::{env, fs, hint::black_box, time::Instant};

use jsontext::{Cursor, Error, Limits, Names};
use serde_json::json;

static ABSENT: Names<1> = Names::new(["__absent_mask_tier_choice__"]).unwrap();

fn tier_probe() -> (&'static str, [bool; 5]) {
  #[cfg(mask_tier_probe)]
  {
    jsontext::__mask_tier_probe()
  }
  #[cfg(not(mask_tier_probe))]
  {
    ("Uninstrumented", [false; 5])
  }
}

#[derive(Clone, Copy, Debug)]
struct Outcome {
  at: usize,
  depth: u32,
  digest: usize,
  error: Option<Error>,
}

fn outcome(cursor: &Cursor<'_>, result: Result<usize, Error>) -> Outcome {
  match result {
    Ok(digest) => Outcome {
      at: cursor.at(),
      depth: cursor.depth(),
      digest,
      error: None,
    },
    Err(error) => Outcome {
      at: cursor.at(),
      depth: cursor.depth(),
      digest: 0,
      error: Some(error),
    },
  }
}

#[inline(never)]
fn measured_read_pass(input: &str) -> Outcome {
  let mut cursor = Cursor::new(black_box(input), Limits::new());
  let result = cursor.pass().map(|()| 1);
  black_box(outcome(&cursor, result))
}

#[inline(never)]
fn measured_read_leave(input: &str) -> Outcome {
  let mut cursor = Cursor::new(black_box(input), Limits::new());
  let result = cursor.enter_array().and_then(|more| {
    assert!(more);
    cursor.leave().map(|()| 1)
  });
  black_box(outcome(&cursor, result))
}

#[inline(never)]
fn measured_read_finish(input: &str) -> Outcome {
  let mut cursor = Cursor::new(black_box(input), Limits::new());
  let result = cursor.enter_array().and_then(|more| {
    assert!(more);
    cursor.enter_array().and_then(|more| {
      assert!(more);
      cursor.finish().map(|()| 2)
    })
  });
  black_box(outcome(&cursor, result))
}

#[inline(never)]
fn measured_read_find(input: &str) -> Outcome {
  let mut cursor = Cursor::new(black_box(input), Limits::new());
  let result = (|| {
    assert!(cursor.enter_object()?);
    let first = cursor.key()?.raw().len();
    cursor.pass()?;
    assert!(cursor.next_member()?);
    let found = cursor.find(&ABSENT, |_| true)?;
    Ok(first.wrapping_add(found.map_or(0, |index| index + 1)))
  })();
  black_box(outcome(&cursor, result))
}

#[inline(never)]
fn measured_read_text(input: &str) -> Outcome {
  let mut cursor = Cursor::new(black_box(input), Limits::new());
  let result = cursor.text().map(|text| {
    let raw = text.raw().as_bytes();
    raw
      .len()
      .wrapping_add(usize::from(text.is_escaped()))
      .wrapping_add(raw.first().copied().unwrap_or(0) as usize)
      .wrapping_add(raw.last().copied().unwrap_or(0) as usize)
  });
  black_box(outcome(&cursor, result))
}

type Reader = fn(&str) -> Outcome;

fn inputs(row: &str, path: &str) -> (Reader, Vec<String>) {
  let (reader, prefix, suffix): (Reader, &str, &str) = match row {
    "pass" => (measured_read_pass, "", ""),
    "leave" => (measured_read_leave, "[", ",0]"),
    "finish" => (measured_read_finish, "[[", ",0],1]"),
    "find" => (
      measured_read_find,
      "{\"first\":0,\"payload\":",
      ",\"last\":1}",
    ),
    "text-plain" | "text-escaped" => (measured_read_text, "", ""),
    _ => panic!("unknown row {row}"),
  };
  let file = fs::read_to_string(path).expect("input file");
  let values = file
    .lines()
    .map(|line| format!("{prefix}{line}{suffix}"))
    .collect::<Vec<_>>();
  assert!(!values.is_empty());
  (reader, values)
}

fn hash(bytes: &[u8]) -> u64 {
  bytes.iter().fold(0xcbf29ce484222325u64, |h, b| {
    (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
  })
}

fn check(row: &str, reader: Reader, values: &[String]) {
  for (index, input) in values.iter().enumerate() {
    let _: serde_json::Value = serde_json::from_str(input).expect("valid input");
    let result = reader(input);
    assert!(
      result.error.is_none() && result.depth == 0 && result.at == input.len(),
      "{row} {index}: {result:?}"
    );
    let text_digest = if row.starts_with("text-") {
      let mut cursor = Cursor::new(input, Limits::new());
      let text = cursor.text().expect("valid text");
      assert_eq!(text.is_escaped(), row == "text-escaped");
      Some(hash(text.raw().as_bytes()))
    } else {
      None
    };
    println!(
      "{}",
      json!({"index": index, "length": input.len(), "at": result.at,
      "depth": result.depth, "digest": result.digest, "text_digest": text_digest,
      "input_digest": hash(input.as_bytes()),
      "error": result.error.map(|e| format!("{:?}@{}", e.kind(), e.offset()))})
    );
  }
}

fn permutations(size: usize, mut seed: u64) -> Vec<Vec<usize>> {
  assert_ne!(seed, 0);
  (0..16)
    .map(|_| {
      let mut order = (0..size).collect::<Vec<_>>();
      for i in (1..size).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, seed as usize % (i + 1));
      }
      order
    })
    .collect()
}

fn timed(
  reader: Reader,
  values: &[String],
  orders: &[Vec<usize>],
  minimum_ms: u128,
) -> (u64, u64, usize) {
  let (mut passes, mut digest) = (0usize, 0usize);
  let start = Instant::now();
  loop {
    for &index in &orders[passes % orders.len()] {
      let result = reader(black_box(&values[index]));
      digest = digest.wrapping_add(result.digest).wrapping_add(result.at);
    }
    passes += 1;
    if start.elapsed().as_millis() >= minimum_ms {
      break;
    }
  }
  (
    start.elapsed().as_nanos() as u64,
    (passes * values.len()) as u64,
    black_box(digest),
  )
}

fn main() {
  let args = env::args().collect::<Vec<_>>();
  if args.get(1).map(String::as_str) == Some("probe") {
    let (tier, policy) = tier_probe();
    println!("{}", json!({"tier": tier, "policy": policy}));
    return;
  }
  assert!(
    args.len() == 4 || args.len() == 5,
    "usage: mask-tiers check|count ROW FILE; time ROW FILE SEED"
  );
  let (reader, values) = inputs(&args[2], &args[3]);
  match args[1].as_str() {
    "check" => check(&args[2], reader, &values),
    "count" => {
      let (tier, policy) = tier_probe();
      let result = reader(&values[0]);
      println!(
        "{}",
        json!({"index": 0, "tier": tier, "policy": policy,
        "length": values[0].len(), "at": result.at, "depth": result.depth,
        "digest": result.digest,
        "error": result.error.map(|e| format!("{:?}@{}", e.kind(), e.offset()))})
      );
    }
    "time" => {
      assert_eq!(args.len(), 5);
      let orders = permutations(values.len(), args[4].parse().expect("seed"));
      let (tier, policy) = tier_probe();
      let _ = timed(reader, &values, &orders, 15);
      let (nanos, calls, digest) = timed(reader, &values, &orders, 30);
      println!(
        "{}",
        json!({"elapsed_ns": nanos, "calls": calls, "digest": digest,
        "tier": tier, "policy": policy, "inputs": values.len(),
        "bytes_per_call": values.iter().map(String::len).sum::<usize>() as f64 / values.len() as f64})
      );
    }
    _ => panic!("unknown mode"),
  }
}
