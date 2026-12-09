//! Kinds of source file and the names their files carry.

use std::path::Path;

use super::deny::fold;

/// Directory of a configuration root that holds the transcripts.
const TRANSCRIPT_DIR: &str = "projects";
/// Name ending of sessions, subagents, workflow journals and set-aside copies.
const JSONL_SUFFIX: &str = ".jsonl";
/// Name ending of subagent metadata, workflow runs, titles and the old session index.
/// Settings and state files carry it too.
const JSON_SUFFIX: &str = ".json";
/// Name endings a transcript may be asked for by. Written in the matching form.
const TRANSCRIPT_SUFFIXES: &[&str] = &[JSONL_SUFFIX, JSON_SUFFIX];
/// Name endings a transcript may carry at its real path. Without `.json`, a link
/// named like a transcript cannot lead to a settings or state file.
const TRANSCRIPT_REAL_SUFFIXES: &[&str] = &[JSONL_SUFFIX];
/// Name parts of set-aside transcripts that end in a time stamp.
const TRANSCRIPT_INFIXES: &[&str] = &[".jsonl.superseded-"];
/// Whole names of the other files below the transcript directory.
const TRANSCRIPT_NAMES: &[&str] = &["memory.md", "auto-mode-classifier-error.txt"];
/// Hidden files are never transcripts: Claude Code names them after a session, an
/// agent or a run.
const HIDDEN_PREFIX: char = '.';

/// A kind of source file. Each kind lives in one directory of a configuration root,
/// and its files carry names of known forms; the gate opens nothing else as that kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SourceKind {
    /// Session transcripts and their side files.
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

    /// Tells whether a file must carry a name of this kind at its real path too
    /// ([`Self::accepts_real_name`]). When it must, a link may move a source file
    /// elsewhere, as dotfile managers do while keeping its name, but cannot pass
    /// another file off as a source by giving it a source name.
    pub const fn checks_real_name(self) -> bool {
        match self {
            Self::Transcript => true,
        }
    }

    /// Tells whether the last component of a requested path is a name of this kind,
    /// without regard to letter case and Unicode normalization form.
    pub(super) fn accepts(self, path: &Path) -> bool {
        self.has_name(path, self.suffixes())
    }

    /// Tells whether the last component of the real path of a file is a name of this
    /// kind, the way [`Self::accepts`] does for the requested path.
    pub(super) fn accepts_real_name(self, path: &Path) -> bool {
        self.has_name(path, self.real_suffixes())
    }

    /// Name endings of this kind at the requested path.
    const fn suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Transcript => TRANSCRIPT_SUFFIXES,
        }
    }

    /// Name endings of this kind at the real path.
    const fn real_suffixes(self) -> &'static [&'static str] {
        match self {
            Self::Transcript => TRANSCRIPT_REAL_SUFFIXES,
        }
    }

    fn has_name(self, path: &Path, suffixes: &[&str]) -> bool {
        let Some(name) = path.file_name().and_then(|name| fold(Path::new(name))) else {
            return false;
        };
        match self {
            Self::Transcript => {
                !name.starts_with(HIDDEN_PREFIX)
                    && (suffixes.iter().any(|suffix| name.ends_with(suffix))
                        || TRANSCRIPT_INFIXES.iter().any(|part| name.contains(part))
                        || TRANSCRIPT_NAMES.contains(&name.as_str()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        SourceKind, TRANSCRIPT_INFIXES, TRANSCRIPT_NAMES, TRANSCRIPT_REAL_SUFFIXES,
        TRANSCRIPT_SUFFIXES,
    };
    use crate::safefs::deny::fold;

    const SESSION: &str = "2f0c8a8e-1b7d-4c55-9b39-0d6f2c9b8a11";

    #[test]
    fn accepts_every_file_name_below_the_transcript_directory() {
        let names = [
            format!("{SESSION}.jsonl"),
            "agent-a1b2c3.jsonl".to_owned(),
            "agent-a1b2c3.meta.json".to_owned(),
            "agent-x.jsonl".to_owned(),
            "wf_TEST.json".to_owned(),
            "custom-title.json".to_owned(),
            "auto-mode-classifier-error.txt".to_owned(),
            "MEMORY.md".to_owned(),
            "journal.jsonl".to_owned(),
            "sessions-index.json".to_owned(),
            format!("{SESSION}.orphaned-1700000000-abc.jsonl"),
            format!("{SESSION}.jsonl.superseded-1700000000"),
            "id_session.jsonl".to_owned(),
            "KEY.JSONL".to_owned(),
        ];
        for name in &names {
            assert!(SourceKind::Transcript.accepts(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn refuses_names_of_other_files() {
        let names = [
            "credentials",
            "config",
            "hosts.yml",
            "abcd-ssh-known-hosts",
            ".claude.json",
            ".credentials.json",
            ".claude.json.backup.1700000000",
            ".hidden.jsonl",
            "notes.md",
            "error.txt",
            "a.jsonl.bak",
            "",
        ];
        for name in names {
            assert!(!SourceKind::Transcript.accepts(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn accepts_real_names_of_transcripts_that_end_in_jsonl() {
        let names = [
            format!("{SESSION}.jsonl"),
            "KEY.JSONL".to_owned(),
            "agent-x.json.jsonl".to_owned(),
            "\u{17f}ession.JSONL".to_owned(),
            format!("{SESSION}.jsonl.superseded-1700000000"),
            "MEMORY.md".to_owned(),
            "auto-mode-classifier-error.txt".to_owned(),
        ];
        for name in &names {
            assert!(
                SourceKind::Transcript.accepts_real_name(Path::new(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn refuses_real_names_that_end_in_json_even_where_the_requested_name_may() {
        let names = [
            "settings.json",
            "SETTINGS.JSON",
            "\u{17f}ettings.JSON",
            "agent-a1b2c3.meta.json",
            "custom-title.json",
            "x.jsonl.json",
        ];
        for name in names {
            let path = Path::new(name);
            assert!(SourceKind::Transcript.accepts(path), "{name}");
            assert!(!SourceKind::Transcript.accepts_real_name(path), "{name}");
        }
        for name in ["a.jsonl.", "a.jsonl ", ".hidden.jsonl", "a.jsonl.bak", ""] {
            assert!(
                !SourceKind::Transcript.accepts_real_name(Path::new(name)),
                "{name}"
            );
        }
    }

    #[test]
    fn name_forms_are_written_in_the_matching_form() {
        let forms = TRANSCRIPT_SUFFIXES
            .iter()
            .chain(TRANSCRIPT_REAL_SUFFIXES)
            .chain(TRANSCRIPT_INFIXES)
            .chain(TRANSCRIPT_NAMES);
        for form in forms {
            assert_eq!(fold(Path::new(form)).as_deref(), Some(*form));
        }
    }
}
