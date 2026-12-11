//! Kinds of source file and the names their files carry.
//!
//! For now the only kind, the transcript, is written out by hand here. Once the
//! source scanner and the settings code are written, the table of kinds will come from
//! one place that the gate shares with them, so that the files the scanner lists, the
//! sources the settings name and the files the gate opens cannot drift apart.

use std::path::Path;

use super::deny::fold;

/// Directory of a configuration root that holds the transcripts.
const TRANSCRIPT_DIR: &str = "projects";
/// Name ending of sessions, subagents and workflow journals.
const JSONL_SUFFIX: &str = ".jsonl";
/// Name endings of a transcript, written in the matching form. The side files of the
/// transcript directory (metadata and titles ending in `.json`, auto memory, error
/// notes and set-aside copies) are not transcripts; a kind of their own will read them.
const TRANSCRIPT_SUFFIXES: &[&str] = &[JSONL_SUFFIX];
/// Hidden files are never transcripts: Claude Code names them after a session, an
/// agent or a run.
const HIDDEN_PREFIX: char = '.';

/// A kind of source file. Each kind lives in one directory of a configuration root,
/// and its files carry names of known forms; the gate opens nothing else as that kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceKind {
    /// Session transcripts.
    Transcript,
}

impl SourceKind {
    /// Every kind.
    pub(super) const ALL: &[Self] = &[Self::Transcript];

    /// The directory of a configuration root that holds files of this kind.
    pub const fn dir(self) -> &'static str {
        match self {
            Self::Transcript => TRANSCRIPT_DIR,
        }
    }

    /// Tells whether the last component of a path is a name of this kind, without
    /// regard to letter case and Unicode normalization form. The gate asks it about
    /// the requested path and about the real path of the file: a link may move a
    /// source file elsewhere, as dotfile managers do while keeping its name, but
    /// cannot pass another file off as a source by giving it a source name.
    pub(super) fn accepts(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|name| fold(Path::new(name))) else {
            return false;
        };
        match self {
            Self::Transcript => {
                !name.starts_with(HIDDEN_PREFIX)
                    && TRANSCRIPT_SUFFIXES
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{SourceKind, TRANSCRIPT_SUFFIXES};
    use crate::safefs::deny::fold;

    const SESSION: &str = "2f0c8a8e-1b7d-4c55-9b39-0d6f2c9b8a11";

    #[test]
    fn accepts_names_that_end_in_jsonl() {
        let names = [
            format!("{SESSION}.jsonl"),
            "agent-a1b2c3.jsonl".to_owned(),
            "agent-x.jsonl".to_owned(),
            "journal.jsonl".to_owned(),
            format!("{SESSION}.orphaned-1700000000-abc.jsonl"),
            "id_session.jsonl".to_owned(),
            "KEY.JSONL".to_owned(),
            "agent-x.json.jsonl".to_owned(),
            "\u{17f}ession.JSONL".to_owned(),
        ];
        for name in &names {
            assert!(SourceKind::Transcript.accepts(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn refuses_side_files_of_the_transcript_directory() {
        let names = [
            "agent-a1b2c3.meta.json",
            "wf_TEST.json",
            "custom-title.json",
            "sessions-index.json",
            "MEMORY.md",
            "memory.md",
            "auto-mode-classifier-error.txt",
            "2f0c8a8e.jsonl.superseded-1700000000",
            "private.jsonl.superseded-anything.txt",
        ];
        for name in names {
            assert!(!SourceKind::Transcript.accepts(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn refuses_names_of_other_files() {
        let names = [
            "credentials",
            "config",
            "hosts.yml",
            "abcd-ssh-known-hosts",
            "settings.json",
            "SETTINGS.JSON",
            "\u{17f}ettings.JSON",
            ".claude.json",
            ".credentials.json",
            ".claude.json.backup.1700000000",
            ".hidden.jsonl",
            "notes.md",
            "error.txt",
            "x.jsonl.json",
            "a.jsonl.bak",
            "a.jsonl.",
            "a.jsonl ",
            "jsonl",
            "xjsonl",
            "a-jsonl",
            "a_JSONL",
            "",
        ];
        for name in names {
            assert!(!SourceKind::Transcript.accepts(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn name_forms_are_written_in_the_matching_form() {
        for form in TRANSCRIPT_SUFFIXES {
            assert_eq!(fold(Path::new(form)).as_deref(), Some(*form));
        }
    }
}
