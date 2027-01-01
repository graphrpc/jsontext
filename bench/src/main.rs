#![forbid(unsafe_code)]

mod common;
mod hostile;
mod measured;
mod shapes;
mod simd_json_readers;
mod tape;

use std::env;
use std::fs;
use std::hint::black_box;
use std::mem::MaybeUninit;
use std::path::Path;
use std::process;
use std::time::{Duration, Instant};

use common::{BenchOutput, CheckHasher};
use simd_json_readers::SimdReuse;

const ALL_SHAPES: &[&str] = &[
  "answer",
  "reading",
  "update",
  "layers",
  "forty-fields",
  "events",
  "request",
  "all-levels",
  "stations",
  "reading-73",
  "reading-110",
  "reading-150",
  "reading-200",
  "reading-300-sp",
  "reading-500",
  "reading-1k",
  "reading-2.6k",
  "reading-21k",
  "reading-66k",
  "tape-vars-2k",
  "tape-list-100k",
];

fn main() {
  let args: Vec<String> = env::args().collect();
  let mut do_check = false;
  let mut once = false;
  let mut row = String::new();
  let mut shape = String::new();
  let mut who = String::new();
  let mut data_dir = String::new();
  let mut warmup_ms: u64 = 15;
  let mut measure_ms: u64 = 30;
  let mut seed: u64 = 1;

  let mut i = 1;
  while i < args.len() {
    match args[i].as_str() {
      "--check" => do_check = true,
      "--once" => once = true,
      "--row" => {
        i += 1;
        row = args[i].clone();
      }
      "--shape" => {
        i += 1;
        shape = args[i].clone();
      }
      "--who" => {
        i += 1;
        who = args[i].clone();
      }
      "--data" => {
        i += 1;
        data_dir = args[i].clone();
      }
      "--warmup-ms" => {
        i += 1;
        warmup_ms = args[i].parse().expect("invalid --warmup-ms");
      }
      "--measure-ms" => {
        i += 1;
        measure_ms = args[i].parse().expect("invalid --measure-ms");
      }
      "--seed" => {
        i += 1;
        seed = args[i].parse().expect("invalid --seed");
      }
      other => {
        eprintln!("unknown argument: {other}");
        process::exit(2);
      }
    }
    i += 1;
  }

  if data_dir.is_empty() {
    eprintln!("missing --data <dir>");
    process::exit(2);
  }

  if do_check {
    run_check(Path::new(&data_dir));
    return;
  }

  if row.is_empty() || shape.is_empty() || who.is_empty() {
    eprintln!("missing --row, --shape, or --who");
    process::exit(2);
  }

  run_bench(
    Path::new(&data_dir),
    &row,
    &shape,
    &who,
    once,
    warmup_ms,
    measure_ms,
    seed,
  );
}

// ── --check verification

fn fill_padded(dst: &mut Vec<u8>, msg: &str) -> usize {
  let bytes = msg.as_bytes();
  let len = bytes.len();
  let needed = len + simd_json::INPUT_PADDING;
  if dst.len() < needed {
    dst.resize(needed, 0);
  }
  dst[..len].copy_from_slice(bytes);
  dst[len..needed].fill(0);
  needed
}

#[allow(clippy::too_many_arguments)]
fn check_all<T: BenchOutput + PartialEq + std::fmt::Debug>(
  label: &str,
  idx: usize,
  expected_hex: &str,
  js: T,
  js_table: Option<T>,
  sd: T,
  sn: T,
  sj_copy: T,
  sj_nocopy: T,
) {
  assert_eq!(js, sd, "{label}[{idx}]: jsontext != serde_json");
  assert_eq!(js, sn, "{label}[{idx}]: jsontext != sonic-rs");
  assert_eq!(js, sj_copy, "{label}[{idx}]: jsontext != simd-json-copy");
  assert_eq!(
    js, sj_nocopy,
    "{label}[{idx}]: jsontext != simd-json-nocopy"
  );
  if let Some(ref jt) = js_table {
    assert_eq!(
      &js, jt,
      "{label}[{idx}]: jsontext all-texts != all-by-table"
    );
  }
  js.assert_expected_borrows(false);
  sd.assert_expected_borrows(true);
  sn.assert_expected_borrows(true);
  sj_copy.assert_expected_borrows(false);
  sj_nocopy.assert_expected_borrows(false);
  if let Some(ref jt) = js_table {
    jt.assert_expected_borrows(false);
  }
  let fold_js = js.fast_fold();
  assert_eq!(
    fold_js,
    sd.fast_fold(),
    "{label}[{idx}]: fold mismatch serde"
  );
  assert_eq!(
    fold_js,
    sn.fast_fold(),
    "{label}[{idx}]: fold mismatch sonic"
  );
  assert_eq!(
    fold_js,
    sj_copy.fast_fold(),
    "{label}[{idx}]: fold mismatch simd-json-copy"
  );
  assert_eq!(
    fold_js,
    sj_nocopy.fast_fold(),
    "{label}[{idx}]: fold mismatch simd-json-nocopy"
  );
  if let Some(ref jt) = js_table {
    assert_eq!(
      fold_js,
      jt.fast_fold(),
      "{label}[{idx}]: fold mismatch table"
    );
  }
  let mut h = CheckHasher::new();
  js.check_hash(&mut h);
  let got = h.finish_hex();
  assert_eq!(
    got, expected_hex,
    "{label}[{idx}]: checksum mismatch against Python ({got} != {expected_hex})"
  );
  let mut h_sj = CheckHasher::new();
  sj_copy.check_hash(&mut h_sj);
  assert_eq!(
    h_sj.finish_hex(),
    expected_hex,
    "{label}[{idx}]: simd-json-copy checksum mismatch"
  );
  let mut h_sjn = CheckHasher::new();
  sj_nocopy.check_hash(&mut h_sjn);
  assert_eq!(
    h_sjn.finish_hex(),
    expected_hex,
    "{label}[{idx}]: simd-json-nocopy checksum mismatch"
  );
}

macro_rules! check_all_row {
  (
    $label:expr, $idx:expr, $chk:expr, $msg:expr,
    $scratch:expr, $padded:expr, $reuse:expr,
    $js:expr, $js_tbl:expr, $sd:expr, $sn:expr, $sj_copy:expr, $sj_nocopy:expr
  ) => {{
    let needed = fill_padded($padded, $msg);
    let js = $js;
    let js_tbl = $js_tbl;
    let sd = $sd;
    let sn = $sn;
    let sj_copy = ($sj_copy)($msg, $scratch, $reuse).unwrap();
    let sj_nocopy = ($sj_nocopy)(&mut $padded[..needed], $msg.len(), $reuse).unwrap();
    check_all($label, $idx, $chk, js, js_tbl, sd, sn, sj_copy, sj_nocopy);
  }};
}

