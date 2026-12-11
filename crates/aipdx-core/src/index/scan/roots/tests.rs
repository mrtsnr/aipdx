//! Tests of the candidate roots and of their resolution: the rules on every platform,
//! the file system on synthetic trees in temporary directories.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::{RootKeys, RootOrigin, default_candidates, mark_duplicates};
use crate::safefs::FileKey;

const HOME: &str = "/home/user";
const CONFIG_DIR: &str = "/data/claude";
/// Device number of made-up identities.
const DEVICE: u64 = 7;

#[test]
fn candidates_come_in_default_env_legacy_order() {
    let candidates = default_candidates(Path::new(HOME), Some(OsStr::new(CONFIG_DIR)));
    let shown: Vec<(RootOrigin, PathBuf)> = candidates
        .iter()
        .map(|candidate| (candidate.origin, candidate.path.clone()))
        .collect();
    let home = Path::new(HOME);
    assert_eq!(
        shown,
        [
            (RootOrigin::Default, home.join(".claude")),
            (RootOrigin::Env, PathBuf::from(CONFIG_DIR)),
            (RootOrigin::XdgLegacy, home.join(".config").join("claude")),
        ]
    );
}

#[test]
fn empty_config_dir_counts_as_unset() {
    for config_dir in [None, Some(OsStr::new(""))] {
        let origins: Vec<RootOrigin> = default_candidates(Path::new(HOME), config_dir)
            .iter()
            .map(|candidate| candidate.origin)
            .collect();
        assert_eq!(origins, [RootOrigin::Default, RootOrigin::XdgLegacy]);
    }
}

#[test]
fn duplicate_marking_keeps_the_first_root() {
    let key = |inode| FileKey::made_up(DEVICE, inode, None);
    let root = |inode, transcript_dir: Option<u64>| {
        Some(RootKeys {
            root: key(inode),
            transcript_dir: transcript_dir.map(key),
        })
    };
    let keys = [
        root(1, Some(10)),
        None,
        // The same root, whatever its transcript directory.
        root(1, Some(11)),
        // Another root with the same transcript directory.
        root(2, Some(10)),
        // Roots without a transcript directory differ by their own identity only.
        root(3, None),
        root(4, None),
        root(3, Some(12)),
        // A duplicate is no root to compare with: this one matches only the
        // transcript directory of a duplicate, so it is read.
        root(5, Some(11)),
    ];
    assert_eq!(
        mark_duplicates(&keys),
        [None, None, Some(0), Some(0), None, None, Some(4), None]
    );
    // Two earlier roots match, each by another identity: the first one is kept.
    let both = [root(1, None), root(2, Some(10)), root(1, Some(10))];
    assert_eq!(mark_duplicates(&both), [None, None, Some(0)]);
    let born = |inode, born| FileKey::made_up(DEVICE, inode, born);
    let birth = Some(std::time::UNIX_EPOCH);
    let reused = [
        Some(RootKeys {
            root: born(1, birth),
            transcript_dir: None,
        }),
        Some(RootKeys {
            root: born(1, None),
            transcript_dir: None,
        }),
    ];
    assert_eq!(mark_duplicates(&reused), [None, None]);
}

#[cfg(unix)]
mod on_disk {
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use super::super::super::tests::{
        CONTENT, Home, MAX_NAME, MAX_PATH, PROJECT, SESSION, Seen, make_root, seen, write,
    };
    use super::super::{RootOrigin, RootState, default_candidates, resolve_roots};
    use crate::safefs::{DenyList, SafeFs, SafeFsError, SourceKind};
    /// Names the deny list refuses for files: a private key, a certificate and the
    /// prompt history. The gate lists roots and transcript directories of these names.
    const NAMED_LIKE_FILES: [&str; 3] = ["id_claude", "store.pem", "history.jsonl"];

    #[test]
    fn relative_config_dir_is_invalid() {
        let home = Home::new();
        make_root(&home.default_root());
        for config_dir in [Path::new("claude"), &home.home.join("..").join("claude")] {
            let reports = home.resolve(Some(config_dir));
            assert_eq!(
                seen(&reports),
                [
                    Seen::Accepted { is_link: false },
                    Seen::Invalid(SafeFsError::InvalidPath),
                    Seen::Missing,
                ]
            );
            let origins: Vec<RootOrigin> = reports.iter().map(|report| report.origin).collect();
            assert_eq!(
                origins,
                [RootOrigin::Default, RootOrigin::Env, RootOrigin::XdgLegacy]
            );
        }
    }

