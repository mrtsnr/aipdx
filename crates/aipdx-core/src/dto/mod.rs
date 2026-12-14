//! Data sent to the frontend. With the `ts` feature, the tests of this crate write a
//! TypeScript definition of each type to `src/lib/gen/`.
//!
//! Text from a transcript or from the user's file system travels as
//! [`text::ShownText`], whose debug output hides it. Whole numbers of 64 bits are
//! declared as `number` in TypeScript, since JSON carries them as numbers: ids, times
//! in milliseconds and byte counts stay far below 2^53, above which a JavaScript number
//! loses whole values.

pub mod error;
pub mod page;
pub mod project;
pub mod session;
pub mod smoke;
pub mod status;
pub mod text;

#[cfg(test)]
mod tests;
