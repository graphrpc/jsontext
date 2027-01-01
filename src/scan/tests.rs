use std::vec::Vec;

use super::*;

/// A scan, and the test that it makes for one byte.
type Scan = (fn(&[u8], usize) -> usize, fn(u8) -> bool);

const SCANS: [Scan; 3] = [
  (text, |byte| byte < 0x20 || byte == b'"' || byte == b'\\'),
  (digits, |byte| !byte.is_ascii_digit()),
  (blanks, |byte| !b" \t\n\r".contains(&byte)),
];

fn compare(bytes: &[u8]) {
  for (scan, ends) in SCANS {
    for at in 0..=bytes.len() {
      let plain = bytes[at..].iter().position(|&byte| ends(byte));
      let plain = plain.map_or(bytes.len(), |distance| at + distance);
      assert_eq!(scan(bytes, at), plain, "{bytes:?} from {at}");
    }
  }
}

/// Two bytes side by side, all of them, among bytes that none of the scans stops at or all do. A
/// mark that borrows from the byte below it shows here.
#[test]
fn every_pair_of_bytes() {
  let step = if cfg!(miri) { 37 } else { 1 };
  for first in (0..=u8::MAX).step_by(step) {
    for second in 0..=u8::MAX {
      for filler in *b" 0a" {
        let mut bytes = [filler; 10];
        bytes[3] = first;
        bytes[4] = second;
        compare(&bytes);
      }
    }
  }
}

/// The first byte that counts, at every place of runs of up to three words.
#[test]
fn every_length() {
  for filler in *b" 0a" {
    for length in 0..26 {
      let mut bytes: Vec<u8> = [filler].repeat(length);
      compare(&bytes);
      for at in 0..length {
        for stop in [b'"', b'\\', 0x1F, 0x7F, 0x80, 0xFF, b'!', b' ', b'9'] {
          bytes[at] = stop;
          compare(&bytes);
        }
        bytes[at] = filler;
      }
    }
  }
}

#[test]
fn text_window_finds_the_first_stop() {
  type WindowScan = fn(&[u8; 16]) -> Option<usize>;
  let scans: [WindowScan; 3] = [text_in, text_in_class, text_in_words];
  for scan in scans {
    assert_eq!(scan(&[b'a'; 16]), None);
  }
  for at in 0..16 {
    for byte in 0..=u8::MAX {
      let mut window = [b'a'; 16];
      window[at] = byte;
      let expected = (byte < 0x20 || byte == b'"' || byte == b'\\').then_some(at);
      for scan in scans {
        assert_eq!(scan(&window), expected, "{byte:#04x} at {at}");
      }
    }
  }
  let mut window = [b'a'; 16];
  window[3] = b'\\';
  window[11] = b'"';
  for scan in scans {
    assert_eq!(scan(&window), Some(3));
  }
}

#[test]
fn backslash_at_every_word_and_tail_position() {
  for length in (0..=33).chain([63, 64, 65, 257]) {
    let mut bytes = b"a".repeat(length);
    assert_eq!(backslash(&bytes), None, "length {length}");
    for at in 0..length {
      bytes[at] = b'\\';
      assert_eq!(backslash(&bytes), Some(at), "length {length}, at {at}");
      bytes[at] = b'a';
    }
    if length >= 2 {
      bytes[length - 2] = b'\\';
      bytes[length - 1] = b'\\';
      assert_eq!(backslash(&bytes), Some(length - 2));
    }
  }
  for byte in 0..=u8::MAX {
    let bytes = [byte; 32];
    let expected = (byte == b'\\').then_some(0);
    assert_eq!(backslash(&bytes), expected, "byte {byte:#04x}");
  }
}