    #[test]
    fn config_dir_not_utf8_or_too_long_is_invalid() {
        let home = Home::new();
        make_root(&home.default_root());
        let too_long = format!("/{}", "d/".repeat(MAX_PATH / 2 + 1));
        let name_too_long = format!("/data/{}", "n".repeat(MAX_NAME + 1));
        for (config_dir, error) in [
            (OsStr::from_bytes(b"/data/\xff"), SafeFsError::NonUtf8Path),
            (OsStr::new(&too_long), SafeFsError::PathTooLong),
            (OsStr::new(&name_too_long), SafeFsError::PathTooLong),
        ] {
            assert_eq!(
                seen(&home.resolve(Some(Path::new(config_dir)))),
                [
                    Seen::Accepted { is_link: false },
                    Seen::Invalid(error),
                    Seen::Missing,
                ]
            );
        }
    }

    #[test]
    fn candidates_the_deny_list_context_refuses_are_left_out_of_it_and_invalid() {
        let home = Home::new();
        make_root(&home.default_root());
        // A configuration directory left unexpanded, and the file system root.
        for config_dir in ["~/.claude", "/", "/.", "//"] {
            let config_dir = Path::new(config_dir);
            let candidates = default_candidates(&home.home, Some(config_dir.as_os_str()));
            let every_path = candidates.iter().map(|candidate| candidate.path.clone());
            let refused = DenyList::new(&home.context(every_path.collect())).err();
            assert_eq!(refused, Some(SafeFsError::InvalidContext), "{config_dir:?}");
            let reports = resolve_roots(&candidates, &home.deny(Some(config_dir)));
            assert_eq!(
                seen(&reports),
                [
                    Seen::Accepted { is_link: false },
                    Seen::Invalid(SafeFsError::InvalidPath),
                    Seen::Missing,
                ],
                "{config_dir:?}"
            );
        }
    }

    #[test]
    fn linked_root_is_followed() {
        let home = Home::new();
        let real_root = home.home.join("elsewhere").join("claude");
        make_root(&real_root);
        symlink(&real_root, home.default_root()).expect("link");
        let reports = home.resolve(None);
        assert_eq!(
            seen(&reports),
            [Seen::Accepted { is_link: true }, Seen::Missing]
        );
        let RootState::Accepted(root) = &reports[0].state else {
            panic!("an accepted root");
        };
        assert_eq!(root.real_path(), real_root);
        assert_eq!(root.origin(), RootOrigin::Default);
    }

    #[test]
    fn second_root_reaching_the_same_directory_is_refused() {
        let home = Home::new();
        make_root(&home.default_root());
        let linked = home.home.join("config-link");
        symlink(home.default_root(), &linked).expect("link");
        for config_dir in [linked, home.default_root()] {
            assert_eq!(
                seen(&home.resolve(Some(&config_dir))),
                [
                    Seen::Accepted { is_link: false },
                    Seen::Duplicate(0),
                    Seen::Missing,
                ]
            );
        }
    }

    #[test]
    fn roots_whose_transcript_directories_are_one_are_duplicates() {
        let home = Home::new();
        let store = home.home.join("store");
        make_root(&store.join("shared"));
        let projects = store.join("shared").join("projects");
        for root in [home.default_root(), home.legacy_root()] {
            fs::create_dir_all(&root).expect("directory");
            symlink(&projects, root.join("projects")).expect("link");
        }
        let expected = [Seen::Accepted { is_link: false }, Seen::Duplicate(0)];
        assert_eq!(seen(&home.resolve(None)), expected);
        // The same when the second transcript directory is a link to the first.
        fs::remove_file(home.legacy_root().join("projects")).expect("remove the link");
        symlink(
            home.default_root().join("projects"),
            home.legacy_root().join("projects"),
        )
        .expect("link");
        assert_eq!(seen(&home.resolve(None)), expected);
    }

