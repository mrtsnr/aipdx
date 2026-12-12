//! Writing transcripts into the index.
//!
//! The rules that turn the text of a transcript into the values of the index live
//! here: the rows that its lines and content blocks become, the time of a record as
//! Unix milliseconds and the stored form of its text.

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the database writer that calls it is not in the crate yet"
    )
)]
mod blocks;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the database writer that calls it is not in the crate yet"
    )
)]
mod rows;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the database writer that calls it is not in the crate yet"
    )
)]
mod text;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the database writer that calls it is not in the crate yet"
    )
)]
mod time;
