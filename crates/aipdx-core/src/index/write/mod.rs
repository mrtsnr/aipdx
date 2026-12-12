//! Writing transcripts into the index.
//!
//! The rules that turn the text of a transcript into the values of the index live
//! here: the rows that its lines and content blocks become, the time of a record as
//! Unix milliseconds and the stored form of its text. The rows of the lines go into
//! the tables of the index; a whole transcript goes in with where its reading
//! stopped, batch by batch, each batch in a transaction of its own.

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that calls it is not in the crate yet"
    )
)]
mod batch;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that reaches it through the writer is not in the crate yet"
    )
)]
mod blocks;
mod error;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that calls it is not in the crate yet"
    )
)]
mod gone;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that calls it is not in the crate yet"
    )
)]
mod lines;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that calls it is not in the crate yet"
    )
)]
mod report;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that reaches it through the writer is not in the crate yet"
    )
)]
mod rows;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that reaches it through the writer is not in the crate yet"
    )
)]
mod session;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that calls it is not in the crate yet"
    )
)]
mod sources;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that reaches it through the writer is not in the crate yet"
    )
)]
mod text;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the indexing pass that reaches it through the writer is not in the crate yet"
    )
)]
mod time;

pub use error::WriteError;

#[cfg(test)]
mod tests;
