//! Tests of the discovery of transcripts: the rules on every platform, the file system
//! on synthetic trees in temporary directories.

use super::{
    DiscoveryCounts, is_backup_copy_name, is_main_transcript_name, project_dir_is_whole,
    transcript_dir_is_whole,
};
use crate::safefs::{FileKey, Listing};

/// Device and inode number of the made-up identity of a listed directory.
const DEVICE: u64 = 7;
const INODE: u64 = 1;

/// A listing of an empty directory.
fn empty_listing() -> Listing {
    Listing {
        key: FileKey::made_up(DEVICE, INODE, None),
        dirs: Vec::new(),
        files: Vec::new(),
        links: 0,
        denied: 0,
        other: 0,
        withheld: 0,
        non_utf8: 0,
        vanished: 0,
        truncated: false,
    }
}

#[test]
fn main_transcript_names() {
    for name in [
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl",
        "0A1B2C3D-4E5F-6789-ABCD-EF0123456789.jsonl",
        "00000000-0000-0000-0000-000000000000.jsonl",
    ] {
        assert!(is_main_transcript_name(name), "{name}");
        assert!(!is_backup_copy_name(name), "{name}");
    }
}

#[test]
fn not_main_transcript_names() {
    for name in [
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.JSONL",
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.json",
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.orphaned-1.jsonl",
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl.superseded-1",
        "0a1b2c3d-4e5f-6789-abcd-ef012345678.jsonl",
        "0a1b2c3d-4e5f-6789-abcd-ef01234567890.jsonl",
        "0a1b2c3d4-e5f-6789-abcd-ef0123456789.jsonl",
        "0a1b2c3d-4e5f-6789-abcd_ef0123456789.jsonl",
        "0a1b2c3g-4e5f-6789-abcd-ef0123456789.jsonl",
        "0a1b2c3\u{e9}-4e5f-6789-abcd-ef012345678.jsonl",
        "agent-0a1b2c3d.jsonl",
        "journal.jsonl",
        ".jsonl",
        "",
    ] {
        assert!(!is_main_transcript_name(name), "{name}");
    }
}

#[test]
fn backup_copy_names() {
    assert!(is_backup_copy_name(
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.orphaned-1700000000.jsonl"
    ));
    for name in [
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.orphaned-1.json",
        "0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl.superseded-1",
        "0a1b2c3d-4e5f-6789-abcd-ef012345678x.orphaned-1.jsonl",
        "journal.orphaned-1.jsonl",
        "0a1b2c3\u{e9}-4e5f-6789-abcd-ef01234567.orphaned-1.jsonl",
    ] {
        assert!(!is_backup_copy_name(name), "{name}");
    }
}

#[test]
fn a_transcript_directory_listing_is_whole_only_when_nothing_went_unseen() {
    assert!(transcript_dir_is_whole(&empty_listing()));
    let seen_but_skipped = Listing {
        other: 1,
        non_utf8: 1,
        ..empty_listing()
    };
    assert!(transcript_dir_is_whole(&seen_but_skipped));
    let unseen = [
        Listing {
            truncated: true,
            ..empty_listing()
        },
        Listing {
            links: 1,
            ..empty_listing()
        },
        Listing {
            denied: 1,
            ..empty_listing()
        },
        Listing {
            vanished: 1,
            ..empty_listing()
        },
    ];
    for listing in &unseen {
        assert!(!transcript_dir_is_whole(listing), "{listing:?}");
    }
}

#[test]
fn a_project_directory_listing_is_whole_unless_a_transcript_may_be_hidden() {
    assert!(project_dir_is_whole(&empty_listing()));
    // A linked or denied entry of another name, such as a linked memory directory.
    let nothing_hidden = Listing {
        links: 1,
        denied: 1,
        other: 1,
        non_utf8: 1,
        ..empty_listing()
    };
    assert!(project_dir_is_whole(&nothing_hidden));
    let hiding = [
        Listing {
            truncated: true,
            ..empty_listing()
        },
        Listing {
            vanished: 1,
            ..empty_listing()
        },
        Listing {
            links: 1,
            withheld: 1,
            ..empty_listing()
        },
    ];
    for listing in &hiding {
        assert!(!project_dir_is_whole(listing), "{listing:?}");
    }
}

