//! Writing transcripts into the index.
//!
//! The rules that turn the text of a transcript into the values of the index live
//! here: the rows that its lines and content blocks become, the time of a record as
//! Unix milliseconds and the stored form of its text. The rows of the lines go into
//! the tables of the index; a whole transcript goes in with where its reading
//! stopped, batch by batch, each batch in a transaction of its own. An [`Indexer`]
//! runs a pass over the transcript roots and reports what became of each transcript
//! in a [`PassReport`].

mod batch;
mod blocks;
mod error;
mod gone;
mod lines;
mod pass;
mod report;
mod rows;
mod session;
mod sources;
mod text;
mod time;

pub use error::WriteError;
pub use pass::Indexer;
pub use report::{FileCounts, PassProgress, PassReport, RewriteCounts};

#[cfg(test)]
mod tests;