#[test]
fn text_at_every_word_simd_and_tail_position() {
  let lengths: &[usize] = if cfg!(miri) {
    &[0, 1, 7, 8, 15, 16, 17, 31, 32, 33, 64, 65]
  } else {
    &[
      0, 1, 2, 7, 8, 9, 15, 16, 17, 18, 24, 30, 31, 32, 33, 47, 48, 49, 63, 64, 65, 96, 128, 130,
    ]
  };
  let stop_bytes: &[u8] = if cfg!(miri) {
    &[b'"', b'\\', 0x1F]
  } else {
    &[b'"', b'\\', 0x00, 0x0A, 0x1F]
  };
  for &length in lengths {
    let mut bytes = b"a".repeat(length);
    assert_eq!(text(&bytes, 0), length, "no stop length {length}");
    for at in 0..length {
      for &stop in stop_bytes {
        bytes[at] = stop;
        assert_eq!(
          text(&bytes, 0),
          at,
          "length {length}, stop {stop:#04x} at {at}"
        );
        if at >= 5 {
          assert_eq!(
            text(&bytes, 5),
            at,
            "length {length}, from 5, stop {stop:#04x} at {at}"
          );
        }
      }
      for non_stop in [0x20_u8, 0x7F, 0x80, 0xFF] {
        bytes[at] = non_stop;
        assert_eq!(
          text(&bytes, 0),
          length,
          "length {length}, non-stop {non_stop:#04x} at {at}"
        );
      }
      bytes[at] = b'a';
    }
    if length >= 20 {
      bytes[length - 1] = b'"';
      bytes[17] = b'\\';
      assert_eq!(text(&bytes, 0), 17, "first stop wins at length {length}");
      bytes[16] = 0x1F;
      assert_eq!(
        text(&bytes, 0),
        16,
        "boundary 16 stop wins at length {length}"
      );
      bytes[16] = b'a';
      bytes[17] = b'a';
      bytes[length - 1] = b'a';
    }
  }
  for byte in 0..=u8::MAX {
    let bytes = [byte; 64];
    let expected = if byte < 0x20 || byte == b'"' || byte == b'\\' {
      0
    } else {
      64
    };
    assert_eq!(text(&bytes, 0), expected, "byte {byte:#04x}");
    let mut at_16 = [b'a'; 64];
    at_16[16] = byte;
    let expected_16 = if byte < 0x20 || byte == b'"' || byte == b'\\' {
      16
    } else {
      64
    };
    assert_eq!(text(&at_16, 0), expected_16, "byte {byte:#04x} at 16");
    let mut at_40 = [b'a'; 64];
    at_40[40] = byte;
    let expected_40 = if byte < 0x20 || byte == b'"' || byte == b'\\' {
      40
    } else {
      64
    };
    assert_eq!(text(&at_40, 0), expected_40, "byte {byte:#04x} at 40");
  }
}

#[test]
fn text_matches_byte_loop_across_lengths_and_tiers() {
  let current = Tier::current();
  let mut tiers = std::vec![current];
  for kind in [
    TierKind::Avx2,
    TierKind::Sse2,
    TierKind::Neon,
    TierKind::Scalar,
  ] {
    let tier = current.at_most(kind);
    if !tiers.contains(&tier) {
      tiers.push(tier);
    }
  }
  let lengths: std::vec::Vec<usize> = if cfg!(miri) {
    std::vec![
      0, 1, 7, 8, 16, 24, 31, 32, 33, 42, 48, 63, 64, 65, 66, 95, 96, 97, 128, 130, 197, 200
    ]
  } else {
    (0..=200).collect()
  };
  let stops: &[u8] = if cfg!(miri) {
    &[b'"', b'\\', 0x1F]
  } else {
    &[b'"', b'\\', 0x00, 0x0A, 0x1F]
  };
  for length in lengths {
    let mut bytes = b"a".repeat(length);
    for &tier in &tiers {
      assert_eq!(
        text_with(&bytes, 0, Some(tier)),
        length,
        "no stop len={length} tier={tier:?}"
      );
      assert_eq!(text(&bytes, 0), length, "no stop len={length}");
    }
    let step = if cfg!(miri) && length > 32 { 7 } else { 1 };
    for at in (0..length).step_by(step) {
      for &stop in stops {
        bytes[at] = stop;
        let expected = bytes.iter().position(|&b| is_stop(b)).unwrap_or(length);
        assert_eq!(expected, at);
        for &tier in &tiers {
          assert_eq!(
            text_with(&bytes, 0, Some(tier)),
            expected,
            "len={length} at={at} stop={stop:#04x} tier={tier:?}"
          );
        }
        assert_eq!(
          text(&bytes, 0),
          expected,
          "len={length} at={at} stop={stop:#04x}"
        );
      }
      bytes[at] = b'a';
    }
  }
}

#[test]
fn a_place_behind_the_end_stays() {
  for (scan, _) in SCANS {
    assert_eq!(scan(b"ab", 3), 3);
  }
}

#[test]
fn one_space_and_what_follows() {
  for (bytes, expected) in [
    (&b""[..], 0),
    (&b" "[..], 1),
    (&b" !"[..], 1),
    (&b" \0"[..], 1),
    (&b"  !"[..], 2),
    (&b" \t\n\r!"[..], 4),
    (&b"! "[..], 0),
  ] {
    assert_eq!(blanks(bytes, 0), expected, "{bytes:?}");
  }
  assert_eq!(blanks(b"a !", 1), 2);
  assert_eq!(blanks(b"", usize::MAX), usize::MAX);
}
