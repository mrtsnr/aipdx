//! Bounded scan of the denied locations for the files they hold.
//!
//! Dotfile managers keep secrets elsewhere and link them into place: stow and yadm
//! link single files or whole directories to a store, home-manager links to the Nix
//! store. A link straight to the stored copy never passes through a denied location,
//! so the scan follows every link it finds below one and reports
//! - the real path of each link target, which the deny list then covers like the
//!   location itself, and
//! - the identity of each regular file reached, so that a hard link to it is
//!   recognised under any name.
//!
//! The scan is bounded in depth and in entries per location. Past the bound a
//! location is still covered by its path; only links further down go unseen.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

use super::sys::{self, FileId};

/// Deepest level below a location that is looked at; the location is level 0.
pub(super) const MAX_SCAN_DEPTH: usize = 4;
/// Most entries looked at below one location.
pub(super) const MAX_SCAN_ENTRIES: usize = 512;

/// What a scan found.
#[derive(Default)]
pub(super) struct Scanned {
    /// Real paths of the link targets.
    pub(super) targets: Vec<PathBuf>,
    /// Identities of the regular files.
    pub(super) ids: Vec<FileId>,
}

/// Scans the given locations. `keep_out` names the real paths a link target must not
/// have: covering, say, the home directory, a configuration root or the transcript
/// directory would deny every transcript.
pub(super) fn scan(locations: &[&Path], keep_out: impl Fn(&Path) -> bool) -> Scanned {
    let mut found = Scanned::default();
    for location in locations {
        scan_location(location, &keep_out, &mut found);
    }
    found
}

/// Scans one location breadth first, so the entries closest to it come first.
fn scan_location(location: &Path, keep_out: &impl Fn(&Path) -> bool, found: &mut Scanned) {
    let mut entered = HashSet::new();
    let mut queue = VecDeque::from([(location.to_path_buf(), 0)]);
    let mut budget = MAX_SCAN_ENTRIES;
    while let Some((path, depth)) = queue.pop_front() {
        let Some((real, meta)) = follow(&path, keep_out, found) else {
            continue;
        };
        let Ok(facts) = sys::facts(&meta) else {
            continue;
        };
        if meta.is_file() {
            found.ids.push(facts.id);
        }
        let deeper = meta.is_dir() && depth < MAX_SCAN_DEPTH && budget > 0;
        if !deeper || !entered.insert(facts.id.number()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&real) else {
            continue;
        };
        let queued = queue.len();
        let below = entries.flatten().take(budget);
        queue.extend(below.map(|entry| (entry.path(), depth + 1)));
        budget -= queue.len() - queued;
    }
}

/// The real path and metadata of a scanned path, links followed; the real path of a
/// link target is recorded on the way. `None` for a broken link, a path that is gone
/// and a link to a place that must be kept out.
fn follow(
    path: &Path,
    keep_out: &impl Fn(&Path) -> bool,
    found: &mut Scanned,
) -> Option<(PathBuf, Metadata)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_symlink() {
        return Some((path.to_path_buf(), meta));
    }
    let real = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&real).ok()?;
    if keep_out(&real) {
        return None;
    }
    found.targets.push(real.clone());
    Some((real, meta))
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use super::{MAX_SCAN_DEPTH, MAX_SCAN_ENTRIES, Scanned, scan};
    use crate::safefs::sys;

    struct Fixture {
        _dir: TempDir,
        base: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            let base = dir.path().canonicalize().expect("canonical");
            Self { _dir: dir, base }
        }

        fn file(&self, rest: &str) -> PathBuf {
            let path = self.base.join(rest);
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(&path, b"x").expect("file");
            path
        }

        fn link(&self, target: &Path, rest: &str) -> PathBuf {
            let path = self.base.join(rest);
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            symlink(target, &path).expect("symbolic link");
            path
        }

        fn scan(&self, location: &str) -> Scanned {
            scan(&[&self.base.join(location)], |_| false)
        }
    }

    fn id_of(path: &Path) -> sys::FileId {
        sys::facts(&fs::metadata(path).expect("metadata"))
            .expect("facts")
            .id
    }

    #[test]
    fn reports_link_targets_and_the_files_they_reach() {
        let fixture = Fixture::new();
        let stored = fixture.file("dotfiles/aws/credentials");
        fixture.link(&stored, "home/.aws/credentials");
        let profiles = fixture.base.join("dotfiles/aws-profiles");
        let work = fixture.file("dotfiles/aws-profiles/work");
        fixture.link(&profiles, "home/.aws/profiles");
        let plain = fixture.file("home/.aws/config");
        let found = fixture.scan("home/.aws");
        for target in [&stored, &profiles] {
            assert!(found.targets.contains(target), "{target:?}");
        }
        for file in [&stored, &work, &plain] {
            assert!(found.ids.contains(&id_of(file)), "{file:?}");
        }
    }

    #[test]
    fn follows_a_location_that_is_itself_a_link() {
        let fixture = Fixture::new();
        let stored = fixture.file("dotfiles/ssh/config");
        fixture.link(&fixture.base.join("dotfiles/ssh"), "home/.ssh");
        let found = fixture.scan("home/.ssh");
        assert!(found.targets.contains(&fixture.base.join("dotfiles/ssh")));
        assert!(found.ids.contains(&id_of(&stored)));
    }

    #[test]
    fn neither_covers_nor_enters_places_kept_out() {
        let fixture = Fixture::new();
        let home = fixture.base.join("home");
        let projects = home.join(".claude").join("projects");
        let transcript = fixture.file("home/.claude/projects/p/a.jsonl");
        fixture.link(&home, "home/.ssh/up");
        fixture.link(&transcript, "home/.ssh/session");
        let keep_out = |path: &Path| home.starts_with(path) || path.starts_with(&projects);
        let found = scan(&[&home.join(".ssh")], keep_out);
        assert!(found.targets.is_empty());
        assert!(!found.ids.contains(&id_of(&transcript)));
    }

    #[test]
    fn stops_at_the_depth_limit() {
        let fixture = Fixture::new();
        let levels = ["d"; MAX_SCAN_DEPTH - 1].join("/");
        let deepest = fixture.file(&format!("loc/{levels}/seen"));
        let below = fixture.file(&format!("loc/{levels}/d/unseen"));
        let found = fixture.scan("loc");
        assert!(found.ids.contains(&id_of(&deepest)));
        assert!(!found.ids.contains(&id_of(&below)));
    }

    #[test]
    fn stops_at_the_entry_limit() {
        let fixture = Fixture::new();
        for index in 0..=MAX_SCAN_ENTRIES {
            fixture.file(&format!("loc/f{index}"));
        }
        let found = fixture.scan("loc");
        assert_eq!(found.ids.len(), MAX_SCAN_ENTRIES);
    }

    #[test]
    fn enters_each_directory_once_through_cycles_of_links() {
        let fixture = Fixture::new();
        let file = fixture.file("loc/a/file");
        fixture.link(&fixture.base.join("loc"), "loc/a/back");
        let found = fixture.scan("loc");
        let seen = found.ids.iter().filter(|id| **id == id_of(&file)).count();
        assert_eq!(seen, 1);
    }
}
