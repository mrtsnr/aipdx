use std::ffi::OsString;
use std::path::PathBuf;

use super::{Command, USAGE, UsageError, parse};

fn parsed(args: &[&str]) -> Result<Command, UsageError> {
    parse(args.iter().map(OsString::from))
}

fn stats(data_dir: &str, roots: &[&str]) -> Command {
    Command::IndexStats {
        data_dir: PathBuf::from(data_dir),
        roots: roots.iter().map(PathBuf::from).collect(),
    }
}

#[test]
fn no_argument_asks_for_the_version() {
    assert_eq!(parsed(&[]), Ok(Command::Version));
}

#[test]
fn help_wins_wherever_it_comes_before_an_error() {
    for args in [
        &["--help"][..],
        &["-h"],
        &["index", "--help"],
        &["index", "--stats", "-h"],
        &["index", "--stats", "--data-dir", "d", "--help", "--bogus"],
        &["--help", "--bogus"],
    ] {
        assert_eq!(parsed(args), Ok(Command::Help), "{args:?}");
    }
}

#[test]
fn the_options_may_come_in_any_order() {
    for args in [
        &[
            "index",
            "--stats",
            "--data-dir",
            "d",
            "--root",
            "r1",
            "--root",
            "r2",
        ][..],
        &[
            "index",
            "--root",
            "r1",
            "--data-dir",
            "d",
            "--root",
            "r2",
            "--stats",
        ],
        &[
            "index",
            "--root",
            "r1",
            "--root",
            "r2",
            "--stats",
            "--data-dir",
            "d",
        ],
        &[
            "index",
            "--data-dir",
            "d",
            "--root",
            "r1",
            "--stats",
            "--root",
            "r2",
            "--",
        ],
    ] {
        assert_eq!(parsed(args), Ok(stats("d", &["r1", "r2"])), "{args:?}");
    }
}

#[test]
fn every_root_is_kept_in_order_repeats_included() {
    let args = [
        "index",
        "--stats",
        "--data-dir",
        "d",
        "--root",
        "b",
        "--root",
        "a",
        "--root",
        "b",
    ];
    assert_eq!(parsed(&args), Ok(stats("d", &["b", "a", "b"])));
}

#[test]
fn values_are_taken_as_they_are() {
    let args = [
        "index",
        "--stats",
        "--data-dir",
        "with space/=x",
        "--root",
        "./-r",
        "--root",
        "x=--root",
    ];
    assert_eq!(
        parsed(&args),
        Ok(stats("with space/=x", &["./-r", "x=--root"]))
    );
}

#[test]
fn each_refused_command_line_gives_its_error() {
    use UsageError::{
        EmptyValue, MissingValue, NoDataDir, NoRoot, NoStats, Operand, Repeated, UnknownCommand,
        UnknownOption,
    };
    let cases: &[(&[&str], UsageError)] = &[
        (&["stats"], UnknownCommand),
        (&["--stats"], UnknownCommand),
        (&["--"], UnknownCommand),
        (&[""], UnknownCommand),
        (&["INDEX", "--stats"], UnknownCommand),
        (&["index", "--bogus"], UnknownOption),
        (
            &[
                "index",
                "--stats",
                "--data-dir",
                "d",
                "--root",
                "r",
                "extra",
            ],
            UnknownOption,
        ),
        (
            &["index", "--stats", "--data-dir=d", "--root", "r"],
            UnknownOption,
        ),
        (
            &["index", "--stats", "--root=r", "--data-dir", "d"],
            UnknownOption,
        ),
        (
            &["index", "-s", "--data-dir", "d", "--root", "r"],
            UnknownOption,
        ),
        (
            &["index", "--Stats", "--data-dir", "d", "--root", "r"],
            UnknownOption,
        ),
        (
            &["index", "", "--stats", "--data-dir", "d", "--root", "r"],
            UnknownOption,
        ),
        (&["index", "--stats", "--data-dir"], MissingValue),
        (
            &["index", "--stats", "--data-dir", "d", "--root"],
            MissingValue,
        ),
        (
            &["index", "--stats", "--data-dir", "--root", "r"],
            MissingValue,
        ),
        (
            &["index", "--stats", "--data-dir", "d", "--root", "--stats"],
            MissingValue,
        ),
        (
            &["index", "--stats", "--data-dir", "d", "--root", "-"],
            MissingValue,
        ),
        (
            &["index", "--stats", "--data-dir", "", "--root", "r"],
            EmptyValue,
        ),
        (
            &["index", "--stats", "--data-dir", "d", "--root", ""],
            EmptyValue,
        ),
        (
            &[
                "index",
                "--stats",
                "--stats",
                "--data-dir",
                "d",
                "--root",
                "r",
            ],
            Repeated,
        ),
        (
            &[
                "index",
                "--stats",
                "--data-dir",
                "d",
                "--data-dir",
                "d",
                "--root",
                "r",
            ],
            Repeated,
        ),
        (
            &[
                "index",
                "--stats",
                "--data-dir",
                "d",
                "--data-dir",
                "e",
                "--root",
                "r",
            ],
            Repeated,
        ),
        (
            &[
                "index",
                "--stats",
                "--data-dir",
                "d",
                "--root",
                "r",
                "--",
                "x",
            ],
            Operand,
        ),
        (
            &["index", "--stats", "--data-dir", "d", "--", "--root", "r"],
            Operand,
        ),
        (&["index", "--", "--stats"], Operand),
        (&["index"], NoStats),
        (&["index", "--data-dir", "d", "--root", "r"], NoStats),
        (&["index", "--stats", "--root", "r"], NoDataDir),
        (&["index", "--stats", "--data-dir", "d"], NoRoot),
        (&["index", "--stats", "--data-dir", "d", "--"], NoRoot),
    ];
    for (args, error) in cases {
        assert_eq!(parsed(args), Err(*error), "{args:?}");
    }
}