fn run_check(data_dir: &Path) {
  let mut checked_msgs: usize = 0;
  let mut js_room: Vec<MaybeUninit<u8>> = Vec::new();
  let mut js_tbl_room: Vec<MaybeUninit<u8>> = Vec::new();
  let mut simd_scratch: Vec<u8> = Vec::new();
  let mut simd_padded: Vec<u8> = Vec::new();
  let mut simd_reuse = SimdReuse::new(1024);

  for &shape in ALL_SHAPES {
    let jsonl = fs::read_to_string(data_dir.join(format!("{shape}.jsonl")))
      .unwrap_or_else(|e| panic!("failed reading {shape}.jsonl: {e}"));
    let chks = fs::read_to_string(data_dir.join(format!("{shape}.chk")))
      .unwrap_or_else(|e| panic!("failed reading {shape}.chk: {e}"));
    let lines: Vec<&str> = jsonl.lines().collect();
    let chk_lines: Vec<&str> = chks.lines().collect();
    assert_eq!(
      lines.len(),
      chk_lines.len(),
      "{shape}: line/chk count mismatch"
    );
    assert!(!lines.is_empty(), "{shape}: no messages");

    for (idx, (&msg, &chk_line)) in lines.iter().zip(chk_lines.iter()).enumerate() {
      let parts: Vec<&str> = chk_line.split('\t').collect();
      assert_eq!(parts.len(), 4, "{shape}[{idx}]: expected 4 chk columns");
      let (c_texts, c_nums, c_few, c_tape) = (parts[0], parts[1], parts[2], parts[3]);
      let tape_only = matches!(shape, "tape-vars-2k" | "tape-list-100k");
      assert_eq!(
        c_texts != "-",
        !tape_only,
        "{shape}[{idx}]: missing text checksum"
      );
      assert_eq!(
        c_nums != "-",
        !tape_only && shape != "answer",
        "{shape}[{idx}]: missing number checksum"
      );
      assert_eq!(
        c_few != "-",
        !tape_only && shape != "reading-73",
        "{shape}[{idx}]: missing selection checksum"
      );
      assert_eq!(
        c_tape != "-",
        tape_only || shape == "request",
        "{shape}[{idx}]: missing tape checksum"
      );

      // pass & check on every shape
      let p_js = measured::measured_read_pass_jsontext(msg).unwrap();
      let c_js = measured::measured_read_check_jsontext(msg).unwrap();
      let c_sd = measured::measured_read_ignored_serde(msg).unwrap();
      let c_sn = measured::measured_read_ignored_sonic(msg).unwrap();
      let c_sj_copy =
        measured::measured_read_check_simd_copy(msg, &mut simd_scratch, &mut simd_reuse).unwrap();
      let needed = fill_padded(&mut simd_padded, msg);
      let c_sj_nocopy = measured::measured_read_check_simd_nocopy(
        &mut simd_padded[..needed],
        msg.len(),
        &mut simd_reuse,
      )
      .unwrap();
      assert_eq!(p_js, msg.len(), "{shape}[{idx}]: pass offset");
      assert_eq!(c_js, msg.len(), "{shape}[{idx}]: check len");
      assert_eq!(c_sd, msg.len(), "{shape}[{idx}]: serde ignored");
      assert_eq!(c_sn, msg.len(), "{shape}[{idx}]: sonic ignored");
      assert_eq!(c_sj_copy, msg.len(), "{shape}[{idx}]: simd-json-copy check");
      assert_eq!(
        c_sj_nocopy,
        msg.len(),
        "{shape}[{idx}]: simd-json-nocopy check"
      );

      if js_room.len() < msg.len() {
        js_room.resize(msg.len(), MaybeUninit::uninit());
        js_tbl_room.resize(msg.len(), MaybeUninit::uninit());
      }

      if c_texts != "-" {
        check_all_texts(
          shape,
          idx,
          msg,
          c_texts,
          &mut js_room[..msg.len()],
          &mut js_tbl_room[..msg.len()],
          &mut simd_scratch,
          &mut simd_padded,
          &mut simd_reuse,
        );
      }
      if c_nums != "-" {
        check_all_numbers(
          shape,
          idx,
          msg,
          c_nums,
          &mut js_room[..msg.len()],
          &mut simd_scratch,
          &mut simd_padded,
          &mut simd_reuse,
        );
      }
      if c_few != "-" {
        check_few(
          shape,
          idx,
          msg,
          c_few,
          &mut js_room[..msg.len()],
          &mut js_tbl_room[..msg.len()],
          &mut simd_scratch,
          &mut simd_padded,
          &mut simd_reuse,
        );
      }
      if c_tape != "-" {
        let t_js = measured::measured_read_tape_jsontext(msg).unwrap();
        let mut h1 = CheckHasher::new();
        t_js.check_hash(&mut h1);
        assert_eq!(h1.finish_hex(), c_tape, "tape/{shape}[{idx}] jsontext chk");
        let expected_fold = t_js.fast_fold();
        let checked_fold =
          simd_json_readers::with_tape_copy(msg, &mut simd_scratch, &mut simd_reuse, |nodes| {
            tape::assert_eq_simd_tape(&t_js, nodes);
            Ok(tape::fold_simd_tape(nodes))
          })
          .unwrap();
        assert_eq!(expected_fold, checked_fold, "tape/{shape}[{idx}] simd fold");
        let copy_fold =
          measured::measured_read_tape_simd_copy(msg, &mut simd_scratch, &mut simd_reuse).unwrap();
        let needed = fill_padded(&mut simd_padded, msg);
        let nocopy_fold = measured::measured_read_tape_simd_nocopy(
          &mut simd_padded[..needed],
          msg.len(),
          &mut simd_reuse,
        )
        .unwrap();
        assert_eq!(copy_fold, expected_fold, "tape/{shape}[{idx}] simd copy");
        assert_eq!(
          nocopy_fold, expected_fold,
          "tape/{shape}[{idx}] simd nocopy"
        );
      }
      checked_msgs += 1;
    }
  }

  if cfg!(feature = "current") || data_dir.join("hostile-all-ordinary.jsonl").exists() {
    hostile::check(data_dir);
  }

  // Verify duplicate-key rejection for jsontext tape (`{"a":1,"a":2}` -> second `"` at byte 7);
  // simd-json's tape does not check duplicate keys.
  let dup = r#"{"a":1,"a":2}"#;
  let dup_js = measured::measured_read_tape_jsontext(dup).unwrap_err();
  assert_eq!(dup_js, tape::TapeError::DuplicateKey(7));
  assert!(
    measured::measured_read_tape_simd_copy(dup, &mut simd_scratch, &mut simd_reuse).is_ok(),
    "simd-json tape unexpectedly rejected duplicate keys"
  );

  // Empirical probes documenting validation behavior across readers.
  let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
  let probes: &[(&str, &str)] = &[
    ("invalid_u_hex", r#""\uZZZZ""#),
    ("lone_high_surrogate", r#""\uD800""#),
    ("lone_low_surrogate", r#""\uDC00""#),
    ("u_eats_quote", r#""\u12"34""#),
    ("depth_200", deep.as_str()),
  ];
  for &(name, sample) in probes {
    let r_js = measured::measured_read_check_jsontext(sample).is_ok();
    let r_sd = measured::measured_read_ignored_serde(sample).is_ok();
    let r_sn = measured::measured_read_ignored_sonic(sample).is_ok();
    let r_sj_copy =
      measured::measured_read_check_simd_copy(sample, &mut simd_scratch, &mut simd_reuse).is_ok();
    let needed = fill_padded(&mut simd_padded, sample);
    let r_sj_nocopy = measured::measured_read_check_simd_nocopy(
      &mut simd_padded[..needed],
      sample.len(),
      &mut simd_reuse,
    )
    .is_ok();
    assert!(
      !r_js,
      "jsontext Checked::new unexpectedly accepted probe {name}"
    );
    assert_eq!(
      r_sj_copy, r_sj_nocopy,
      "simd-json copy/nocopy disagreed on probe {name}"
    );
    println!(
      "probe:{name} jsontext_accept={r_js} serde_json_accept={r_sd} sonic_rs_accept={r_sn} simd_json_accept={r_sj_copy}"
    );
  }

  println!(
    "check: OK ({checked_msgs} messages across {} shapes)",
    ALL_SHAPES.len()
  );
}

#[allow(clippy::too_many_arguments)]
fn check_all_texts(
  shape: &str,
  idx: usize,
  msg: &str,
  chk: &str,
  js_room: &mut [MaybeUninit<u8>],
  js_tbl_room: &mut [MaybeUninit<u8>],
  scratch: &mut Vec<u8>,
  padded: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) {
  match shape {
    "answer" => check_all_row!(
      "all-texts/answer",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_answer_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_answer_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_answer_serde(msg).unwrap(),
      measured::measured_read_all_texts_answer_sonic(msg).unwrap(),
      measured::measured_read_all_texts_answer_simd_copy,
      measured::measured_read_all_texts_answer_simd_nocopy
    ),
    "reading-73" => check_all_row!(
      "all-texts/reading-73",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading1_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading1_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading1_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading1_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading1_simd_copy,
      measured::measured_read_all_texts_reading1_simd_nocopy
    ),
    "reading-110" => check_all_row!(
      "all-texts/reading-110",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading3_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading3_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading3_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading3_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading3_simd_copy,
      measured::measured_read_all_texts_reading3_simd_nocopy
    ),
    "reading-150" => check_all_row!(
      "all-texts/reading-150",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading5_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading5_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading5_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading5_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading5_simd_copy,
      measured::measured_read_all_texts_reading5_simd_nocopy
    ),
    "reading-200" => check_all_row!(
      "all-texts/reading-200",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading7_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading7_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading7_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading7_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading7_simd_copy,
      measured::measured_read_all_texts_reading7_simd_nocopy
    ),
    "reading" | "reading-300-sp" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading10_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading10_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading10_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading10_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading10_simd_copy,
      measured::measured_read_all_texts_reading10_simd_nocopy
    ),
    "reading-500" => check_all_row!(
      "all-texts/reading-500",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading21_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading21_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading21_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading21_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading21_simd_copy,
      measured::measured_read_all_texts_reading21_simd_nocopy
    ),
    "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_reading_list_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_reading_list_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_reading_list_serde(msg).unwrap(),
      measured::measured_read_all_texts_reading_list_sonic(msg).unwrap(),
      measured::measured_read_all_texts_reading_list_simd_copy,
      measured::measured_read_all_texts_reading_list_simd_nocopy
    ),
    "update" => check_all_row!(
      "all-texts/update",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_update_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_update_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_update_serde(msg).unwrap(),
      measured::measured_read_all_texts_update_sonic(msg).unwrap(),
      measured::measured_read_all_texts_update_simd_copy,
      measured::measured_read_all_texts_update_simd_nocopy
    ),
    "layers" => check_all_row!(
      "all-texts/layers",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_layers_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_layers_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_layers_serde(msg).unwrap(),
      measured::measured_read_all_texts_layers_sonic(msg).unwrap(),
      measured::measured_read_all_texts_layers_simd_copy,
      measured::measured_read_all_texts_layers_simd_nocopy
    ),
    "forty-fields" => check_all_row!(
      "all-texts/forty-fields",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_forty_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_forty_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_forty_serde(msg).unwrap(),
      measured::measured_read_all_texts_forty_sonic(msg).unwrap(),
      measured::measured_read_all_texts_forty_simd_copy,
      measured::measured_read_all_texts_forty_simd_nocopy
    ),
    "events" => check_all_row!(
      "all-texts/events",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_events_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_events_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_events_serde(msg).unwrap(),
      measured::measured_read_all_texts_events_sonic(msg).unwrap(),
      measured::measured_read_all_texts_events_simd_copy,
      measured::measured_read_all_texts_events_simd_nocopy
    ),
    "request" => check_all_row!(
      "all-texts/request",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_request_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_request_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_request_serde(msg).unwrap(),
      measured::measured_read_all_texts_request_sonic(msg).unwrap(),
      measured::measured_read_all_texts_request_simd_copy,
      measured::measured_read_all_texts_request_simd_nocopy
    ),
    "all-levels" => check_all_row!(
      "all-texts/all-levels",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_levels_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_texts_levels_serde(msg).unwrap(),
      measured::measured_read_all_texts_levels_sonic(msg).unwrap(),
      measured::measured_read_all_texts_levels_simd_copy,
      measured::measured_read_all_texts_levels_simd_nocopy
    ),
    "stations" => check_all_row!(
      "all-texts/stations",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_texts_stations_jsontext(msg, js_room).unwrap(),
      Some(measured::measured_read_all_by_table_stations_jsontext(msg, js_tbl_room).unwrap()),
      measured::measured_read_all_texts_stations_serde(msg).unwrap(),
      measured::measured_read_all_texts_stations_sonic(msg).unwrap(),
      measured::measured_read_all_texts_stations_simd_copy,
      measured::measured_read_all_texts_stations_simd_nocopy
    ),
    other => panic!("unexpected shape in check_all_texts: {other}"),
  }
}

#[allow(clippy::too_many_arguments)]
fn check_all_numbers(
  shape: &str,
  idx: usize,
  msg: &str,
  chk: &str,
  js_room: &mut [MaybeUninit<u8>],
  scratch: &mut Vec<u8>,
  padded: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) {
  match shape {
    "reading-73" => check_all_row!(
      "all-numbers/reading-73",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading1_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading1_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading1_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading1_simd_copy,
      measured::measured_read_all_numbers_reading1_simd_nocopy
    ),
    "reading-110" => check_all_row!(
      "all-numbers/reading-110",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading3_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading3_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading3_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading3_simd_copy,
      measured::measured_read_all_numbers_reading3_simd_nocopy
    ),
    "reading-150" => check_all_row!(
      "all-numbers/reading-150",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading5_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading5_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading5_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading5_simd_copy,
      measured::measured_read_all_numbers_reading5_simd_nocopy
    ),
    "reading-200" => check_all_row!(
      "all-numbers/reading-200",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading7_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading7_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading7_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading7_simd_copy,
      measured::measured_read_all_numbers_reading7_simd_nocopy
    ),
    "reading" | "reading-300-sp" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading10_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading10_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading10_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading10_simd_copy,
      measured::measured_read_all_numbers_reading10_simd_nocopy
    ),
    "reading-500" => check_all_row!(
      "all-numbers/reading-500",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading21_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading21_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading21_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading21_simd_copy,
      measured::measured_read_all_numbers_reading21_simd_nocopy
    ),
    "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_reading_list_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_reading_list_serde(msg).unwrap(),
      measured::measured_read_all_numbers_reading_list_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_reading_list_simd_copy,
      measured::measured_read_all_numbers_reading_list_simd_nocopy
    ),
    "update" => check_all_row!(
      "all-numbers/update",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_update_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_update_serde(msg).unwrap(),
      measured::measured_read_all_numbers_update_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_update_simd_copy,
      measured::measured_read_all_numbers_update_simd_nocopy
    ),
    "layers" => check_all_row!(
      "all-numbers/layers",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_layers_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_layers_serde(msg).unwrap(),
      measured::measured_read_all_numbers_layers_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_layers_simd_copy,
      measured::measured_read_all_numbers_layers_simd_nocopy
    ),
    "forty-fields" => check_all_row!(
      "all-numbers/forty-fields",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_forty_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_forty_serde(msg).unwrap(),
      measured::measured_read_all_numbers_forty_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_forty_simd_copy,
      measured::measured_read_all_numbers_forty_simd_nocopy
    ),
    "events" => check_all_row!(
      "all-numbers/events",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_events_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_events_serde(msg).unwrap(),
      measured::measured_read_all_numbers_events_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_events_simd_copy,
      measured::measured_read_all_numbers_events_simd_nocopy
    ),
    "request" => check_all_row!(
      "all-numbers/request",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_request_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_request_serde(msg).unwrap(),
      measured::measured_read_all_numbers_request_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_request_simd_copy,
      measured::measured_read_all_numbers_request_simd_nocopy
    ),
    "all-levels" => check_all_row!(
      "all-numbers/all-levels",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_levels_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_levels_serde(msg).unwrap(),
      measured::measured_read_all_numbers_levels_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_levels_simd_copy,
      measured::measured_read_all_numbers_levels_simd_nocopy
    ),
    "stations" => check_all_row!(
      "all-numbers/stations",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_all_numbers_stations_jsontext(msg, js_room).unwrap(),
      None,
      measured::measured_read_all_numbers_stations_serde(msg).unwrap(),
      measured::measured_read_all_numbers_stations_sonic(msg).unwrap(),
      measured::measured_read_all_numbers_stations_simd_copy,
      measured::measured_read_all_numbers_stations_simd_nocopy
    ),
    other => panic!("unexpected shape in check_all_numbers: {other}"),
  }
}

