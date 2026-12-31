//! What the tests share: texts to read, and the plainest reader there is to compare with.
#![allow(dead_code, reason = "each test uses a part of it")]

use jsontext::{Cursor, Limits, Piece};

#[path = "../../src/mask_tests/documents.rs"]
pub mod documents;
pub mod plain;
#[path = "../../src/mask_tests/text_with.rs"]
pub mod text_with;

#[path = "../../src/mask_tests/random.rs"]
mod random;

pub use random::Random;

/// How often a test looks at a random text. Miri is a thousand times slower.
pub const fn rounds(count: usize) -> usize {
  if cfg!(miri) { count / 1000 } else { count }
}