#[test]
fn messages_are_fixed_and_name_no_argument() {
    let all = [
        UsageError::UnknownCommand,
        UsageError::UnknownOption,
        UsageError::MissingValue,
        UsageError::EmptyValue,
        UsageError::Repeated,
        UsageError::Operand,
        UsageError::NoStats,
        UsageError::NoDataDir,
        UsageError::NoRoot,
    ];
    let mut messages: Vec<&str> = all.iter().map(|error| error.message()).collect();
    messages.sort_unstable();
    messages.dedup();
    assert_eq!(
        messages.len(),
        all.len(),
        "every error has a message of its own"
    );
    for message in messages {
        assert!(message.is_ascii() && !message.contains('\n'), "{message}");
    }
}

#[test]
fn the_usage_names_every_option_and_exit_status() {
    for word in [
        "index",
        "--stats",
        "--data-dir",
        "--root",
        "--help",
        "-h",
        "Exit status",
    ] {
        assert!(USAGE.contains(word), "{word}");
    }
    for status in [
        "0 done",
        "1 the output",
        "2 usage",
        "3 the home",
        "4 the index",
        "5 no root",
        "101 an unexpected",
    ] {
        assert!(USAGE.contains(status), "{status}");
    }
    assert!(USAGE.is_ascii());
}

/// A failure with no counts to print keeps its own status when stdout cannot be
/// written, so the usage text gives exit 1 the lead only over counts.
#[test]
fn the_usage_puts_exit_1_first_only_when_there_are_counts_to_print() {
    let words = USAGE.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        words.contains(
            "1 the output could not be written (when there are counts to print, \
             this wins over 3, 4 and 5, whose line still goes to stderr)"
        ),
        "{words}"
    );
}

#[cfg(unix)]
#[test]
fn a_value_that_is_not_utf8_is_kept_and_an_option_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStringExt;

    let not_utf8 = || OsString::from_vec(vec![b'r', 0xff, b'/', 0xfe]);
    let args = |middle: OsString| {
        vec![
            OsString::from("index"),
            OsString::from("--stats"),
            OsString::from("--data-dir"),
            middle,
            OsString::from("--root"),
            not_utf8(),
        ]
    };
    assert_eq!(
        parse(args(not_utf8())),
        Ok(Command::IndexStats {
            data_dir: PathBuf::from(not_utf8()),
            roots: vec![PathBuf::from(not_utf8())],
        })
    );
    let mut option_not_utf8 = vec![OsString::from("index"), OsString::from("--stats")];
    option_not_utf8.push(OsString::from_vec(b"--root\xff".to_vec()));
    assert_eq!(parse(option_not_utf8), Err(UsageError::UnknownOption));
    assert_eq!(
        parse([OsString::from_vec(b"index\xff".to_vec())]),
        Err(UsageError::UnknownCommand)
    );
}