    #[test]
    fn missing_and_unusable_roots_are_refused() {
        let home = Home::new();
        let dangling = home.home.join("dangling");
        symlink(home.home.join("gone"), &dangling).expect("link");
        assert_eq!(
            seen(&home.resolve(Some(&dangling))),
            [Seen::Missing, Seen::Missing, Seen::Missing]
        );
        let cycle = home.home.join("cycle");
        symlink(&cycle, &cycle).expect("link");
        assert_eq!(
            seen(&home.resolve(Some(&cycle)))[1],
            Seen::Unavailable(SafeFsError::SymlinkLoop)
        );
        let file = home.home.join("file");
        write(&file, CONTENT);
        assert_eq!(
            seen(&home.resolve(Some(&file)))[1],
            Seen::Invalid(SafeFsError::Io(std::io::ErrorKind::NotADirectory))
        );
    }

    #[test]
    fn denied_root_is_refused() {
        let mut home = Home::new();
        let in_store = home.home.join(".ssh").join("claude");
        make_root(&in_store);
        make_root(&home.default_root());
        assert_eq!(
            seen(&home.resolve(Some(&in_store))),
            [
                Seen::Accepted { is_link: false },
                Seen::Denied,
                Seen::Missing
            ]
        );
        // A denied location at the transcript directory of a root.
        home.anthropic_config_dir = Some(home.default_root().join("projects"));
        assert_eq!(seen(&home.resolve(None)), [Seen::Denied, Seen::Missing]);
        // The same where a root holds no transcript directory yet.
        let mut bare = Home::new();
        fs::create_dir(bare.default_root()).expect("directory");
        bare.anthropic_config_dir = Some(bare.default_root().join("projects"));
        assert_eq!(seen(&bare.resolve(None)), [Seen::Denied, Seen::Missing]);
    }

    #[test]
    fn linked_root_is_judged_by_its_real_path() {
        let home = Home::new();
        make_root(&home.default_root());
        // A link to a root inside a key store is refused.
        let in_store = home.home.join(".ssh").join("claude");
        make_root(&in_store);
        let linked = home.home.join("claude-link");
        symlink(&in_store, &linked).expect("link");
        assert_eq!(
            seen(&home.resolve(Some(&linked))),
            [
                Seen::Accepted { is_link: false },
                Seen::Denied,
                Seen::Missing
            ]
        );
        // A link whose text passes through the key store to a root outside it is
        // accepted, and the gate built from the accepted roots lists that root.
        let outside = home.home.join("outside");
        make_root(&outside);
        let passing = home.home.join("passing-link");
        symlink(home.home.join(".ssh").join("..").join("outside"), &passing).expect("link");
        let reports = home.resolve(Some(&passing));
        assert_eq!(
            seen(&reports),
            [
                Seen::Accepted { is_link: false },
                Seen::Accepted { is_link: true },
                Seen::Missing
            ]
        );
        let real_paths: Vec<PathBuf> = reports
            .iter()
            .filter_map(|report| match &report.state {
                RootState::Accepted(root) => Some(root.real_path().to_path_buf()),
                _ => None,
            })
            .collect();
        assert_eq!(real_paths, [home.default_root(), outside.clone()]);
        let gate = SafeFs::new(&real_paths, home.deny(Some(&passing))).expect("valid");
        let listed = gate.list_dir(SourceKind::Transcript, &outside.join("projects"));
        assert_eq!(listed.expect("listed").dirs, [PROJECT]);
    }

    #[test]
    fn roots_and_transcript_directories_named_like_files_are_accepted_and_listed() {
        for name in NAMED_LIKE_FILES {
            let home = Home::new();
            let named = home.home.join(name);
            make_root(&named);
            let linked = home.home.join("claude-link");
            symlink(&named, &linked).expect("link");
            let other = home.home.join("other");
            fs::create_dir(&other).expect("directory");
            let target = home.home.join("elsewhere").join(name);
            write(&target.join(PROJECT).join(SESSION), CONTENT);
            symlink(&target, other.join("projects")).expect("link");
            // The root, a link to it, and a root whose transcript directory is a link.
            for (config_dir, is_link) in [(&named, false), (&linked, true), (&other, false)] {
                let reports = home.resolve(Some(config_dir));
                let expected = [Seen::Missing, Seen::Accepted { is_link }, Seen::Missing];
                assert_eq!(seen(&reports), expected, "{name}");
                let RootState::Accepted(root) = &reports[1].state else {
                    panic!("an accepted root");
                };
                let real_path = root.real_path().to_path_buf();
                let deny = home.deny(Some(config_dir));
                let gate = SafeFs::new(std::slice::from_ref(&real_path), deny).expect("valid");
                let projects = real_path.join("projects");
                let listed = gate.list_dir(SourceKind::Transcript, &projects);
                assert_eq!(listed.expect("listed").dirs, [PROJECT], "{name}");
                let project = gate
                    .list_dir(SourceKind::Transcript, &projects.join(PROJECT))
                    .expect("listed");
                let files: Vec<&str> = project
                    .files
                    .iter()
                    .map(|file| file.name.as_str())
                    .collect();
                assert_eq!(files, [SESSION], "{name}");
            }
        }
    }

