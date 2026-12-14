//! The project list: one row for each project directory and transcript root.

use serde::{Deserialize, Serialize};

use super::text::ShownText;

/// A transcript root: a directory where Claude Code keeps its transcripts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct RootRef {
    /// Row id of the root.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub id: i64,
    /// The path of the root as the user sees it.
    pub display_path: ShownText,
}

/// Asks for the project list.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProjectListRequest {
    /// Lists the projects of this root only; `null` lists those of every root.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub root_id: Option<i64>,
}

/// A project directory with its sessions under one transcript root. A project with
/// sessions under two roots has a row for each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProjectSummary {
    /// Row id of the project; the rows of one project under two roots share it.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub id: i64,
    /// The working directory of the project.
    pub cwd: ShownText,
    /// A short name of the project for the view.
    pub display_name: ShownText,
    /// The root of the sessions of this row; `null` when it is not known.
    pub root: Option<RootRef>,
    /// How many sessions the row covers.
    pub session_count: u32,
    /// Latest time of any of its sessions, in milliseconds since the Unix epoch;
    /// `null` when no session has a time.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub last_ts: Option<i64>,
    /// How many of its sessions have lost their transcript file.
    pub source_gone_count: u32,
}

#[cfg(test)]
mod tests;