#[test]
fn counts_of_listings_add_up() {
    let listing = Listing {
        links: 1,
        denied: 2,
        other: 3,
        withheld: 4,
        non_utf8: 5,
        vanished: 6,
        ..empty_listing()
    };
    let mut counts = DiscoveryCounts::default();
    counts.add(&listing);
    counts.add(&listing);
    assert_eq!(
        counts,
        DiscoveryCounts {
            side_dirs: 0,
            backup_copies: 0,
            other_files: 6,
            links: 2,
            denied: 4,
            non_utf8: 10,
            vanished: 12,
            unlisted_transcript_dirs: 0,
            unlisted_project_dirs: 0,
        }
    );
}

#[cfg(unix)]
mod on_disk {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};

    use super::super::super::tests::{
        CONTENT, Home, PROJECT, SESSION, Seen, make_root, seen, write,
    };
    use super::super::super::{
        Discovery, ListingState, RootState, ScanRoot, default_candidates, discover,
    };
    use crate::safefs::{SafeFs, SafeFsError, SourceKind};

    const SECOND_SESSION: &str = "1a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
    const SESSION_DIR: &str = "0a1b2c3d-4e5f-6789-abcd-ef0123456789";
    /// Permissions that grant nobody access, and ones that give the owner all of it back.
    const NO_ACCESS: u32 = 0o000;
    const OWNER_ONLY: u32 = 0o700;

    /// The accepted roots, numbered from 0.
    fn accepted(home: &Home, config_dir: Option<&Path>) -> Vec<ScanRoot> {
        home.resolve(config_dir)
            .into_iter()
            .filter_map(|report| match report.state {
                RootState::Accepted(root) => Some(root),
                _ => None,
            })
            .zip(0..)
            .map(|(root, source_id)| ScanRoot { source_id, root })
            .collect()
    }

    /// A gate built from the real paths of the roots.
    fn gate_for(home: &Home, roots: &[ScanRoot], config_dir: Option<&Path>) -> SafeFs {
        let real_paths: Vec<PathBuf> = roots
            .iter()
            .map(|root| root.root.real_path().to_path_buf())
            .collect();
        SafeFs::new(&real_paths, home.deny(config_dir)).expect("valid roots")
    }

    /// Discovers the transcripts of the accepted roots.
    fn discover_all(home: &Home, config_dir: Option<&Path>) -> (SafeFs, Discovery) {
        let roots = accepted(home, config_dir);
        let gate = gate_for(home, &roots, config_dir);
        let discovery = discover(&gate, &roots).expect("discovered");
        (gate, discovery)
    }

    fn rel_paths(discovery: &Discovery) -> Vec<Vec<&str>> {
        discovery
            .sources
            .iter()
            .map(|source| {
                source
                    .files
                    .iter()
                    .map(|file| file.rel_path.as_str())
                    .collect()
            })
            .collect()
    }

    fn rel_path(slug: &str, name: &str) -> String {
        format!("projects/{slug}/{name}")
    }

    #[test]
    fn transcripts_of_a_linked_root_open_through_a_gate_built_from_its_real_path() {
        let home = Home::new();
        let real_root = home.home.join("elsewhere").join("claude");
        make_root(&real_root);
        symlink(&real_root, home.default_root()).expect("link");
        let (gate, discovery) = discover_all(&home, None);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        let file = &discovery.sources[0].files[0];
        assert_eq!(
            file.path,
            real_root.join("projects").join(PROJECT).join(SESSION)
        );
        let opened = gate.open(&file.path).expect("opened through the gate");
        assert_eq!(opened.key(), file.observed.key);
        assert_eq!(opened.len(), file.observed.len);
        assert_eq!(opened.modified_ns(), file.observed.modified_ns);
        assert!(!opened.via_symlink());
    }

    #[test]
    fn transcripts_of_duplicate_roots_are_found_once() {
        let home = Home::new();
        make_root(&home.default_root());
        let linked = home.home.join("config-link");
        symlink(home.default_root(), &linked).expect("link");
        for config_dir in [linked, home.default_root()] {
            let (_, discovery) = discover_all(&home, Some(&config_dir));
            assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        }
        // Two roots whose transcript directories are links to one directory.
        let home = Home::new();
        let shared = home.home.join("store").join("shared");
        make_root(&shared);
        for root in [home.default_root(), home.legacy_root()] {
            fs::create_dir_all(&root).expect("directory");
            symlink(shared.join("projects"), root.join("projects")).expect("link");
        }
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
    }

    #[test]
    fn finds_only_main_transcripts_two_levels_down() {
        let home = Home::new();
        let root = home.default_root();
        make_root(&root);
        let projects = root.join("projects");
        let project = projects.join(PROJECT);
        let session_dir = project.join(SESSION_DIR);
        for path in [
            session_dir.join("subagents").join("agent-a1.jsonl"),
            // Named like a main transcript, but three levels down.
            session_dir.join(SECOND_SESSION),
            project.join("memory").join("notes.md"),
            project.join("tool-results").join("out.txt"),
            project.join(format!("{SESSION_DIR}.orphaned-1700000000.jsonl")),
            project.join("journal.jsonl"),
            project.join("notes.txt"),
            // Named like a main transcript, but one level down.
            projects.join(SECOND_SESSION),
            projects.join("index.json"),
        ] {
            write(&path, CONTENT);
        }
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Complete);
        assert_eq!(source.seen_slugs, [PROJECT]);
        assert!(source.unlisted_slugs.is_empty());
        let counts = source.counts;
        assert_eq!(
            (counts.side_dirs, counts.backup_copies, counts.other_files),
            (3, 1, 4)
        );
        assert_eq!(
            (
                counts.links,
                counts.denied,
                counts.non_utf8,
                counts.vanished
            ),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn set_aside_copies_count_by_the_form_of_their_names() {
        let home = Home::new();
        let root = home.default_root();
        make_root(&root);
        let project = root.join("projects").join(PROJECT);
        for name in [
            format!("{SESSION_DIR}.orphaned-1700000000-abc.jsonl"),
            format!("{SESSION_DIR}.jsonl.superseded-1700000000"),
        ] {
            write(&project.join(name), CONTENT);
        }
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        let counts = discovery.sources[0].counts;
        assert_eq!((counts.backup_copies, counts.other_files), (1, 1));
    }

    #[test]
    fn links_and_denied_entries_leave_a_listing_incomplete() {
        let home = Home::new();
        let root = home.default_root();
        make_root(&root);
        let projects = root.join("projects");
        let other = projects.join("-home-user-other");
        let third = projects.join("-home-user-third");
        write(&other.join(SECOND_SESSION), CONTENT);
        write(&third.join(SECOND_SESSION), CONTENT);
        let (_, whole) = discover_all(&home, None);
        assert_eq!(whole.sources[0].state, ListingState::Complete);
        assert!(whole.sources[0].unlisted_slugs.is_empty());
        // A linked file in one project, a hard link in another, and a linked project.
        symlink(
            other.join(SECOND_SESSION),
            projects.join(PROJECT).join("linked.jsonl"),
        )
        .expect("link");
        fs::hard_link(third.join(SECOND_SESSION), third.join("copy.jsonl")).expect("hard link");
        symlink(&other, projects.join("-home-user-linked")).expect("link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Incomplete);
        assert_eq!(
            source.seen_slugs,
            [PROJECT, "-home-user-other", "-home-user-third"]
        );
        assert_eq!(source.unlisted_slugs, [PROJECT, "-home-user-third"]);
        assert_eq!((source.counts.links, source.counts.denied), (2, 2));
        assert_eq!(
            rel_paths(&discovery),
            [[
                rel_path(PROJECT, SESSION),
                rel_path("-home-user-other", SECOND_SESSION),
            ]]
        );
    }

    #[test]
    fn a_linked_memory_directory_leaves_its_project_whole() {
        let home = Home::new();
        make_root(&home.default_root());
        let shared = home.home.join("shared-memory");
        fs::create_dir(&shared).expect("directory");
        let project = home.default_root().join("projects").join(PROJECT);
        symlink(&shared, project.join("memory")).expect("link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Complete);
        assert_eq!(source.seen_slugs, [PROJECT]);
        assert!(source.unlisted_slugs.is_empty());
        assert_eq!(source.counts.links, 1);
    }

    #[test]
    fn a_hard_link_leaves_its_project_unlisted_only_when_named_like_a_transcript() {
        let home = Home::new();
        let projects = home.default_root().join("projects");
        make_root(&home.default_root());
        let notes = projects.join("-home-user-notes");
        write(&notes.join(SESSION), CONTENT);
        let outside = home.home.join("outside");
        write(&outside.join("journal.jsonl"), CONTENT);
        write(&outside.join("notes.md"), CONTENT);
        fs::hard_link(
            outside.join("journal.jsonl"),
            projects.join(PROJECT).join("journal.jsonl"),
        )
        .expect("hard link");
        fs::hard_link(outside.join("notes.md"), notes.join("notes.md")).expect("hard link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Complete);
        assert_eq!(source.unlisted_slugs, [PROJECT]);
        assert_eq!(source.counts.denied, 1);
        assert_eq!(
            rel_paths(&discovery),
            [[
                rel_path(PROJECT, SESSION),
                rel_path("-home-user-notes", SESSION),
            ]]
        );
    }

    #[test]
    fn a_link_named_like_a_transcript_leaves_its_project_unlisted() {
        let home = Home::new();
        make_root(&home.default_root());
        let project = home.default_root().join("projects").join(PROJECT);
        let elsewhere = home.home.join("elsewhere");
        write(&elsewhere.join(SECOND_SESSION), CONTENT);
        symlink(elsewhere.join(SECOND_SESSION), project.join(SECOND_SESSION)).expect("link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Complete);
        assert_eq!(source.unlisted_slugs, [PROJECT]);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
    }

    #[test]
    fn directories_named_like_secrets_or_transcripts_are_listed_like_any_other() {
        let home = Home::new();
        // A root named like a certificate.
        let root = home.home.join("store.pem");
        make_root(&root);
        let projects = root.join("projects");
        // Project directories named like a main transcript, a certificate, the prompt
        // history and a private key, each holding a transcript.
        let slugs = [SESSION, "certs.pem", "history.jsonl", "id_project"];
        for slug in slugs {
            write(&projects.join(slug).join(SECOND_SESSION), CONTENT);
        }
        // Directories of such names inside a project directory are side directories.
        for side in [SECOND_SESSION, "history.jsonl"] {
            fs::create_dir(projects.join(PROJECT).join(side)).expect("directory");
        }
        let (gate, discovery) = discover_all(&home, Some(&root));
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Complete);
        let mut seen_slugs = vec![PROJECT];
        seen_slugs.extend(slugs);
        assert_eq!(source.seen_slugs, seen_slugs);
        assert!(source.unlisted_slugs.is_empty());
        let mut expected = vec![rel_path(PROJECT, SESSION)];
        expected.extend(slugs.iter().map(|slug| rel_path(slug, SECOND_SESSION)));
        assert_eq!(rel_paths(&discovery), [expected]);
        let counts = source.counts;
        assert_eq!((counts.side_dirs, counts.links, counts.denied), (2, 0, 0));
        // The gate holds none of them back.
        for dir in [projects.clone(), projects.join(PROJECT)] {
            let listing = gate.list_dir(SourceKind::Transcript, &dir).expect("listed");
            assert_eq!((listing.withheld, listing.denied), (0, 0));
        }
        for file in &source.files {
            gate.open(&file.path).expect("opened through the gate");
        }
    }

    #[test]
    fn a_link_in_the_transcript_directory_leaves_the_projects_listed_whole() {
        let home = Home::new();
        make_root(&home.default_root());
        let shared = home.home.join("shared");
        fs::create_dir(&shared).expect("directory");
        symlink(&shared, home.default_root().join("projects").join("notes")).expect("link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Incomplete);
        assert_eq!(source.seen_slugs, [PROJECT]);
        assert!(source.unlisted_slugs.is_empty());
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
    }

    #[test]
    fn a_transcript_directory_other_than_at_acceptance_is_not_listed() {
        let home = Home::new();
        make_root(&home.default_root());
        let store = home.home.join("store");
        make_root(&store);
        fs::create_dir_all(home.legacy_root()).expect("directory");
        let legacy_projects = home.legacy_root().join("projects");
        symlink(store.join("projects"), &legacy_projects).expect("link");
        let roots = accepted(&home, None);
        assert_eq!(
            seen(&home.resolve(None)),
            [
                Seen::Accepted { is_link: false },
                Seen::Accepted { is_link: false }
            ]
        );
        let gate = gate_for(&home, &roots, None);
        // The second transcript directory swapped for a link to the first one.
        fs::remove_file(&legacy_projects).expect("remove the link");
        symlink(home.default_root().join("projects"), &legacy_projects).expect("link");
        let discovery = discover(&gate, &roots).expect("discovered");
        assert_eq!(discovery.sources[0].state, ListingState::Complete);
        assert_eq!(
            discovery.sources[1].state,
            ListingState::Unavailable(SafeFsError::Changed)
        );
        assert_eq!(
            rel_paths(&discovery),
            [vec![rel_path(PROJECT, SESSION)], vec![]]
        );
        // A transcript directory that a root did not hold when it was accepted.
        let home = Home::new();
        fs::create_dir(home.default_root()).expect("directory");
        let roots = accepted(&home, None);
        let gate = gate_for(&home, &roots, None);
        make_root(&home.default_root());
        let discovery = discover(&gate, &roots).expect("discovered");
        assert_eq!(
            discovery.sources[0].state,
            ListingState::Unavailable(SafeFsError::Changed)
        );
        assert!(discovery.sources[0].files.is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn counts_names_that_are_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let home = Home::new();
        let projects = home.default_root().join("projects");
        make_root(&home.default_root());
        write(
            &projects
                .join(PROJECT)
                .join(OsStr::from_bytes(b"\xff.jsonl")),
            CONTENT,
        );
        // A project directory so named is never listed: its transcript goes unseen and
        // counts in neither count of directories not listed whole.
        write(
            &projects.join(OsStr::from_bytes(b"\xfe")).join(SESSION),
            CONTENT,
        );
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        assert_eq!(discovery.sources[0].counts.non_utf8, 2);
        assert_eq!(discovery.sources[0].state, ListingState::Complete);
        assert_eq!(unlisted(&discovery), [(0, 0)]);
    }

    #[test]
    fn missing_root_is_reported_not_scanned() {
        let home = Home::new();
        let dangling = home.home.join("dangling");
        symlink(home.home.join("gone"), &dangling).expect("link");
        assert_eq!(
            seen(&home.resolve(Some(&dangling))),
            [Seen::Missing, Seen::Missing, Seen::Missing]
        );
        let (_, discovery) = discover_all(&home, Some(&dangling));
        assert!(discovery.sources.is_empty());
    }

    #[test]
    fn missing_transcript_directory_hides_no_files_as_gone() {
        let home = Home::new();
        let root = home.default_root();
        fs::create_dir(&root).expect("directory");
        let state = || {
            let (_, discovery) = discover_all(&home, None);
            assert!(discovery.sources[0].files.is_empty());
            discovery.sources[0].state
        };
        assert_eq!(state(), ListingState::TranscriptDirMissing);
        write(&root.join("projects"), CONTENT);
        assert_eq!(
            state(),
            ListingState::Unavailable(SafeFsError::Io(std::io::ErrorKind::NotADirectory))
        );
    }

    #[test]
    fn unreadable_project_directory_is_unlisted_where_permissions_apply() {
        let home = Home::new();
        let root = home.default_root();
        make_root(&root);
        let project = root.join("projects").join(PROJECT);
        fs::set_permissions(&project, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
        let applies = fs::read_dir(&project).is_err();
        let (_, discovery) = discover_all(&home, None);
        fs::set_permissions(&project, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
        if applies {
            let source = &discovery.sources[0];
            assert_eq!(source.state, ListingState::Complete);
            assert!(source.files.is_empty());
            assert_eq!(source.seen_slugs, [PROJECT]);
            assert_eq!(source.unlisted_slugs, [PROJECT]);
        }
    }

    /// Project directories of a root, in byte order.
    const PROJECTS: [&str; 4] = [
        "-home-user-a",
        "-home-user-b",
        "-home-user-c",
        "-home-user-d",
    ];

    /// Of each root, the transcript directories and the project directories that were
    /// not listed whole.
    fn unlisted(discovery: &Discovery) -> Vec<(u64, u64)> {
        discovery
            .sources
            .iter()
            .map(|source| {
                let counts = source.counts;
                (
                    counts.unlisted_transcript_dirs,
                    counts.unlisted_project_dirs,
                )
            })
            .collect()
    }

    /// A home whose default root holds a transcript in each of [`PROJECTS`], and the
    /// transcript directory of that root.
    fn home_with_projects() -> (Home, PathBuf) {
        let home = Home::new();
        let projects = home.default_root().join("projects");
        for slug in PROJECTS {
            write(&projects.join(slug).join(SESSION), CONTENT);
        }
        (home, projects)
    }

    /// Discovers the accepted roots while the directories `dirs` grant nobody access;
    /// `None` where permissions do not keep their owner out, as for a superuser.
    fn discover_unreadable(home: &Home, dirs: &[PathBuf]) -> Option<Discovery> {
        for dir in dirs {
            fs::set_permissions(dir, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
        }
        let applies = dirs.iter().all(|dir| fs::read_dir(dir).is_err());
        let (_, discovery) = discover_all(home, None);
        for dir in dirs {
            fs::set_permissions(dir, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
        }
        applies.then_some(discovery)
    }

    #[test]
    fn each_unreadable_project_directory_counts_once() {
        let (home, projects) = home_with_projects();
        let (_, whole) = discover_all(&home, None);
        assert_eq!(unlisted(&whole), [(0, 0)]);
        // The first, one in the middle, the last, two apart, and all of them.
        let cases: [&[usize]; 5] = [&[0], &[1], &[3], &[0, 2], &[0, 1, 2, 3]];
        for locked in cases {
            let dirs: Vec<PathBuf> = locked
                .iter()
                .map(|&index| projects.join(PROJECTS[index]))
                .collect();
            let Some(discovery) = discover_unreadable(&home, &dirs) else {
                return;
            };
            let expected = u64::try_from(locked.len()).expect("a count");
            assert_eq!(unlisted(&discovery), [(0, expected)], "{locked:?}");
            assert_eq!(discovery.sources[0].state, ListingState::Complete);
        }
    }

    #[test]
    fn project_directories_listed_in_part_count_with_the_unreadable_ones() {
        let (home, projects) = home_with_projects();
        let outside = home.home.join("outside");
        write(&outside.join(SECOND_SESSION), CONTENT);
        // A link named like a transcript in the first, a hard link in the last.
        let first = projects.join(PROJECTS[0]).join(SECOND_SESSION);
        symlink(outside.join(SECOND_SESSION), first).expect("link");
        let last = projects.join(PROJECTS[3]).join(SECOND_SESSION);
        fs::hard_link(outside.join(SECOND_SESSION), last).expect("hard link");
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(unlisted(&discovery), [(0, 2)]);
        assert_eq!(discovery.sources[0].state, ListingState::Complete);
        // And one in the middle that cannot be listed at all.
        let middle = [projects.join(PROJECTS[1])];
        if let Some(discovery) = discover_unreadable(&home, &middle) {
            assert_eq!(unlisted(&discovery), [(0, 3)]);
        }
    }

    #[test]
    fn a_transcript_directory_not_listed_whole_counts_once_for_its_root() {
        // Listed in part: a linked project directory is not followed, and a project
        // directory below it that is not listed whole counts on its own.
        let (home, projects) = home_with_projects();
        let shared = home.home.join("shared");
        fs::create_dir(&shared).expect("directory");
        symlink(&shared, projects.join("-home-user-linked")).expect("link");
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(discovery.sources[0].state, ListingState::Incomplete);
        assert_eq!(unlisted(&discovery), [(1, 0)]);
        if let Some(discovery) = discover_unreadable(&home, &[projects.join(PROJECTS[2])]) {
            assert_eq!(unlisted(&discovery), [(1, 1)]);
        }
        // Not listed at all: unreadable, or not a directory.
        let (home, projects) = home_with_projects();
        if let Some(discovery) = discover_unreadable(&home, std::slice::from_ref(&projects)) {
            let state = ListingState::Unavailable(SafeFsError::PermissionDenied);
            assert_eq!(discovery.sources[0].state, state);
            assert_eq!(unlisted(&discovery), [(1, 0)]);
        }
        fs::remove_dir_all(&projects).expect("removed");
        write(&projects, CONTENT);
        let (_, discovery) = discover_all(&home, None);
        assert!(matches!(
            discovery.sources[0].state,
            ListingState::Unavailable(SafeFsError::Io(_))
        ));
        assert_eq!(unlisted(&discovery), [(1, 0)]);
        // A root without a transcript directory has nothing to list.
        fs::remove_file(&projects).expect("removed");
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(
            discovery.sources[0].state,
            ListingState::TranscriptDirMissing
        );
        assert_eq!(unlisted(&discovery), [(0, 0)]);
    }

    #[test]
    fn only_the_root_whose_transcript_directory_changed_counts_it() {
        let home = Home::new();
        make_root(&home.default_root());
        make_root(&home.legacy_root());
        let roots = accepted(&home, None);
        let gate = gate_for(&home, &roots, None);
        assert_eq!(
            unlisted(&discover(&gate, &roots).expect("discovered")),
            [(0, 0); 2]
        );
        // The transcript directory of the second root, moved away and replaced.
        let legacy_projects = home.legacy_root().join("projects");
        fs::rename(&legacy_projects, home.home.join("moved")).expect("moved away");
        make_root(&home.legacy_root());
        let discovery = discover(&gate, &roots).expect("discovered");
        assert_eq!(
            discovery.sources[1].state,
            ListingState::Unavailable(SafeFsError::Changed)
        );
        assert_eq!(unlisted(&discovery), [(0, 0), (1, 0)]);
    }

    #[test]
    fn a_transcript_directory_listed_in_part_counts_when_it_names_no_project_directory() {
        let home = Home::new();
        let projects = home.default_root().join("projects");
        fs::create_dir_all(&projects).expect("directory");
        let elsewhere = home.home.join("elsewhere");
        write(&elsewhere.join(PROJECT).join(SESSION), CONTENT);
        // Its one project directory linked, as when that project is on another drive.
        symlink(elsewhere.join(PROJECT), projects.join(PROJECT)).expect("link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Incomplete);
        assert!(source.files.is_empty() && source.seen_slugs.is_empty());
        assert_eq!((source.counts.links, source.counts.denied), (1, 0));
        assert_eq!(unlisted(&discovery), [(1, 0)]);
        // Only an entry the gate refuses: a hard link named like a transcript.
        fs::remove_file(projects.join(PROJECT)).expect("link removed");
        fs::hard_link(
            elsewhere.join(PROJECT).join(SESSION),
            projects.join(SESSION),
        )
        .expect("hard link");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[0];
        assert_eq!(source.state, ListingState::Incomplete);
        assert!(source.files.is_empty() && source.seen_slugs.is_empty());
        assert_eq!((source.counts.links, source.counts.denied), (0, 1));
        assert_eq!(unlisted(&discovery), [(1, 0)]);
    }

    #[test]
    fn a_transcript_directory_behind_a_dangling_link_counts_as_not_listed() {
        let home = Home::new();
        make_root(&home.default_root());
        make_root(&home.legacy_root());
        // The transcript directory of the second root moved to a drive, linked to.
        let legacy_projects = home.legacy_root().join("projects");
        let drive = home.home.join("drive");
        fs::rename(&legacy_projects, &drive).expect("moved");
        symlink(&drive, &legacy_projects).expect("link");
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(discovery.sources[1].state, ListingState::Complete);
        let found = rel_path(PROJECT, SESSION);
        assert_eq!(rel_paths(&discovery), [[found.as_str()]; 2]);
        assert_eq!(unlisted(&discovery), [(0, 0); 2]);
        // The drive not mounted: the link dangles, and only its root counts.
        fs::rename(&drive, home.home.join("unmounted")).expect("unmounted");
        let (_, discovery) = discover_all(&home, None);
        let source = &discovery.sources[1];
        assert_eq!(
            source.state,
            ListingState::Unavailable(SafeFsError::NotFound)
        );
        assert!(source.files.is_empty() && source.seen_slugs.is_empty());
        assert_eq!(unlisted(&discovery), [(0, 0), (1, 0)]);
        // Nothing carries the name: the root holds no transcript directory.
        fs::remove_file(&legacy_projects).expect("link removed");
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(
            discovery.sources[1].state,
            ListingState::TranscriptDirMissing
        );
        assert_eq!(unlisted(&discovery), [(0, 0); 2]);
    }

    #[test]
    fn a_transcript_directory_removed_after_acceptance_counts_as_not_listed() {
        let home = Home::new();
        make_root(&home.default_root());
        let roots = accepted(&home, None);
        let gate = gate_for(&home, &roots, None);
        fs::remove_dir_all(home.default_root().join("projects")).expect("removed");
        let discovery = discover(&gate, &roots).expect("discovered");
        assert_eq!(
            discovery.sources[0].state,
            ListingState::Unavailable(SafeFsError::NotFound)
        );
        assert_eq!(unlisted(&discovery), [(1, 0)]);
        // Resolved again, the root holds no transcript directory.
        let (_, discovery) = discover_all(&home, None);
        assert_eq!(
            discovery.sources[0].state,
            ListingState::TranscriptDirMissing
        );
        assert_eq!(unlisted(&discovery), [(0, 0)]);
    }

    #[test]
    fn discovery_is_sorted() {
        let home = Home::new();
        let env_root = home.home.join("env-claude");
        let projects = home.default_root().join("projects");
        // Byte order of the relative paths: `-` sorts before `/`.
        for slug in ["a", "a-b"] {
            for name in [SECOND_SESSION, SESSION] {
                write(&projects.join(slug).join(name), CONTENT);
            }
        }
        make_root(&env_root);
        let (_, discovery) = discover_all(&home, Some(&env_root));
        assert_eq!(
            rel_paths(&discovery),
            [
                vec![
                    rel_path("a-b", SESSION),
                    rel_path("a-b", SECOND_SESSION),
                    rel_path("a", SESSION),
                    rel_path("a", SECOND_SESSION),
                ],
                vec![rel_path(PROJECT, SESSION)],
            ]
        );
        assert_eq!(discovery.sources[0].seen_slugs, ["a", "a-b"]);
        let ids: Vec<i64> = discovery
            .sources
            .iter()
            .map(|source| source.source_id)
            .collect();
        assert_eq!(ids, [0, 1]);
    }

    #[test]
    fn discovery_recognises_a_secret_present_when_it_started() {
        let home = Home::new();
        let root = home.default_root();
        make_root(&root);
        let roots = accepted(&home, None);
        let gate = gate_for(&home, &roots, None);
        // A key created after the gate was built, then moved next to the transcripts
        // under a transcript name: only a scan made while it was in its store knows it.
        let key = home.home.join(".ssh").join("id_new");
        write(&key, b"secret-canary-41c7");
        discover(&gate, &roots).expect("discovered");
        let moved = root.join("projects").join(PROJECT).join(SECOND_SESSION);
        fs::rename(&key, &moved).expect("move");
        let discovery = discover(&gate, &roots).expect("discovered");
        assert_eq!(rel_paths(&discovery), [[rel_path(PROJECT, SESSION)]]);
        assert_eq!(discovery.sources[0].counts.denied, 1);
    }

    #[test]
    fn discovery_types_print_no_path() {
        let home = Home::new();
        let root = home.home.join("elsewhere").join("claude");
        make_root(&root);
        symlink(&root, home.default_root()).expect("link");
        let candidates = default_candidates(&home.home, None);
        let roots = accepted(&home, None);
        let (_, discovery) = discover_all(&home, None);
        let file = &discovery.sources[0].files[0];
        let shown = [
            format!("{candidates:?}"),
            format!("{roots:#?}"),
            format!("{discovery:#?}"),
            format!("{file:?}"),
        ];
        let temp = home.home.parent().expect("temporary directory");
        let parts: Vec<String> = file
            .path
            .strip_prefix(temp)
            .expect("in the tree")
            .components()
            .map(|part| part.as_os_str())
            .chain(temp.file_name())
            .map(|part| part.to_str().expect("UTF-8").to_owned())
            .chain([".claude".to_owned()])
            .collect();
        for text in &shown {
            for part in &parts {
                assert!(!text.contains(part.as_str()), "{part} in: {text}");
            }
        }
    }
}
