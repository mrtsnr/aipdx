//! The command line, read by hand. No error names an argument: a message never echoes
//! a path or any other text that was given.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

#[cfg(test)]
mod tests;

/// How to call the program, as `--help` prints it and a usage error follows it.
pub const USAGE: &str = "\
usage: aipdx-cli index --stats --data-dir <dir> --root <root> [--root <root>]...
       aipdx-cli --help
       aipdx-cli

  index --stats  Indexes the transcripts of each root into the index in <dir>,
                 which is created when missing, and prints counts only: one
                 name=number line each, always the same names in the same order.
  --help, -h     Prints this text.
  (nothing)      Prints the name and version of the program.

A value is the argument after its option; one that is empty or starts with '-' is
refused. Every option of index may come in any order; --root may be repeated. A
relative path is taken from the working directory; a root that holds '..' is
counted invalid, a data directory that holds it is a setup failure.

Exit status: 0 done, 1 the output could not be written (when there are counts to
print, this wins over 3, 4 and 5, whose line still goes to stderr), 2 usage error,
3 the home directory, the data directory or the transcript roots could not be set
up, 4 the index database failed, 5 no root was accepted (the counts are printed),
101 an unexpected error.
";

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// No argument: the name and version of the program.
    Version,
    /// `--help` or `-h`.
    Help,
    /// `index --stats`: index `roots` into the index in `data_dir` and print counts.
    IndexStats {
        /// The data directory of the index.
        data_dir: PathBuf,
        /// The transcript roots, in the order given, repeats included.
        roots: Vec<PathBuf>,
    },
}

/// Why the command line was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageError {
    /// The first argument is no command.
    UnknownCommand,
    /// An argument of `index` is no option.
    UnknownOption,
    /// An option that takes a value comes last, or before another option.
    MissingValue,
    /// An option has an empty value.
    EmptyValue,
    /// `--stats` or `--data-dir` is given twice.
    Repeated,
    /// An argument follows `--`; the command takes none.
    Operand,
    /// `index` without `--stats`.
    NoStats,
    /// `index` without `--data-dir`.
    NoDataDir,
    /// `index` without `--root`.
    NoRoot,
}

impl UsageError {
    /// The fixed message of the error.
    pub const fn message(self) -> &'static str {
        match self {
            Self::UnknownCommand => "unknown command",
            Self::UnknownOption => "unknown option",
            Self::MissingValue => "an option is missing its value",
            Self::EmptyValue => "an option has an empty value",
            Self::Repeated => "an option that may be given once is repeated",
            Self::Operand => "no argument may follow --",
            Self::NoStats => "index needs --stats",
            Self::NoDataDir => "index needs --data-dir",
            Self::NoRoot => "index needs at least one --root",
        }
    }
}

const INDEX: &str = "index";
const STATS: &str = "--stats";
const DATA_DIR: &str = "--data-dir";
const ROOT: &str = "--root";
const END_OF_OPTIONS: &str = "--";
const HELP: [&str; 2] = ["--help", "-h"];
/// The first byte of an option.
const OPTION_START: u8 = b'-';

/// Reads the arguments that follow the program name.
///
/// # Errors
/// The first [`UsageError`] met, reading from the left.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, UsageError> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Command::Version);
    };
    if is_help(&first) {
        return Ok(Command::Help);
    }
    if first != INDEX {
        return Err(UsageError::UnknownCommand);
    }
    parse_index(args)
}

/// Reads the options of `index`.
fn parse_index(mut args: impl Iterator<Item = OsString>) -> Result<Command, UsageError> {
    let mut stats = false;
    let mut data_dir = None;
    let mut roots = Vec::new();
    while let Some(arg) = args.next() {
        if is_help(&arg) {
            return Ok(Command::Help);
        }
        match arg.to_str() {
            Some(STATS) if stats => return Err(UsageError::Repeated),
            Some(STATS) => stats = true,
            Some(DATA_DIR) if data_dir.is_some() => return Err(UsageError::Repeated),
            Some(DATA_DIR) => data_dir = Some(value(args.next())?),
            Some(ROOT) => roots.push(value(args.next())?),
            Some(END_OF_OPTIONS) => match args.next() {
                Some(_) => return Err(UsageError::Operand),
                None => break,
            },
            _ => return Err(UsageError::UnknownOption),
        }
    }
    if !stats {
        return Err(UsageError::NoStats);
    }
    let data_dir = data_dir.ok_or(UsageError::NoDataDir)?;
    if roots.is_empty() {
        return Err(UsageError::NoRoot);
    }
    Ok(Command::IndexStats { data_dir, roots })
}

/// The value of an option: the next argument, when it is not empty and is not an
/// option itself.
fn value(arg: Option<OsString>) -> Result<PathBuf, UsageError> {
    let arg = arg.ok_or(UsageError::MissingValue)?;
    match arg.as_encoded_bytes().first() {
        None => Err(UsageError::EmptyValue),
        Some(&OPTION_START) => Err(UsageError::MissingValue),
        Some(_) => Ok(PathBuf::from(arg)),
    }
}

fn is_help(arg: &OsStr) -> bool {
    HELP.iter().any(|help| arg == *help)
}