    #[test]
    fn transcript_directory_the_gate_does_not_list_refuses_its_root() {
        let home = Home::new();
        make_root(&home.default_root());
        let other = home.home.join("other");
        fs::create_dir(&other).expect("directory");
        let projects = other.join("projects");
        let real = home.home.join("real");
        fs::create_dir_all(real.join(PROJECT)).expect("directory");
        let named_like_a_key = home.home.join("id_link");
        symlink(&real, &named_like_a_key).expect("link");
        let plain = home.home.join("plain-link");
        symlink(&real, &plain).expect("link");
        let dangling = home.home.join(".ssh").join("gone");
        // Through a link named like a key, and a link that leads nowhere in a denied
        // directory: a gate built from the root is valid but refuses to list there.
        for target in [&named_like_a_key, &dangling] {
            symlink(target, &projects).expect("link");
            assert_eq!(
                seen(&home.resolve(Some(&other))),
                [
                    Seen::Accepted { is_link: false },
                    Seen::Denied,
                    Seen::Missing
                ]
            );
            let deny = home.deny(Some(&other));
            let gate = SafeFs::new(std::slice::from_ref(&other), deny).expect("valid");
            let listed = gate.list_dir(SourceKind::Transcript, &projects);
            assert_eq!(listed.err(), Some(SafeFsError::Denied));
            fs::remove_file(&projects).expect("remove the link");
        }
        // Without a transcript directory, through a link that leads nowhere outside the
        // denied directories, or through a plainly named link, the root is read.
        let accepted = [
            Seen::Accepted { is_link: false },
            Seen::Accepted { is_link: false },
            Seen::Missing,
        ];
        assert_eq!(seen(&home.resolve(Some(&other))), accepted);
        for target in [&home.home.join("gone"), &plain] {
            symlink(target, &projects).expect("link");
            assert_eq!(seen(&home.resolve(Some(&other))), accepted);
            fs::remove_file(&projects).expect("remove the link");
        }
    }

    #[test]
    fn transcript_directory_linked_into_a_denied_location_refuses_its_root_alone() {
        // The only root.
        let home = Home::new();
        let store = home.home.join(".ssh").join("store");
        fs::create_dir_all(&store).expect("directory");
        fs::create_dir(home.default_root()).expect("directory");
        symlink(&store, home.default_root().join("projects")).expect("link");
        assert_eq!(seen(&home.resolve(None)), [Seen::Denied, Seen::Missing]);
        // Next to a sound root, which a gate is then built for.
        let home = Home::new();
        make_root(&home.default_root());
        let in_store = home.home.join(".ssh").join("claude");
        make_root(&in_store);
        fs::create_dir_all(home.legacy_root()).expect("directory");
        symlink(
            in_store.join("projects"),
            home.legacy_root().join("projects"),
        )
        .expect("link");
        let reports = home.resolve(Some(&in_store));
        assert_eq!(
            seen(&reports),
            [
                Seen::Accepted { is_link: false },
                Seen::Denied,
                Seen::Denied
            ]
        );
        let real_paths: Vec<PathBuf> = reports
            .iter()
            .filter_map(|report| match &report.state {
                RootState::Accepted(root) => Some(root.real_path().to_path_buf()),
                _ => None,
            })
            .collect();
        assert_eq!(real_paths, [home.default_root()]);
        assert!(SafeFs::new(&real_paths, home.deny(Some(&in_store))).is_ok());
    }

    #[test]
    fn root_types_print_no_path() {
        let home = Home::new();
        let root = home.home.join("elsewhere").join("claude");
        make_root(&root);
        symlink(&root, home.default_root()).expect("link");
        let candidates = default_candidates(&home.home, None);
        let reports = home.resolve(None);
        let shown = [format!("{candidates:?}"), format!("{reports:#?}")];
        let temp = home.home.parent().expect("temporary directory");
        let parts: Vec<String> = root
            .join("projects")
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
