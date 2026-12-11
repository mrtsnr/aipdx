//! Writing transcripts into the index.
//!
//! The rules that turn the text of a transcript into the values of the index live
//! here: the time of a record as Unix milliseconds.

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the database writer that calls it is not in the crate yet"
    )
)]
mod time;
