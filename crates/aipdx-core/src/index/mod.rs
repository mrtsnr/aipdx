//! SQLite index: schema, incremental indexing, full-text search and queries.

pub mod db;
pub mod fsmode;
pub mod hash;
mod lock;
pub mod migrate;
pub mod pool;
pub mod query;
pub mod scan;
pub mod schema;
pub mod service;
pub mod write;