#[allow(clippy::too_many_arguments)]
fn check_few(
  shape: &str,
  idx: usize,
  msg: &str,
  chk: &str,
  js_room: &mut [MaybeUninit<u8>],
  js_tbl_room: &mut [MaybeUninit<u8>],
  scratch: &mut Vec<u8>,
  padded: &mut Vec<u8>,
  reuse: &mut SimdReuse,
) {
  match shape {
    "answer" => check_all_row!(
      "few/answer",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_answer_jsontext(msg, black_box(shapes::ANSWER_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_answer_serde(msg).unwrap(),
      measured::measured_read_few_answer_sonic(msg).unwrap(),
      measured::measured_read_few_answer_simd_copy,
      measured::measured_read_few_answer_simd_nocopy
    ),
    "reading-110" => check_all_row!(
      "few/reading-110",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading3_jsontext(msg, black_box(shapes::NOW3_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_reading3_serde(msg).unwrap(),
      measured::measured_read_few_reading3_sonic(msg).unwrap(),
      measured::measured_read_few_reading_simd_copy,
      measured::measured_read_few_reading_simd_nocopy
    ),
    "reading-150" => check_all_row!(
      "few/reading-150",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading5_jsontext(msg, black_box(shapes::NOW5_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_reading5_serde(msg).unwrap(),
      measured::measured_read_few_reading5_sonic(msg).unwrap(),
      measured::measured_read_few_reading_simd_copy,
      measured::measured_read_few_reading_simd_nocopy
    ),
    "reading-200" => check_all_row!(
      "few/reading-200",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading7_jsontext(msg, black_box(shapes::NOW7_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_reading7_serde(msg).unwrap(),
      measured::measured_read_few_reading7_sonic(msg).unwrap(),
      measured::measured_read_few_reading_simd_copy,
      measured::measured_read_few_reading_simd_nocopy
    ),
    "reading" | "reading-300-sp" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading10_jsontext(
        msg,
        black_box(shapes::NOW10_FEW_MASK),
        js_room
      )
      .unwrap(),
      None,
      measured::measured_read_few_reading10_serde(msg).unwrap(),
      measured::measured_read_few_reading10_sonic(msg).unwrap(),
      measured::measured_read_few_reading_simd_copy,
      measured::measured_read_few_reading_simd_nocopy
    ),
    "reading-500" => check_all_row!(
      "few/reading-500",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading21_jsontext(
        msg,
        black_box(shapes::NOW10_FEW_MASK),
        js_room
      )
      .unwrap(),
      None,
      measured::measured_read_few_reading21_serde(msg).unwrap(),
      measured::measured_read_few_reading21_sonic(msg).unwrap(),
      measured::measured_read_few_reading_simd_copy,
      measured::measured_read_few_reading_simd_nocopy
    ),
    "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k" => check_all_row!(
      shape,
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_reading_list_jsontext(
        msg,
        black_box(shapes::NOW10_FEW_MASK),
        js_room
      )
      .unwrap(),
      None,
      measured::measured_read_few_reading_list_serde(msg).unwrap(),
      measured::measured_read_few_reading_list_sonic(msg).unwrap(),
      measured::measured_read_few_reading_list_simd_copy,
      measured::measured_read_few_reading_list_simd_nocopy
    ),
    "update" => check_all_row!(
      "few/update",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_update_jsontext(msg, black_box(shapes::UPDATE_FEW_MASK)).unwrap(),
      None,
      measured::measured_read_few_update_serde(msg).unwrap(),
      measured::measured_read_few_update_sonic(msg).unwrap(),
      measured::measured_read_few_update_simd_copy,
      measured::measured_read_few_update_simd_nocopy
    ),
    "layers" => check_all_row!(
      "few/layers",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_layers_jsontext(msg, black_box(shapes::LAYERS_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_layers_serde(msg).unwrap(),
      measured::measured_read_few_layers_sonic(msg).unwrap(),
      measured::measured_read_few_layers_simd_copy,
      measured::measured_read_few_layers_simd_nocopy
    ),
    "forty-fields" => check_all_row!(
      "few/forty-fields",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_forty_jsontext(msg, black_box(shapes::FORTY_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_forty_serde(msg).unwrap(),
      measured::measured_read_few_forty_sonic(msg).unwrap(),
      measured::measured_read_few_forty_simd_copy,
      measured::measured_read_few_forty_simd_nocopy
    ),
    "events" => check_all_row!(
      "few/events",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_events_jsontext(msg, black_box(shapes::EVENTS_FEW_MASK), js_room)
        .unwrap(),
      None,
      measured::measured_read_few_events_serde(msg).unwrap(),
      measured::measured_read_few_events_sonic(msg).unwrap(),
      measured::measured_read_few_events_simd_copy,
      measured::measured_read_few_events_simd_nocopy
    ),
    "request" => check_all_row!(
      "few/request",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_request_jsontext(
        msg,
        black_box(shapes::REQUEST_FEW_MASK),
        js_room
      )
      .unwrap(),
      None,
      measured::measured_read_few_request_serde(msg).unwrap(),
      measured::measured_read_few_request_sonic(msg).unwrap(),
      measured::measured_read_few_request_simd_copy,
      measured::measured_read_few_request_simd_nocopy
    ),
    "all-levels" => check_all_row!(
      "few/all-levels",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_levels_jsontext(msg, black_box(shapes::LEVELS_FEW_MASK), js_room)
        .unwrap(),
      Some(
        measured::measured_read_few100_levels_jsontext(
          msg,
          black_box(shapes::LEVELS_FEW100_MASK),
          js_tbl_room
        )
        .unwrap(),
      ),
      measured::measured_read_few_levels_serde(msg).unwrap(),
      measured::measured_read_few_levels_sonic(msg).unwrap(),
      measured::measured_read_few_levels_simd_copy,
      measured::measured_read_few_levels_simd_nocopy
    ),
    "stations" => check_all_row!(
      "few/stations",
      idx,
      chk,
      msg,
      scratch,
      padded,
      reuse,
      measured::measured_read_few_stations_jsontext(
        msg,
        black_box(shapes::NOW10_FEW_MASK),
        js_room
      )
      .unwrap(),
      None,
      measured::measured_read_few_stations_serde(msg).unwrap(),
      measured::measured_read_few_stations_sonic(msg).unwrap(),
      measured::measured_read_few_stations_simd_copy,
      measured::measured_read_few_stations_simd_nocopy
    ),
    other => panic!("unexpected shape in check_few: {other}"),
  }
}

// ── Benchmark driver

fn xorshift64(state: &mut u64) -> u64 {
  let mut x = *state;
  x ^= x << 13;
  x ^= x >> 7;
  x ^= x << 17;
  *state = x;
  x
}

fn shuffle(order: &mut [usize], rng: &mut u64) {
  for i in (1..order.len()).rev() {
    let j = (xorshift64(rng) as usize) % (i + 1);
    order.swap(i, j);
  }
}

fn drive<F: FnMut(&str) -> u64>(
  msgs: &[&str],
  once: bool,
  warmup_ms: u64,
  measure_ms: u64,
  seed: u64,
  mut f: F,
) {
  let n = msgs.len();
  let pass_bytes: u64 = msgs.iter().map(|m| m.len() as u64).sum();

  if once {
    let mut sum = 0u64;
    for &msg in msgs {
      sum = sum.wrapping_add(f(msg));
    }
    println!("bytes={pass_bytes} msgs={n} sum={sum}");
    return;
  }

  let mut rng = seed.wrapping_add(0x9E37_79B9_7F4A_7C15).max(1);
  let mut order: Vec<usize> = (0..n).collect();
  let mut sum = 0u64;

  // Shuffle outside the timed interval, and time complete passes.
  let warm_goal = Duration::from_millis(warmup_ms);
  let mut warm_elapsed = Duration::ZERO;
  while warm_elapsed < warm_goal {
    shuffle(&mut order, &mut rng);
    let start = Instant::now();
    for &index in &order {
      sum = sum.wrapping_add(f(msgs[index]));
    }
    warm_elapsed += start.elapsed();
  }

  let _ = black_box(sum);
  sum = 0;
  rng = seed.wrapping_add(0xD1B5_4A32_D192_ED03).max(1);
  for (index, place) in order.iter_mut().enumerate() {
    *place = index;
  }

  let goal = Duration::from_millis(measure_ms);
  let mut total_msgs = 0u64;
  let mut total_bytes = 0u64;
  let mut elapsed = Duration::ZERO;
  loop {
    shuffle(&mut order, &mut rng);
    let start = Instant::now();
    for &index in &order {
      sum = sum.wrapping_add(f(msgs[index]));
    }
    elapsed += start.elapsed();
    total_msgs += n as u64;
    total_bytes += pass_bytes;
    if elapsed >= goal {
      break;
    }
  }
  let elapsed_ns = elapsed.as_nanos() as u64;
  let ns_per_msg = elapsed_ns as f64 / total_msgs as f64;
  let bytes_per_msg = total_bytes as f64 / total_msgs as f64;
  println!(
    "ns_per_msg={ns_per_msg:.4} bytes_per_msg={bytes_per_msg:.2} total_msgs={total_msgs} total_bytes={total_bytes} elapsed_ns={elapsed_ns} sum={sum}"
  );
}

fn drive_mut_padded<F: FnMut(&mut [u8], usize) -> u64>(
  msgs: &[&str],
  once: bool,
  warmup_ms: u64,
  measure_ms: u64,
  seed: u64,
  mut f: F,
) {
  let n = msgs.len();
  let pass_bytes: u64 = msgs.iter().map(|m| m.len() as u64).sum();

  // Pack all messages into one contiguous buffer so layout matches `jsonl`
  // while giving each message its own trailing `INPUT_PADDING` bytes.
  let pad = simd_json::INPUT_PADDING;
  let mut spans: Vec<(usize, usize)> = Vec::with_capacity(n);
  let mut total_buf_len = 0usize;
  for &msg in msgs {
    let start = total_buf_len;
    let len = msg.len();
    spans.push((start, len));
    total_buf_len += len + pad;
  }
  let mut pristine = vec![0u8; total_buf_len];
  for (&msg, &(start, len)) in msgs.iter().zip(&spans) {
    pristine[start..start + len].copy_from_slice(msg.as_bytes());
  }
  let mut working = pristine.clone();

  if once {
    let mut sum = 0u64;
    for &(start, len) in &spans {
      sum = sum.wrapping_add(f(&mut working[start..start + len + pad], len));
    }
    println!("bytes={pass_bytes} msgs={n} sum={sum}");
    return;
  }

  let mut rng = seed.wrapping_add(0x9E37_79B9_7F4A_7C15).max(1);
  let mut order: Vec<usize> = (0..n).collect();
  let mut sum = 0u64;

  // Shuffle and restore pristine bytes outside the timed interval; each pass visits
  // every message index once so every call parses fresh unmutated bytes.
  let warm_goal = Duration::from_millis(warmup_ms);
  let mut warm_elapsed = Duration::ZERO;
  while warm_elapsed < warm_goal {
    shuffle(&mut order, &mut rng);
    working.copy_from_slice(&pristine);
    let start = Instant::now();
    for &index in &order {
      let (off, len) = spans[index];
      sum = sum.wrapping_add(f(&mut working[off..off + len + pad], len));
    }
    warm_elapsed += start.elapsed();
  }

  let _ = black_box(sum);
  sum = 0;
  rng = seed.wrapping_add(0xD1B5_4A32_D192_ED03).max(1);
  for (index, place) in order.iter_mut().enumerate() {
    *place = index;
  }

  let goal = Duration::from_millis(measure_ms);
  let mut total_msgs = 0u64;
  let mut total_bytes = 0u64;
  let mut elapsed = Duration::ZERO;
  loop {
    shuffle(&mut order, &mut rng);
    working.copy_from_slice(&pristine);
    let start = Instant::now();
    for &index in &order {
      let (off, len) = spans[index];
      sum = sum.wrapping_add(f(&mut working[off..off + len + pad], len));
    }
    elapsed += start.elapsed();
    total_msgs += n as u64;
    total_bytes += pass_bytes;
    if elapsed >= goal {
      break;
    }
  }
  let elapsed_ns = elapsed.as_nanos() as u64;
  let ns_per_msg = elapsed_ns as f64 / total_msgs as f64;
  let bytes_per_msg = total_bytes as f64 / total_msgs as f64;
  println!(
    "ns_per_msg={ns_per_msg:.4} bytes_per_msg={bytes_per_msg:.2} total_msgs={total_msgs} total_bytes={total_bytes} elapsed_ns={elapsed_ns} sum={sum}"
  );
}

macro_rules! run_js_out {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr) => {{
    let max_len = $msgs.iter().map(|m| m.len()).max().unwrap_or(0);
    let mut room = vec![MaybeUninit::<u8>::uninit(); max_len];
    drive($msgs, $once, $w, $m, $s, |msg| {
      let val = ($call)(black_box(msg), &mut room).expect("parse failed");
      val.fast_fold()
    })
  }};
}

macro_rules! run_js_few_out {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr, $mask:expr) => {{
    let max_len = $msgs.iter().map(|m| m.len()).max().unwrap_or(0);
    let mut room = vec![MaybeUninit::<u8>::uninit(); max_len];
    drive($msgs, $once, $w, $m, $s, |msg| {
      let val = ($call)(black_box(msg), black_box($mask), &mut room).expect("parse failed");
      val.fast_fold()
    })
  }};
}

macro_rules! run_out {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr) => {
    drive($msgs, $once, $w, $m, $s, |msg| {
      let val = ($call)(black_box(msg)).expect("parse failed");
      val.fast_fold()
    })
  };
}

macro_rules! run_few_out {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr, $mask:expr) => {
    drive($msgs, $once, $w, $m, $s, |msg| {
      let val = ($call)(black_box(msg), black_box($mask)).expect("parse failed");
      val.fast_fold()
    })
  };
}

macro_rules! run_simd_copy {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr) => {{
    let max_len = $msgs.iter().map(|m| m.len()).max().unwrap_or(0);
    let mut scratch = vec![0u8; max_len + simd_json::INPUT_PADDING];
    let mut reuse = SimdReuse::new(max_len);
    drive($msgs, $once, $w, $m, $s, |msg| {
      let val = ($call)(black_box(msg), &mut scratch, &mut reuse).expect("parse failed");
      val.fast_fold()
    })
  }};
}

macro_rules! run_simd_nocopy {
  ($msgs:expr, $once:expr, $w:expr, $m:expr, $s:expr, $call:expr) => {{
    let max_len = $msgs.iter().map(|m| m.len()).max().unwrap_or(0);
    let mut reuse = SimdReuse::new(max_len);
    drive_mut_padded($msgs, $once, $w, $m, $s, |padded, len| {
      let val = ($call)(black_box(padded), black_box(len), &mut reuse).expect("parse failed");
      val.fast_fold()
    })
  }};
}

#[allow(clippy::too_many_arguments)]
fn run_bench(
  data_dir: &Path,
  row: &str,
  shape: &str,
  who: &str,
  once: bool,
  warmup_ms: u64,
  measure_ms: u64,
  seed: u64,
) {
  let jsonl = fs::read_to_string(data_dir.join(format!("{shape}.jsonl")))
    .unwrap_or_else(|e| panic!("failed reading {shape}.jsonl: {e}"));
  let msgs: Vec<&str> = jsonl.lines().collect();
  assert!(!msgs.is_empty(), "empty shape file: {shape}");

  match (row, shape, who) {
    (row, shape, "jsontext") if shape.starts_with("hostile-") => {
      let reader = hostile::reader(row).expect("unknown hostile reader");
      drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
        reader(black_box(msg)).expect("hostile read failed") as u64
      })
    }
    // pass & check
    ("pass", _, "jsontext") => drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
      measured::measured_read_pass_jsontext(black_box(msg)).expect("pass failed") as u64
    }),
    ("check", _, "jsontext") => drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
      measured::measured_read_check_jsontext(black_box(msg)).expect("check failed") as u64
    }),
    ("pass" | "check", _, "serde_json") => drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
      measured::measured_read_ignored_serde(black_box(msg)).expect("serde ignored failed") as u64
    }),
    ("pass" | "check", _, "sonic-rs") => drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
      measured::measured_read_ignored_sonic(black_box(msg)).expect("sonic ignored failed") as u64
    }),
    ("pass" | "check", _, "simd-json-copy") => {
      let max_len = msgs.iter().map(|m| m.len()).max().unwrap_or(0);
      let mut scratch = vec![0u8; max_len + simd_json::INPUT_PADDING];
      let mut reuse = SimdReuse::new(max_len);
      drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
        measured::measured_read_check_simd_copy(black_box(msg), &mut scratch, &mut reuse)
          .expect("simd-json copy check failed") as u64
      })
    }
    ("pass" | "check", _, "simd-json-nocopy") => {
      let max_len = msgs.iter().map(|m| m.len()).max().unwrap_or(0);
      let mut reuse = SimdReuse::new(max_len);
      drive_mut_padded(&msgs, once, warmup_ms, measure_ms, seed, |padded, len| {
        measured::measured_read_check_simd_nocopy(black_box(padded), black_box(len), &mut reuse)
          .expect("simd-json nocopy check failed") as u64
      })
    }

    // tape
    ("tape", "request" | "tape-vars-2k" | "tape-list-100k", "jsontext") => {
      drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
        let t = measured::measured_read_tape_jsontext(black_box(msg)).expect("tape failed");
        t.fast_fold()
      })
    }
    ("tape", "request" | "tape-vars-2k" | "tape-list-100k", "simd-json-copy") => {
      let max_len = msgs.iter().map(|m| m.len()).max().unwrap_or(0);
      let mut scratch = vec![0u8; max_len + simd_json::INPUT_PADDING];
      let mut reuse = SimdReuse::new(max_len);
      drive(&msgs, once, warmup_ms, measure_ms, seed, |msg| {
        measured::measured_read_tape_simd_copy(black_box(msg), &mut scratch, &mut reuse)
          .expect("simd-json copy tape failed")
      })
    }
    ("tape", "request" | "tape-vars-2k" | "tape-list-100k", "simd-json-nocopy") => {
      let max_len = msgs.iter().map(|m| m.len()).max().unwrap_or(0);
      let mut reuse = SimdReuse::new(max_len);
      drive_mut_padded(&msgs, once, warmup_ms, measure_ms, seed, |padded, len| {
        measured::measured_read_tape_simd_nocopy(black_box(padded), black_box(len), &mut reuse)
          .expect("simd-json nocopy tape failed")
      })
    }

    // all-texts
    ("all-texts", "answer", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_answer_jsontext
    ),
    ("all-by-table", "answer", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_answer_jsontext
    ),
    ("all-texts" | "all-by-table", "answer", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_answer_serde
    ),
    ("all-texts" | "all-by-table", "answer", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_answer_sonic
    ),

    ("all-texts", "reading-73", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading1_jsontext
    ),
    ("all-by-table", "reading-73", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading1_jsontext
    ),
    ("all-texts" | "all-by-table", "reading-73", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading1_serde
    ),
    ("all-texts" | "all-by-table", "reading-73", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading1_sonic
    ),

    ("all-texts", "reading-110", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading3_jsontext
    ),
    ("all-by-table", "reading-110", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading3_jsontext
    ),
    ("all-texts" | "all-by-table", "reading-110", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading3_serde
    ),
    ("all-texts" | "all-by-table", "reading-110", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading3_sonic
    ),

    ("all-texts", "reading-150", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading5_jsontext
    ),
    ("all-by-table", "reading-150", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading5_jsontext
    ),
    ("all-texts" | "all-by-table", "reading-150", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading5_serde
    ),
    ("all-texts" | "all-by-table", "reading-150", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading5_sonic
    ),

    ("all-texts", "reading-200", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading7_jsontext
    ),
    ("all-by-table", "reading-200", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading7_jsontext
    ),
    ("all-texts" | "all-by-table", "reading-200", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading7_serde
    ),
    ("all-texts" | "all-by-table", "reading-200", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading7_sonic
    ),

    ("all-texts", "reading" | "reading-300-sp", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading10_jsontext
    ),
    ("all-by-table", "reading" | "reading-300-sp", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading10_jsontext
    ),
    ("all-texts" | "all-by-table", "reading" | "reading-300-sp", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading10_serde
    ),
    ("all-texts" | "all-by-table", "reading" | "reading-300-sp", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading10_sonic
    ),

    ("all-texts", "reading-500", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading21_jsontext
    ),
    ("all-by-table", "reading-500", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_reading21_jsontext
    ),
    ("all-texts" | "all-by-table", "reading-500", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading21_serde
    ),
    ("all-texts" | "all-by-table", "reading-500", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading21_sonic
    ),

    ("all-texts", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "jsontext") => {
      run_js_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_texts_reading_list_jsontext
      )
    }
    ("all-by-table", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "jsontext") => {
      run_js_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_by_table_reading_list_jsontext
      )
    }
    (
      "all-texts" | "all-by-table",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "serde_json",
    ) => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading_list_serde
    ),
    (
      "all-texts" | "all-by-table",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "sonic-rs",
    ) => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading_list_sonic
    ),

    ("all-texts", "update", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_update_jsontext
    ),
    ("all-by-table", "update", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_update_jsontext
    ),
    ("all-texts" | "all-by-table", "update", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_update_serde
    ),
    ("all-texts" | "all-by-table", "update", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_update_sonic
    ),

    ("all-texts", "layers", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_layers_jsontext
    ),
    ("all-by-table", "layers", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_layers_jsontext
    ),
    ("all-texts" | "all-by-table", "layers", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_layers_serde
    ),
    ("all-texts" | "all-by-table", "layers", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_layers_sonic
    ),

    ("all-texts", "forty-fields", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_forty_jsontext
    ),
    ("all-by-table", "forty-fields", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_forty_jsontext
    ),
    ("all-texts" | "all-by-table", "forty-fields", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_forty_serde
    ),
    ("all-texts" | "all-by-table", "forty-fields", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_forty_sonic
    ),

    ("all-texts", "events", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_events_jsontext
    ),
    ("all-by-table", "events", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_events_jsontext
    ),
    ("all-texts" | "all-by-table", "events", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_events_serde
    ),
    ("all-texts" | "all-by-table", "events", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_events_sonic
    ),

    ("all-texts", "request", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_request_jsontext
    ),
    ("all-by-table", "request", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_request_jsontext
    ),
    ("all-texts" | "all-by-table", "request", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_request_serde
    ),
    ("all-texts" | "all-by-table", "request", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_request_sonic
    ),

    ("all-texts", "all-levels", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_levels_jsontext
    ),
    ("all-texts", "all-levels", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_levels_serde
    ),
    ("all-texts", "all-levels", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_levels_sonic
    ),

    ("all-texts", "stations", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_stations_jsontext
    ),
    ("all-by-table", "stations", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_by_table_stations_jsontext
    ),
    ("all-texts" | "all-by-table", "stations", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_stations_serde
    ),
    ("all-texts" | "all-by-table", "stations", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_stations_sonic
    ),

    // all-numbers
    ("all-numbers", "reading-73", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading1_jsontext
    ),
    ("all-numbers", "reading-73", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading1_serde
    ),
    ("all-numbers", "reading-73", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading1_sonic
    ),

    ("all-numbers", "reading-110", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading3_jsontext
    ),
    ("all-numbers", "reading-110", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading3_serde
    ),
    ("all-numbers", "reading-110", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading3_sonic
    ),

    ("all-numbers", "reading-150", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading5_jsontext
    ),
    ("all-numbers", "reading-150", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading5_serde
    ),
    ("all-numbers", "reading-150", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading5_sonic
    ),

    ("all-numbers", "reading-200", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading7_jsontext
    ),
    ("all-numbers", "reading-200", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading7_serde
    ),
    ("all-numbers", "reading-200", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading7_sonic
    ),

    ("all-numbers", "reading" | "reading-300-sp", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading10_jsontext
    ),
    ("all-numbers", "reading" | "reading-300-sp", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading10_serde
    ),
    ("all-numbers", "reading" | "reading-300-sp", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading10_sonic
    ),

    ("all-numbers", "reading-500", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading21_jsontext
    ),
    ("all-numbers", "reading-500", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading21_serde
    ),
    ("all-numbers", "reading-500", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading21_sonic
    ),

    ("all-numbers", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "jsontext") => {
      run_js_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_numbers_reading_list_jsontext
      )
    }
    (
      "all-numbers",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "serde_json",
    ) => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading_list_serde
    ),
    ("all-numbers", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "sonic-rs") => {
      run_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_numbers_reading_list_sonic
      )
    }

    ("all-numbers", "update", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_update_jsontext
    ),
    ("all-numbers", "update", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_update_serde
    ),
    ("all-numbers", "update", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_update_sonic
    ),

    ("all-numbers", "layers", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_layers_jsontext
    ),
    ("all-numbers", "layers", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_layers_serde
    ),
    ("all-numbers", "layers", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_layers_sonic
    ),

    ("all-numbers", "forty-fields", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_forty_jsontext
    ),
    ("all-numbers", "forty-fields", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_forty_serde
    ),
    ("all-numbers", "forty-fields", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_forty_sonic
    ),

    ("all-numbers", "events", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_events_jsontext
    ),
    ("all-numbers", "events", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_events_serde
    ),
    ("all-numbers", "events", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_events_sonic
    ),

    ("all-numbers", "request", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_request_jsontext
    ),
    ("all-numbers", "request", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_request_serde
    ),
    ("all-numbers", "request", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_request_sonic
    ),

    ("all-numbers", "all-levels", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_levels_jsontext
    ),
    ("all-numbers", "all-levels", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_levels_serde
    ),
    ("all-numbers", "all-levels", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_levels_sonic
    ),

    ("all-numbers", "stations", "jsontext") => run_js_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_stations_jsontext
    ),
    ("all-numbers", "stations", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_stations_serde
    ),
    ("all-numbers", "stations", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_stations_sonic
    ),

    // few & few-100
    ("few", "answer", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_answer_jsontext,
      shapes::ANSWER_FEW_MASK
    ),
    ("few", "answer", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_answer_serde
    ),
    ("few", "answer", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_answer_sonic
    ),

    ("few", "reading-110", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading3_jsontext,
      shapes::NOW3_FEW_MASK
    ),
    ("few", "reading-110", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading3_serde
    ),
    ("few", "reading-110", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading3_sonic
    ),

    ("few", "reading-150", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading5_jsontext,
      shapes::NOW5_FEW_MASK
    ),
    ("few", "reading-150", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading5_serde
    ),
    ("few", "reading-150", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading5_sonic
    ),

    ("few", "reading-200", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading7_jsontext,
      shapes::NOW7_FEW_MASK
    ),
    ("few", "reading-200", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading7_serde
    ),
    ("few", "reading-200", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading7_sonic
    ),

    ("few", "reading" | "reading-300-sp", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading10_jsontext,
      shapes::NOW10_FEW_MASK
    ),
    ("few", "reading" | "reading-300-sp", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading10_serde
    ),
    ("few", "reading" | "reading-300-sp", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading10_sonic
    ),

    ("few", "reading-500", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading21_jsontext,
      shapes::NOW10_FEW_MASK
    ),
    ("few", "reading-500", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading21_serde
    ),
    ("few", "reading-500", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading21_sonic
    ),

    ("few", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "jsontext") => {
      run_js_few_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_few_reading_list_jsontext,
        shapes::NOW10_FEW_MASK
      )
    }
    ("few", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "serde_json") => {
      run_out!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_few_reading_list_serde
      )
    }
    ("few", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading_list_sonic
    ),

    ("few", "update", "jsontext") => run_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_update_jsontext,
      shapes::UPDATE_FEW_MASK
    ),
    ("few", "update", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_update_serde
    ),
    ("few", "update", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_update_sonic
    ),

    ("few", "layers", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_layers_jsontext,
      shapes::LAYERS_FEW_MASK
    ),
    ("few", "layers", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_layers_serde
    ),
    ("few", "layers", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_layers_sonic
    ),

    ("few", "forty-fields", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_forty_jsontext,
      shapes::FORTY_FEW_MASK
    ),
    ("few", "forty-fields", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_forty_serde
    ),
    ("few", "forty-fields", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_forty_sonic
    ),

    ("few", "events", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_events_jsontext,
      shapes::EVENTS_FEW_MASK
    ),
    ("few", "events", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_events_serde
    ),
    ("few", "events", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_events_sonic
    ),

    ("few", "request", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_request_jsontext,
      shapes::REQUEST_FEW_MASK
    ),
    ("few", "request", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_request_serde
    ),
    ("few", "request", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_request_sonic
    ),

    ("few", "all-levels", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_levels_jsontext,
      shapes::LEVELS_FEW_MASK
    ),
    ("few-100", "all-levels", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few100_levels_jsontext,
      shapes::LEVELS_FEW100_MASK
    ),
    ("few" | "few-100", "all-levels", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_levels_serde
    ),
    ("few" | "few-100", "all-levels", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_levels_sonic
    ),

    ("few", "stations", "jsontext") => run_js_few_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_stations_jsontext,
      shapes::NOW10_FEW_MASK
    ),
    ("few", "stations", "serde_json") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_stations_serde
    ),
    ("few", "stations", "sonic-rs") => run_out!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_stations_sonic
    ),

    // simd-json all-texts (copy & no-copy)
    ("all-texts" | "all-by-table", "answer", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_answer_simd_copy
    ),
    ("all-texts" | "all-by-table", "answer", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_answer_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "reading-73", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading1_simd_copy
    ),
    ("all-texts" | "all-by-table", "reading-73", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading1_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "reading-110", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading3_simd_copy
    ),
    ("all-texts" | "all-by-table", "reading-110", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading3_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "reading-150", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading5_simd_copy
    ),
    ("all-texts" | "all-by-table", "reading-150", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading5_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "reading-200", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading7_simd_copy
    ),
    ("all-texts" | "all-by-table", "reading-200", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading7_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "reading" | "reading-300-sp", "simd-json-copy") => {
      run_simd_copy!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_texts_reading10_simd_copy
      )
    }
    ("all-texts" | "all-by-table", "reading" | "reading-300-sp", "simd-json-nocopy") => {
      run_simd_nocopy!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_all_texts_reading10_simd_nocopy
      )
    }
    ("all-texts" | "all-by-table", "reading-500", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading21_simd_copy
    ),
    ("all-texts" | "all-by-table", "reading-500", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading21_simd_nocopy
    ),
    (
      "all-texts" | "all-by-table",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "simd-json-copy",
    ) => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading_list_simd_copy
    ),
    (
      "all-texts" | "all-by-table",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "simd-json-nocopy",
    ) => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_reading_list_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "update", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_update_simd_copy
    ),
    ("all-texts" | "all-by-table", "update", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_update_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "layers", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_layers_simd_copy
    ),
    ("all-texts" | "all-by-table", "layers", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_layers_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "forty-fields", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_forty_simd_copy
    ),
    ("all-texts" | "all-by-table", "forty-fields", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_forty_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "events", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_events_simd_copy
    ),
    ("all-texts" | "all-by-table", "events", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_events_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "request", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_request_simd_copy
    ),
    ("all-texts" | "all-by-table", "request", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_request_simd_nocopy
    ),
    ("all-texts", "all-levels", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_levels_simd_copy
    ),
    ("all-texts", "all-levels", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_levels_simd_nocopy
    ),
    ("all-texts" | "all-by-table", "stations", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_stations_simd_copy
    ),
    ("all-texts" | "all-by-table", "stations", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_texts_stations_simd_nocopy
    ),

    // simd-json all-numbers (copy & no-copy)
    ("all-numbers", "reading-73", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading1_simd_copy
    ),
    ("all-numbers", "reading-73", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading1_simd_nocopy
    ),
    ("all-numbers", "reading-110", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading3_simd_copy
    ),
    ("all-numbers", "reading-110", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading3_simd_nocopy
    ),
    ("all-numbers", "reading-150", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading5_simd_copy
    ),
    ("all-numbers", "reading-150", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading5_simd_nocopy
    ),
    ("all-numbers", "reading-200", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading7_simd_copy
    ),
    ("all-numbers", "reading-200", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading7_simd_nocopy
    ),
    ("all-numbers", "reading" | "reading-300-sp", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading10_simd_copy
    ),
    ("all-numbers", "reading" | "reading-300-sp", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading10_simd_nocopy
    ),
    ("all-numbers", "reading-500", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading21_simd_copy
    ),
    ("all-numbers", "reading-500", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading21_simd_nocopy
    ),
    (
      "all-numbers",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "simd-json-copy",
    ) => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading_list_simd_copy
    ),
    (
      "all-numbers",
      "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k",
      "simd-json-nocopy",
    ) => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_reading_list_simd_nocopy
    ),
    ("all-numbers", "update", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_update_simd_copy
    ),
    ("all-numbers", "update", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_update_simd_nocopy
    ),
    ("all-numbers", "layers", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_layers_simd_copy
    ),
    ("all-numbers", "layers", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_layers_simd_nocopy
    ),
    ("all-numbers", "forty-fields", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_forty_simd_copy
    ),
    ("all-numbers", "forty-fields", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_forty_simd_nocopy
    ),
    ("all-numbers", "events", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_events_simd_copy
    ),
    ("all-numbers", "events", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_events_simd_nocopy
    ),
    ("all-numbers", "request", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_request_simd_copy
    ),
    ("all-numbers", "request", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_request_simd_nocopy
    ),
    ("all-numbers", "all-levels", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_levels_simd_copy
    ),
    ("all-numbers", "all-levels", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_levels_simd_nocopy
    ),
    ("all-numbers", "stations", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_stations_simd_copy
    ),
    ("all-numbers", "stations", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_all_numbers_stations_simd_nocopy
    ),

    // simd-json few & few-100 (copy & no-copy)
    ("few", "answer", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_answer_simd_copy
    ),
    ("few", "answer", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_answer_simd_nocopy
    ),
    (
      "few",
      "reading-110" | "reading-150" | "reading-200" | "reading" | "reading-300-sp" | "reading-500",
      "simd-json-copy",
    ) => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading_simd_copy
    ),
    (
      "few",
      "reading-110" | "reading-150" | "reading-200" | "reading" | "reading-300-sp" | "reading-500",
      "simd-json-nocopy",
    ) => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_reading_simd_nocopy
    ),
    ("few", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "simd-json-copy") => {
      run_simd_copy!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_few_reading_list_simd_copy
      )
    }
    ("few", "reading-1k" | "reading-2.6k" | "reading-21k" | "reading-66k", "simd-json-nocopy") => {
      run_simd_nocopy!(
        &msgs,
        once,
        warmup_ms,
        measure_ms,
        seed,
        measured::measured_read_few_reading_list_simd_nocopy
      )
    }
    ("few", "update", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_update_simd_copy
    ),
    ("few", "update", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_update_simd_nocopy
    ),
    ("few", "layers", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_layers_simd_copy
    ),
    ("few", "layers", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_layers_simd_nocopy
    ),
    ("few", "forty-fields", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_forty_simd_copy
    ),
    ("few", "forty-fields", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_forty_simd_nocopy
    ),
    ("few", "events", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_events_simd_copy
    ),
    ("few", "events", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_events_simd_nocopy
    ),
    ("few", "request", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_request_simd_copy
    ),
    ("few", "request", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_request_simd_nocopy
    ),
    ("few" | "few-100", "all-levels", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_levels_simd_copy
    ),
    ("few" | "few-100", "all-levels", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_levels_simd_nocopy
    ),
    ("few", "stations", "simd-json-copy") => run_simd_copy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_stations_simd_copy
    ),
    ("few", "stations", "simd-json-nocopy") => run_simd_nocopy!(
      &msgs,
      once,
      warmup_ms,
      measure_ms,
      seed,
      measured::measured_read_few_stations_simd_nocopy
    ),

    _ => {
      eprintln!("unsupported combination: row={row} shape={shape} who={who}");
      process::exit(2);
    }
  }
}
