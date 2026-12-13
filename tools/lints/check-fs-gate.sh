#!/usr/bin/env bash
# Checks that the core crate reads files only through its file-opening gate.
#
# clippy forbids `File::open`, `File::open_buffered` and `std::fs::read` in every
# workspace crate; the desktop crate needs the rest of the file system API. In the
# core crate this check forbids, under any name, everything that can open, list or
# resolve a file or run a program, except where the allow list permits it (the
# file-opening gate may use the file system module, the system call crates, foreign
# code, the file functions of dependencies, the listing and resolving calls and code
# for particular targets, and set the file creation mask; every other rule holds
# there too):
# - the word `fs` anywhere: it is the file system module of the standard library
#   (`std::fs`, `std::os::unix::fs`), so neither a renamed `std`, a `use` group, a
#   raw identifier nor a macro argument can reach the module without it;
# - a character outside ASCII in code, that is outside comments, string literals and
#   character literals, a byte order mark at the start of a file and the code of an
#   exempt test module included: Rust takes some of them for white space (U+0085,
#   U+200E, U+200F, U+2028, U+2029) and others into names (the middle dot U+00B7,
#   letters of other scripts), where the patterns of this check see neither, so a
#   path, a macro call or a keyword split by one of them would pass every other rule;
# - a shebang line, a first line that starts with `#!` where the `[` of an inner
#   attribute (`#![...]`) does not follow: the compiler skips that line, while this
#   check would read a quote or `/*` on it as the start of a string or comment that
#   hides the code after it;
# - `process` in a `use` item or next to `::`, and any path segment taken from a
#   macro variable (`$name::`, `::$name`, a repetition joined by `::` as in
#   `$($name)::*`), which a macro could fill with anything; a macro variable or
#   repetition anywhere in a `use` item or in a group of paths (`::{...}`), which
#   can import anything under a new name, also where a macro variable holds the
#   keyword `use`; and every macro meta-variable expression (`${concat(...)}`,
#   `${count(...)}`), which can put a name, such as that of a connection limit,
#   together from parts.
#   Where the allow list lifts the file system rules (a `gate` entry), one call of the
#   process module stays allowed: the file creation mask by its whole path, written
#   without white space right before its arguments (`rustix::process::umask(mask)`),
#   not below another path, not after a word and not inside a macro call or
#   definition. That function of rustix sets a mode mask and runs nothing (what the
#   name `rustix` may stand for instead is listed below); only its path is exempt, so
#   its arguments and the rest of the line are checked as usual;
# - `include!` in any form, and `include_str!` or `include_bytes!` in any form but a
#   plain file name next to the source: `include_str!("v1.sql")`; inside a macro
#   definition (`macro_rules!`) every include fails, as the compiler takes the file
#   next to the code that calls the macro, in whatever directory that is;
# - `#[path = ...]` and `cfg_attr(..., path = ...)`, which pull in any file;
# - the system call crates `libc`, `nix` and `rustix`, and `extern crate`, which
#   renames crates;
# - foreign code, which can call the system directly: `extern` in every other form
#   (an `extern` block, also `unsafe extern`, whose `safe fn` items need no unsafe
#   code to call, an `extern "C" fn` and its pointer type; `#[link]` and
#   `#[link_name]` act on an `extern` block only), `asm!`, `global_asm!` and
#   `naked_asm!`, the symbol attributes `no_mangle`, `export_name` and
#   `link_section`, which can replace a system function the gate calls, and the lint
#   name `unsafe_code` anywhere but inside `forbid(...)` or `deny(...)` that is a
#   whole attribute (`#![forbid(...)]`) or one of the attributes that `cfg_attr` adds
#   after its condition, so that no `allow`, `expect` or `warn` lifts the ban on
#   unsafe code of the crate root; a path (`tool::deny`), a raw identifier
#   (`r#deny`), an argument of another attribute (`wrap(deny(...))`), an attribute
#   inside a macro call or definition and every macro argument count as anywhere: an
#   attribute macro or any other macro can turn `deny(unsafe_code)` into
#   `allow(unsafe_code)`;
# - the functions of dependencies that write or read a file at a path, named after
#   `::`, also as a value, or called as a method, also with type arguments, and also
#   as a raw identifier (`r#export`): `export`, `export_all`, `export_all_into` and
#   `export_to` of ts-rs, `backup`, `restore` and `load_extension...` of rusqlite; a
#   module of the same name stays allowed inside a path (`crate::export::Item`),
#   though not at its end (`use crate::export;`), and a field of the same name stays
#   allowed;
# - listing a directory or resolving a link through `Path` (`read_dir`, `read_link`,
#   `canonicalize`); `Path::metadata` and `Path::exists` stay allowed, they cannot
#   read a file;
# - opening a database file: `Connection::open*`, also `Connection::r#open`, but
#   `open_in_memory`, a renamed `rusqlite` item (`as _` names nothing and stays
#   allowed) and a type alias of `Connection`;
# - a run-time limit of a database connection outside a `limits` entry: the name of
#   one (`SQLITE_LIMIT_ATTACHED` and the others, also after any path, alias, glob or
#   renamed import of their type, as rusqlite makes a limit from that name only) or
#   the C function `sqlite3_limit`, in every other kind of entry too. A raised limit
#   on attached databases lets SQL put together at run time open any file; reading
#   a limit fails too. A `use` item that renames one of these names
#   (`use self::Limit::SQLITE_LIMIT_ATTACHED as A`) fails in a `limits` entry as
#   well, as the new name would carry the limit to other files; `as _` names nothing
#   and stays allowed;
# - a string with SQL that attaches a database (`ATTACH`, then `AS` anywhere after
#   it, whatever expression stands between, also right after a number as in `?1AS`;
#   or `ATTACH` followed by what can only begin its expression, such as `DATABASE`, a
#   quote or a parameter, even with no `AS` in the same string) or copies one into a
#   file (`VACUUM [schema] INTO`, the schema bare or quoted in any of the four SQL
#   ways), which opens a file from SQL; comments count as white space, `ATTACH` needs
#   none before any character that cannot go on a name, and the escapes of the
#   string are resolved first. Plain text that says "attach" and later "as" fails
#   too. The rule also reads the file that `include_str!` or `include_bytes!` takes
#   in outside a macro definition, as it is, and a file it cannot read fails it;
# - a build script, a `build.rs` next to the manifest or a `build` key of the package,
#   which runs at build time and can read any file into the crate;
# - a `path` key in the manifest outside the dependency tables, as `[lib]`, `[[bin]]`,
#   `[[example]]`, `[[test]]` and `[[bench]]` have: it moves a target's source out of
#   the directory this check reads. The manifest is read as TOML, so quoted, escaped
#   and dotted keys and inline tables count too, and a manifest the check cannot read
#   fails it;
# - cargo configuration that can build exempt test code into the library or change
#   how the compiler runs, in `.cargo/config.toml` or `.cargo/config` of the crate
#   directory and of every directory above it up to the repository root (the first
#   that holds `.git`): `rustflags` with `--cfg`, an argument file (`@file`) or
#   `crate-attr`; an `[env]` entry that sets `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`,
#   `CARGO_BUILD_RUSTFLAGS`, `CARGO_TARGET_<triple>_RUSTFLAGS`, `RUSTC_WRAPPER` or
#   `RUSTC_WORKSPACE_WRAPPER`; `build.rustc`, `build.rustc-wrapper` and
#   `build.rustc-workspace-wrapper`; and `include`, which reads another file;
# - an `examples` or `benches` directory next to the source directory: Cargo builds
#   the programs there, and this check does not read them;
# - a symbolic link below the source directory, which would hide files from it;
# - code for particular targets outside the gate: the name of a condition that holds
#   for some targets only (`target_os`, `target_family`, `target_arch`, `target_env`,
#   `target_vendor`, `target_abi`, `target_pointer_width`, `target_endian`,
#   `target_has_atomic`, `target_has_atomic_primitive_alignment`, `unix` and
#   `windows`, every condition about the target that the stable compiler accepts but
#   `target_feature`) anywhere in code, so in `cfg(...)`, inside `any`, `all` and
#   `not`, in the condition of `cfg_attr(...)`, in `cfg!(...)` and in a macro
#   argument alike, also split over lines. clippy runs on Linux only, so the code
#   under such a condition may be code that it never reads; the gate is the one place
#   for it. Test code is exempt (see below), and so are the two bans of
#   unsafe code that the next rule asks of each crate root, only in that root and
#   only where it finds them. The integration tests next to the source directory are
#   test code, and this check does not read them;
# - a crate root without both of its bans of unsafe code,
#   `#![cfg_attr(target_os = "linux", forbid(unsafe_code))]` and
#   `#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]`, in code at the level
#   of the file: outside comments and strings, and outside every macro call, macro
#   definition and inline module. The crate roots are those that Cargo finds in the
#   source directory by itself: `lib.rs`, the library, and each program, `main.rs`,
#   `bin/*.rs` and `bin/*/main.rs`, a crate of its own that the bans of `lib.rs` do
#   not reach. White space and comments between their tokens do not matter, and
#   further lints may follow `unsafe_code`; a ban turned into `allow`, put under
#   another condition, left out or kept for one of the two conditions only fails, and
#   so does a missing `lib.rs`. The rules on foreign code rely on that ban to stop a
#   call such as `unsafe { rusqlite::ffi::sqlite3_open(...) }`.
#
# Comments and the content of string literals are not matched, except the SQL rule.
# The check finds them as the compiler does, token by token: names, lifetimes,
# numbers and literals are read whole with their suffixes, a raw string ends at a
# quote followed by as many `#` as it opened with, and block comments nest. The five
# characters outside ASCII that the compiler takes for white space (U+0085, U+200E,
# U+200F, U+2028 and U+2029) end a name, a lifetime or a suffix there as a space does.
# A character outside ASCII in code fails in an exempt test module too, as the module
# is found in the code that this reading leaves.
# Test code is exempt in two forms only:
# - an inline module, `mod name { ... }`, under a test attribute;
# - a `tests.rs` file or a file of the `testutil` module, when every declaration of
#   that module in the crate (`mod tests;`) is under a test attribute or inside test
#   code, and no module of that name is declared anywhere outside test code. A file
#   that Cargo builds as a program of its own (`main.rs`, `bin/*.rs`,
#   `bin/*/main.rs`) is never exempt, whatever declares it.
# The attributes and the declaration of a test module (`#[cfg(all(test, unix))] mod
# tests;`) count as test code for the rule on code for particular targets; for every
# other rule they stay code of the file that holds them.
# A test attribute is `#[cfg(test)]`, or `#[cfg(all(...))]` with `test` itself one
# of the conditions of `all`. Next to it a declaration may carry only further `cfg`,
# `allow`, `expect`, `warn`, `deny`, `forbid` and `doc` attributes, which cannot turn
# test code on: `cfg_attr`, `cfg(any(...))`, `cfg(not(...))`, a feature alone, an
# inner `#![cfg(test)]` and every other attribute exempt nothing. A declaration counts
# only as an item of a file or of an inline module, outside comments, strings, macro
# calls and macro definitions; a `mod` inside a macro, which a macro could emit with
# any attribute, makes every module of that name count as production code, and one
# named by a macro variable does so for every module. In doubt, code counts as
# production code. The check reads source text: code generated by a macro of another
# crate is not seen, so review still matters.
#
# What the check cannot see, so that other means must cover it:
# - SQL text put together at run time (`format!`, `concat!`) can still attach a
#   database file or copy one with `VACUUM INTO`; the database layer must open its
#   connection with the limit on attached databases set to 0 (`SQLITE_LIMIT_ATTACHED`)
#   and test that both statements then fail. A connection opened in memory, which
#   every file may open, starts with the SQLite default of 10 attached databases, so
#   SQL run on it can attach a database file;
# - a connection limit reached without its name: a `limits` file can hand other code
#   a limit value (a constant, the result of a function or a conversion) or a
#   function or macro that sets a limit to a value its caller gives, and that code
#   can then raise the limit without naming it. The check cannot tell either from a
#   limit the file keeps to itself, so every change to a `limits` file needs a
#   review for both. The gate entry, which may hold foreign and unsafe code, can
#   make a limit from a number or bind the C function under another name, and an
#   identifier that a macro of another crate puts together from parts (`paste`) is
#   not seen;
# - code of other crates, such as a new workspace crate or a path dependency: only the
#   source directory of the core crate is read. Every rule here holds for the core
#   crate only: the desktop shell and the command line crate are not read, their code
#   for particular targets and their crate roots included;
# - whether a crate root outside the source directory bans unsafe code, and what its
#   code does: the integration tests (`tests/*.rs` next to the source directory) are
#   crates of their own that this check does not read, and so would be the roots that
#   a target path of the manifest, an `examples` or `benches` directory or a build
#   script adds, which fail the rules above. A crate root without the ban lets
#   `unsafe { ... }` call the system;
# - sockets, which are not files: clippy's disallowed types and methods forbid them in
#   every crate;
# - build flags and compilers given outside the files above: the environment variables
#   named above, `--config` on the command line, the configuration in the cargo home
#   directory and a `.cargo/config.toml` in any directory above the repository root,
#   which cargo reads up to the file system root while this check stops at the
#   repository. `--cfg test` there builds every exempt test module into the library,
#   so CI must build with none of them set, and `-A unsafe_code` or `--cap-lints`
#   there lifts the ban on unsafe code. The same holds for `rustflags` in a profile of
#   the workspace manifest, which only a nightly cargo reads;
# - foreign code, unsafe code and file functions in code that a macro of another crate
#   generates, such as the test that the ts-rs derive adds for `#[ts(export)]`, which
#   writes the bindings in test builds with the `ts` feature;
# - a file function of a dependency under any other name, or behind a function of
#   another crate: a new dependency, or a new feature of one, must be read for them;
# - a file function of a dependency called through a macro of the crate that puts the
#   call together from its arguments, such as one that takes the method name as a
#   macro variable (`$receiver.$method()`) or adds the parentheses to what it is
#   given: the argument is then a bare name, which this check cannot tell from any
#   other word;
# - what the name `rustix` stands for in the allowed call of the file creation mask:
#   a module of that name, a `use` item that gives another crate or module that name
#   (`use std as rustix;`) or a generic type parameter of that name
#   (`fn f<rustix: Has>()`) sends the allowed spelling to that definition instead of
#   the crate. Its body is read by every rule where it is in this crate, and not
#   where it is in another crate;
# - a macro variable that holds a single token, such as the path separator `::` or a
#   keyword (`$sep:tt` called as `m!(::)`; `$kw:tt` or `$kw:ident`, as an `ident`
#   variable takes a keyword too, called as `m!(use)`): the macro then puts together
#   a path, an import or an alias whose parts this check never sees side by side
#   (`std $sep process $sep Command`, `$kw rusqlite::Connection as C;`). It reads like
#   a macro that joins two expressions with an operator (`$a $op $b`), so the check
#   cannot tell them apart, and each macro of the crate must be read by hand for it;
# - a type alias or a qualified path that a macro builds from its variables:
#   `type $name = $t;` called with `rusqlite::Connection`, then `C::open(path)`, or
#   `<$t>::open($path)`, names the connection only at the call site, where no `type`
#   item stands and `Connection` is not next to `::open`. Each macro of the crate
#   must be read by hand for it too;
# - an associated function of a type of a dependency reached through `Self`: in a
#   trait implementation for that type (`impl Make for rusqlite::Connection`),
#   `Self::open(path)` opens a database file without the name `Connection` next to
#   it. Every trait implementation for a type of a dependency must be read by hand for
#   it;
# - code for particular targets under a condition that this check does not name: a
#   target feature (`target_feature`), a condition about the target that a newer
#   compiler makes stable, a condition that the build profile sets (`debug_assertions`,
#   and `panic`, which some targets other than the desktop ones set to `abort` by
#   default), a condition of a tool (`clippy`, which holds on every target
#   while clippy runs, so that code under `cfg(not(clippy))` is code clippy never
#   reads), a feature of the crate that the manifest of another crate turns on for
#   some targets only (`[target.'cfg(windows)'.dependencies]`), a condition that a
#   build flag sets (`--cfg`, see above), and a condition whose name a macro of
#   another crate puts together from parts (`paste`);
# - code for particular targets that a macro of a gate file makes in another file,
#   such as a macro that adds `#[cfg(windows)]` to each item it is given, called
#   outside the gate, and a module that a gate file declares under such a condition
#   while the file of the module is outside the gate: an entry for a file covers
#   that file alone, not the directory of its modules (an entry for a directory
#   covers every file below it), so `#[cfg(windows)] mod win;` in the gate file
#   `index/fsmode.rs` makes `index/fsmode/win.rs` code for Windows only, with no
#   condition in it. Every change to a gate file, where such a macro or declaration
#   has to be added, needs a review for it.
#
# What fails although it opens no file, and the way out:
# - text that says "attach" and later "as" anywhere in one string literal, at any
#   distance and across lines, or "attach" followed by what can only begin an SQL
#   expression (`"attach database"`, `"attach (optional) files"`, `"attach - then
#   send"`); and the same anywhere in a file that `include_str!` or `include_bytes!`
#   takes in, its SQL comments included, where the error names the line of "attach".
#   Comments of Rust code are not read. No allow list entry lifts the SQL rule, not
#   even the gate one: rewording the text is the way out;
# - a function or method of the crate itself named `export`, `backup` or `restore`,
#   called or taken as a value (`report.export()`, `Type::restore`); defining one
#   passes. Outside the gate entry, renaming it is the way out;
# - every identifier named `no_mangle`, `export_name` or `link_section`, such as a
#   parameter, the raw identifier `r#extern`, and every identifier named
#   `unsafe_code` in any case (`const UNSAFE_CODE`), though not one that only holds
#   it (`unsafe_code_free`). Outside the gate entry, renaming it is the way out;
# - the name of a connection limit where the limit is only read
#   (`conn.limit(Limit::SQLITE_LIMIT_ATTACHED)`), and an identifier of the crate that
#   starts with `SQLITE_LIMIT_` or is `sqlite3_limit`; one that only holds the name
#   (`MAX_SQLITE_LIMIT_ATTACHED`) passes. Reading the limit through a function of the
#   `limits` file, or renaming the identifier, is the way out;
# - the file creation mask in a `gate` entry set in any other spelling than the
#   allowed call: imported, renamed, taken as a value, spaced out, below another path,
#   right after a word (`return rustix::process::umask(mask)`) or inside a macro,
#   also inside what only looks like a macro call, `!(...)` after a word as in
#   `if !(...)`. Calling it by its whole path in a statement or assignment of its
#   own is the way out;
# - `deny(unsafe_code)` or `forbid(unsafe_code)` inside a macro call or definition,
#   even where the macro only passes it on. Putting the attribute outside the macro,
#   on the macro call or on a module around it, is the way out; the crate root bans
#   unsafe code already;
# - `deny(unsafe_code)` or `forbid(unsafe_code)` that a `cfg_attr` adds inside
#   another `cfg_attr`: `cfg_attr(unix, cfg_attr(target_os = "linux",
#   deny(unsafe_code)))`. Joining the conditions in one `cfg_attr(all(...), ...)` is
#   the way out;
# - `include_str!` or `include_bytes!` of a plain file name inside a macro
#   definition, even where every call of the macro sits next to that file. Including
#   the file outside the macro, in a constant that the macro names, is the way out;
# - a character outside ASCII anywhere in code, such as a name with an accented
#   letter or a byte order mark at the start of a file. Comments, strings and
#   character literals may hold any character; a name in ASCII, and a file saved
#   without the mark, is the way out;
# - an inner attribute at the start of a file with a comment between its `#!` and its
#   `[` (`#! /* note */ [forbid(unsafe_code)]`), which this check takes for a shebang
#   line. Moving the comment is the way out;
# - a macro variable or repetition in a `use` item or a group of paths even where it
#   only names an item of the crate (`use crate::{$name};`), a repetition joined by
#   `::` even in the pattern of a macro (`($($part:ident)::*)`), and the token `use`
#   in the pattern of a macro where a macro variable follows it before the next `;`,
#   in the pattern or in the body (`(use $name:ident) => ...`, and
#   `($name:ident use) => { fn $name() {} }`), which imports nothing. Writing the
#   import or the path outside the macro, or the pattern without the token `use`, is
#   the way out;
# - outside the gate and test code, every identifier named like a condition for
#   particular targets, such as the slice method `v.windows(2)`, a variable
#   `let unix = ...`, a function `fn windows()`, a module `mod unix;`, a field
#   `windows` or the module path `std::os::unix`, though not one that only holds the
#   name (`unix_time`); and a condition in `cfg!(...)`, though every target builds
#   the code of both of its branches. The error names the word, not what it stands
#   for. Renaming an identifier of the crate, writing the code without the name (a
#   name of the standard library or of a dependency, such as the slice method
#   `windows`, cannot be renamed: `v.iter().zip(v.iter().skip(1))` needs no
#   `windows`), or moving the code into the gate is the way out;
# - a crate root that bans unsafe code in any other way than its two bans, even a
#   stronger one such as `#![forbid(unsafe_code)]` for every target. Writing the two
#   bans as they are, next to it, is the way out.
#
# Usage: tools/lints/check-fs-gate.sh [SOURCE_DIR [ALLOW_FILE]]
#   SOURCE_DIR defaults to the `src` directory of the core crate, ALLOW_FILE to
#   `fs-gate-allow.txt` next to this script.
# Exit status: 0 when no rule matches, 1 when one does, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 [SOURCE_DIR [ALLOW_FILE]]"

if (($# > 2)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into the result.
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH='' cd -- "$script_dir/../.." && pwd)
source_dir=${1:-$root/crates/aipdx-core/src}
allow_file=${2:-$script_dir/fs-gate-allow.txt}
if [[ ! -d $source_dir ]]; then
    echo "error: $source_dir is not a directory" >&2
    exit 2
fi
if [[ ! -f $allow_file ]]; then
    echo "error: $allow_file is not a file" >&2
    exit 2
fi

exec perl - "$source_dir" "$allow_file" <<'PERL'
use strict;
use warnings;
use Cwd qw(abs_path);
use Encode qw(decode);
use File::Find;
use List::Util qw(min);

binmode(STDERR, ":encoding(UTF-8)");
my ($dir, $allow_file) = @ARGV;
$dir =~ s{/+\z}{};

# What an allow list entry permits: the groups of rules it lifts.
my %KINDS = (
    # The file-opening gate itself. Its group holds the foreign code rules and the
    # rule on the unsafe code lint name too; lifting it allows the one call of the
    # file creation mask as well. Code for particular targets belongs there too.
    gate     => [qw(file_system target_code)],
    # Opening the database file.
    database => [qw(database)],
    # Naming the run-time limits of the database connections, to set and read them.
    limits   => [qw(limits)],
);
# A run-time limit of a database connection: rusqlite makes one only from the name of
# its SQLite constant, which stays in the text after any path, alias or renamed
# import of its type, and `sqlite3_limit` is the C function that sets them. The limit
# on attached databases keeps SQL from opening a file.
my $CONNECTION_LIMIT = qr/\b(?:SQLITE_LIMIT_\w*|sqlite3_limit)\b/;
# The names of the conditions that hold for some targets only, in `cfg`, `cfg_attr`
# and `cfg!`: every condition about the target that the stable compiler accepts, as
# `rustc --print cfg --target <target>` lists them for each target of
# `rustc --print target-list`, but `target_feature`. A condition about the target that
# a new release of the compiler makes stable must be added here. clippy runs on Linux
# only, so the code under such a condition may be code it never reads. As words they
# are found in attributes, in `cfg!` and in macro arguments alike.
my $TARGET_CONDITION = qr/
    \b(?:target_os|target_family|target_arch|target_env|target_vendor|target_abi
    |target_pointer_width|target_endian|target_has_atomic(?:_primitive_alignment)?
    |unix|windows)\b
/x;
# The root of the library crate, and the two inner attributes by which it and every
# program root (`$PROGRAM_ROOT`) ban unsafe code: forbidden on Linux, where clippy and
# the tests run, and denied on every other target. Each is
# matched written without white space and with its string in place, and further lints
# may follow `unsafe_code` in the same ban; the text after it is the one to write.
my $CRATE_ROOT = "lib.rs";
my @ROOT_BANS = (
    [
        qr/\A\#!\[cfg_attr\(target_os="linux",forbid\(unsafe_code(?:,[\w:]+)*,?\),?\)\]\z/,
        '#![cfg_attr(target_os = "linux", forbid(unsafe_code))]',
    ],
    [
        qr/\A\#!\[cfg_attr\(not\(target_os="linux"\),deny\(unsafe_code(?:,[\w:]+)*,?\),?\)\]\z/,
        '#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]',
    ],
);
# Characters outside ASCII. Rust takes some of them for white space, such as the
# left-to-right mark (U+200E), and others into names, such as the middle dot (U+00B7),
# where the patterns below see neither: in code, every one fails.
my $OUTSIDE_ASCII = qr/[^\x00-\x7F]+/;
# The bytes in UTF-8 of the five characters outside ASCII that the compiler takes for
# white space: U+0085, U+200E, U+200F, U+2028 and U+2029. They end a name, a lifetime
# or a literal suffix as a space does.
my $WIDE_SPACE = qr/\xC2\x85|\xE2\x80[\x8E\x8F\xA8\xA9]/;
# A byte of a name, a number or a literal suffix, as the masking of strings and
# comments reads the bytes of a file: a letter, a digit, `_`, and every byte of a
# character outside ASCII but white space, which goes on a name too, as the compiler
# takes letters of other scripts, and fails the check in code anyway.
my $NAME_BYTE = qr/(?!$WIDE_SPACE)[0-9A-Za-z_\x80-\xFF]/;
# A shebang line, which the compiler skips: a first line that starts with `#!`, unless
# the `[` of an inner attribute follows. The compiler also looks for that `[` past
# comments; this check looks past white space only, so a comment there fails too.
my $SHEBANG = qr/\A\#!(?![ \t\n\x0B\f\r]*\[)/;
# The one function of the process module that a file whose kind lifts the file system
# rules may call: it sets the file creation mask and runs nothing. Only its whole
# path counts, written without white space, right before its arguments, after a
# character that ends no path, name or macro variable, with or without white space
# between: that keeps out a path below another one, a raw identifier, a macro
# variable, a `use` item and a call right after a keyword. Only the path is matched,
# so blanking it leaves that character in place.
my $CREATION_MASK_CALL = qr/[^\w\$\#:\s]\s*\Krustix::process::umask(?=\()/;
# A plain file name next to the source, the only thing `include_str!` may name.
my $PLAIN_NAME = qr/\A[A-Za-z0-9_][A-Za-z0-9_.-]*\z/;
# A bracketed attribute body, brackets nested; it holds one capture group.
my $BRACKETS = qr/(\[(?:[^\[\]]++|(?-1))*\])/;
# A bracketed group of tokens of any of the three kinds, brackets nested; it holds one
# capture group.
my $TOKEN_TREE = qr/([(\[{](?:[^(){}\[\]]++|(?-1))*[)\]}])/;
# One argument of an attribute, up to the comma or bracket that ends it.
my $ATTRIBUTE_ARGUMENT = qr/(?:[^(){}\[\],]++|$TOKEN_TREE)*/;
# A lint ban, `forbid(...)` or `deny(...)`; it holds one capture group.
my $LINT_BAN = qr/(?:forbid|deny)\s*(\((?:[^()]++|(?-1))*\))/;
# Attributes, written without white space, that may stand next to a test attribute:
# none of them can turn code on.
my $NEUTRAL_ATTRIBUTE = qr/\A(?:(?:allow|expect|warn|deny|forbid)\(|doc[=(])/;
# Files that may be exempt as test code: `tests.rs` and the `testutil` module.
my $EXEMPTABLE = qr{(?:\A|/)(?:tests|testutil)\.rs\z|(?:\A|/)testutil/};
# Files that Cargo finds and builds as programs of their own, whatever declares them
# as modules too: never test code.
my $PROGRAM_ROOT = qr{\A(?:main\.rs|bin/[^/]+\.rs|bin/[^/]+/main\.rs)\z};
# Directories next to the source directory whose files Cargo builds as programs of
# their own and which this check does not read.
my @PROGRAM_DIRS = ("examples", "benches");
# What separates SQL words: white space and comments, `/* ... */` and `-- ...`. A
# block comment ends at the first `*/`, as in SQLite, and is never taken further: that
# keeps a text of many comments from taking time that grows with its square.
my $SQL_SPACE = qr{(?:\s|(?>(?s:/\*.*?\*/))|--[^\n]*(?:\n|\z))};
# A name in SQL: bare, where `$` is part of a name too, or quoted in one of the four
# ways, a doubled quote standing for itself.
my $SQL_NAME = qr{[\w\$]+|"(?:[^"]|"")*"|'(?:[^']|'')*'|\[[^\]]*\]|`(?:[^`]|``)*`};
# SQL that opens a database file: `ATTACH [DATABASE] <expression> AS <name>` and
# `VACUUM [<schema>] INTO`. `ATTACH` ends where a name cannot go on, so it needs no
# space before a quote, a bracket, a parameter or an operator. `AS` may follow a
# number right away, as in `?1AS`, but not a letter or `_`, which would go on a name.
my $ATTACH = qr/\battach(?![\w\$])/i;
my $AS = qr/(?<![^\W\d])as\b/i;
# `ATTACH` followed by what can only begin its expression: `DATABASE`, a quote, a
# parenthesis, a parameter, an operator, or a name followed by `(`, `||` or `AS`.
my $ATTACH_START = qr{
    \battach(?:$SQL_SPACE+(?:database\b|[^\s\w]|x'|\w+$SQL_SPACE*(?:\(|\|\||as\b))|['"(?])
}xi;
my $VACUUM_INTO = qr{
    \bvacuum(?![\w\$])$SQL_SPACE*(?:(?:$SQL_NAME)$SQL_SPACE*)?(?<![\w\$])into\b
}xi;
# A function of a dependency that writes or reads a file at a path: the binding export
# of ts-rs and the backup, restore and extension loading of rusqlite. After `::` it
# counts unless a path goes on (`crate::export::Item` is a module), so a function
# taken as a value counts too; after `.` only as a method call, not as a field. A raw
# identifier (`r#export`) names the same function.
my $FILE_FUNCTION = qr/(?:r\#)?(?:export(?:_all|_all_into|_to)?|backup|restore|load_extension\w*)\b/;
my $DEPENDENCY_FILE_CALL = qr/
    ::\s*$FILE_FUNCTION(?!\s*::\s*[\w\{*])
    |\.\s*$FILE_FUNCTION\s*(?:\(|::\s*<)
/x;
# What starts a macro definition, `macro_rules! name`, and a macro call, `name!`.
my $MACRO_DEFINITION = qr/\bmacro_rules\s*!\s*(?:r\#)?\w+/;
my $MACRO_CALL = qr/\b\w+\s*!/;
# Name of every module in a `mod` whose name a macro variable gives.
my $ANY_MODULE = "*";
# Compiler arguments that turn code on: a `cfg` flag, an argument file, a crate
# attribute.
my $CODE_FLAG = qr/--cfg|(?:\A|\s)@|crate-attr/;
# Environment variables that carry compiler flags or name a compiler wrapper.
my $BUILD_VARIABLE = qr/\A(?:(?:CARGO_ENCODED_|CARGO_BUILD_|CARGO_TARGET_\w+_)?RUSTFLAGS|RUSTC(?:_WORKSPACE)?_WRAPPER)\z/i;
# Keys of the `build` table that name the compiler or a wrapper around it.
my $COMPILER_KEY = qr/\Arustc(?:-wrapper|-workspace-wrapper)?\z/;

my %allow = read_allow($allow_file);
my $status = 0;

check_manifest();
check_cargo_config();
my @files;
find({ no_chdir => 1, wanted => sub {
    if (-l $_) {
        report($_, 0, "a symbolic link below the source directory hides files from this check", "");
        $File::Find::prune = 1;
        return;
    }
    push @files, $_ if -f $_ && /\.rs\z/;
} }, $dir);

my %sources;
for my $path (@files) {
    (my $relative = $path) =~ s{\A\Q$dir\E/}{};
    $sources{$relative} = parse_source($path);
}
my %test_only = test_only_files(\%sources);
check_root_bans($_, $sources{$_}) for $CRATE_ROOT, sort grep { $_ =~ $PROGRAM_ROOT } keys %sources;
for my $relative (sort keys %sources) {
    next if $test_only{$relative};
    check_file("$dir/$relative", kind_of($relative) // "", $sources{$relative});
}
exit $status;

sub report {
    my ($path, $line, $reason, $code) = @_;
    $code =~ s/\A\s+//;
    print STDERR "error: $path:$line: $reason: $code\n";
    $status = 1;
}

# Reads the allow list: one `<path> <kind>` per line, `#` starts a comment, a path
# ending in `/` covers a directory. A path may have one entry only.
sub read_allow {
    my ($file) = @_;
    open(my $in, "<", $file) or usage_error("cannot read $file: $!");
    my %entries;
    while (my $line = <$in>) {
        $line =~ s/#.*//;
        next if $line !~ /\S/;
        my @fields = split " ", $line;
        usage_error("$file:$.: expected `<path> <kind>`") if @fields != 2;
        my ($path, $kind) = @fields;
        usage_error("$file:$.: unknown kind `$kind`") if !exists $KINDS{$kind};
        usage_error("$file:$.: `$path` has an entry already") if exists $entries{$path};
        $entries{$path} = $kind;
    }
    close($in);
    return %entries;
}

sub usage_error {
    print STDERR "error: $_[0]\n";
    exit 2;
}

# The kind of a file: that of the longest path among the entries that cover it, its
# own or a directory above it. Two such paths never have the same length, so the
# kind does not depend on the order in which the hash keeps the entries.
sub kind_of {
    my ($relative) = @_;
    my ($entry) = sort { length $b <=> length $a }
        grep { $relative eq $_ || (m{/\z} && index($relative, $_) == 0) } keys %allow;
    return defined $entry ? $allow{$entry} : undef;
}

# Tells whether the files of a kind may break the rules of a group; a file of no
# entry has the empty kind and breaks none.
sub lifts {
    my ($kind, $group) = @_;
    return $kind ne "" && grep { $_ eq $group } @{ $KINDS{$kind} };
}

# Checks the manifest of the crate for a build script and for target paths.
sub check_manifest {
    my $crate = "$dir/..";
    my $build = "a build script can read any file into the crate";
    report("$crate/build.rs", 0, $build, "") if -e "$crate/build.rs";
    for my $programs (@PROGRAM_DIRS) {
        report("$crate/$programs", 0, "programs that Cargo builds from here are out of reach of this check", "")
            if -e "$crate/$programs";
    }
    my $manifest = "$crate/Cargo.toml";
    return if !-e $manifest;
    for my $entry (toml_entries($manifest)) {
        my ($key, $line) = @$entry;
        my $shown = join ".", @$key;
        if ($key->[0] eq "package" && @$key > 1 && $key->[1] eq "build") {
            report($manifest, $line, $build, $shown);
        } elsif ($key->[-1] eq "path" && !dependency_path(@$key)) {
            report($manifest, $line, "a target path moves source files out of reach of this check", $shown);
        }
    }
}

# Checks the cargo configuration files that a build in the crate directory reads, up
# to the repository root.
sub check_cargo_config {
    my $at = abs_path("$dir/..");
    while (defined $at) {
        for my $name ("config.toml", "config") {
            my $file = "$at/.cargo/$name";
            check_config_file($file) if -f $file;
        }
        last if -e "$at/.git" || $at eq "/";
        $at = $at =~ m{\A(.+)/[^/]*\z} ? $1 : "/";
    }
}

sub check_config_file {
    my ($file) = @_;
    my %seen;
    for my $entry (toml_entries($file)) {
        my ($key, $line, $strings) = @$entry;
        my $shown = join ".", @$key;
        if ($key->[-1] eq "rustflags" && grep { $_ =~ $CODE_FLAG } @$strings) {
            report($file, $line, "a compiler flag can build test code into the library", $shown);
        } elsif ($key->[0] eq "env" && @$key > 1 && $key->[1] =~ $BUILD_VARIABLE && !$seen{ $key->[1] }++) {
            report($file, $line, "an environment entry can set compiler flags or a compiler", "env.$key->[1]");
        } elsif ($key->[0] eq "build" && @$key == 2 && $key->[1] =~ $COMPILER_KEY) {
            report($file, $line, "a compiler wrapper can add compiler flags", $shown);
        } elsif ($key->[0] eq "include") {
            report($file, $line, "an included configuration file is out of reach of this check", $shown);
        }
    }
}

# Tells whether a key is the path of a dependency: `dependencies.<name>.path`, also
# of the development and build dependencies and below `target.<platform>`.
sub dependency_path {
    my @key = @_;
    splice(@key, 0, 2) if @key == 5 && $key[0] eq "target";
    return @key == 3 && $key[0] =~ /\A(?:(?:dev|build)[-_])?dependencies\z/;
}

# Reads a TOML file into its keys: one entry per key that holds a value, with the
# parts of the key (table and key, quotes and escapes resolved), its line and the
# strings of its value. The keys of an inline table count as keys of their own. Text
# that cannot be read fails the check: what it hides cannot be checked.
sub toml_entries {
    my ($file) = @_;
    open(my $in, "<:encoding(UTF-8)", $file) or usage_error("cannot read $file: $!");
    my $text = do { local $/; <$in> };
    close($in);
    my (@entries, @table);
    my $read = eval {
        pos($text) = 0;
        while (1) {
            toml_space(\$text, 1);
            last if pos($text) >= length $text;
            my $line = toml_line(\$text);
            if ($text =~ /\G\[(\[?)/gc) {
                my $close = $1 ? "]]" : "]";
                @table = toml_key(\$text);
                $text =~ /\G[ \t]*\Q$close\E/gc or die "`$close` expected\n";
            } else {
                my @key = toml_key(\$text);
                $text =~ /\G[ \t]*=/gc or die "`=` expected\n";
                toml_value(\$text, [@table, @key], $line, \@entries);
            }
            toml_space(\$text, 0);
            $text =~ /\G(?:\r?\n|\z)/gc or die "end of line expected\n";
        }
        1;
    };
    if (!$read) {
        report($file, toml_line(\$text), "the check cannot read this TOML, so it cannot check it", $@ =~ s/\n\z//r);
        return;
    }
    return @entries;
}

# Skips blanks and comments, and line breaks when allowed.
sub toml_space {
    my ($text, $breaks) = @_;
    if ($breaks) {
        $$text =~ /\G(?:[ \t]+|\#[^\n]*|\r?\n)*/gc;
    } else {
        $$text =~ /\G(?:[ \t]+|\#[^\n]*)*/gc;
    }
}

sub toml_line {
    my ($text) = @_;
    return 1 + (substr($$text, 0, pos($$text) // 0) =~ tr/\n//);
}

# Reads a key, dotted or not, into its parts.
sub toml_key {
    my ($text) = @_;
    my @parts;
    do {
        $$text =~ /\G[ \t]*/gc;
        if ($$text =~ /\G"((?:[^"\\\n]|\\.)*)"/gc) {
            push @parts, toml_unescape($1);
        } elsif ($$text =~ /\G'([^'\n]*)'/gc) {
            push @parts, $1;
        } elsif ($$text =~ /\G([A-Za-z0-9_-]+)/gc) {
            push @parts, $1;
        } else {
            die "a key expected\n";
        }
        $$text =~ /\G[ \t]*/gc;
    } while ($$text =~ /\G\./gc);
    return @parts;
}

# Reads a value of a key and records its entry; returns the strings it holds.
sub toml_value {
    my ($text, $key, $line, $entries) = @_;
    my @strings;
    $$text =~ /\G[ \t]*/gc;
    if ($$text =~ /\G"""((?:[^"\\]|\\.|"(?!""))*)"""("{0,2})/gcs) {
        push @strings, toml_unescape("$1$2");
    } elsif ($$text =~ /\G'''((?:[^']|'(?!''))*)'''('{0,2})/gc) {
        push @strings, "$1$2";
    } elsif ($$text =~ /\G"((?:[^"\\\n]|\\.)*)"/gc) {
        push @strings, toml_unescape($1);
    } elsif ($$text =~ /\G'([^'\n]*)'/gc) {
        push @strings, $1;
    } elsif ($$text =~ /\G\[/gc) {
        while (1) {
            toml_space($text, 1);
            last if $$text =~ /\G\]/gc;
            # An element is an entry of its own only as an inline table.
            my @inner;
            push @strings, toml_value($text, $key, $line, \@inner);
            push @$entries, grep { @{ $_->[0] } > @$key } @inner;
            toml_space($text, 1);
            $$text =~ /\G,/gc or $$text =~ /\G\]/gc ? last : die "`,` or `]` expected\n";
        }
    } elsif ($$text =~ /\G\{/gc) {
        while (1) {
            toml_space($text, 1);
            last if $$text =~ /\G\}/gc;
            my @inner = toml_key($text);
            $$text =~ /\G[ \t]*=/gc or die "`=` expected\n";
            push @strings, toml_value($text, [@$key, @inner], toml_line($text), $entries);
            toml_space($text, 1);
            $$text =~ /\G,/gc or $$text =~ /\G\}/gc ? last : die "`,` or `}` expected\n";
        }
    } elsif ($$text !~ /\G[^\s,\]\}\#"']+/gc) {
        die "a value expected\n";
    }
    push @$entries, [$key, $line, \@strings];
    return @strings;
}

# Resolves the escapes of a basic string.
sub toml_unescape {
    my ($string) = @_;
    my %simple = (b => "\b", t => "\t", n => "\n", f => "\f", r => "\r", e => "\e");
    $string =~ s{\\(?:([ \t]*\r?\n\s*)|u([0-9A-Fa-f]{4})|U([0-9A-Fa-f]{8})|x([0-9A-Fa-f]{2})|(.))}{
        defined $1 ? "" : defined($2 // $3 // $4) ? chr hex($2 // $3 // $4) : $simple{$5} // $5
    }gse;
    return $string;
}

sub check_file {
    my ($path, $kind, $source) = @_;
    my @lines = split /\n/, $source->{text}, -1;
    my @strings = @{ $source->{strings} };
    my $code = $source->{code};
    # Blanking keeps every offset and line break, so one way to find the line of an
    # offset serves the code before and after it.
    my $at = sub {
        my ($offset, $reason) = @_;
        my $line = 1 + (substr($code, 0, $offset) =~ tr/\n//);
        report($path, $line, $reason, $lines[$line - 1] // "");
    };
    report($path, 1, "a shebang line, which the compiler skips, can hide the code after it from this check", $lines[0])
        if $source->{text} =~ $SHEBANG;
    # Characters outside ASCII fail in exempt test modules too: the span of such a
    # module comes from the masked code, which only they could make differ from the
    # code that the compiler reads.
    while ($code =~ /$OUTSIDE_ASCII/g) {
        $at->($-[0], sprintf("a character outside ASCII in code, which this check cannot read as the compiler does (U+%04X)", ord $&));
    }
    substr($code, $_->[0], $_->[1]) = blank(substr($code, $_->[0], $_->[1])) for @{ $source->{exempt} };
    $code = without_creation_mask_calls($code) if lifts($kind, "file_system");
    # A repetition joined by `::` (`$($part)::*`) puts a path together from macro
    # variables too.
    my @rules = (
        [qr/::\s*process\b|\bprocess\s*::/, "running a program"],
        [qr/\$\s*\w+\s*::|::\s*\$|\)\s*::\s*[*+]/, "a path taken from a macro variable can name any module"],
        [qr/\$\s*\{/, "a macro expression can put a name together from parts"],
        [qr/\bextern\s+crate\b/, "a renamed crate hides from this check"],
    );
    # What only the file-opening gate may do.
    my @file_system_rules = (
        [qr/(?<![\w\$])fs(?!\w)/, "the file system module, under any name"],
        [qr/\b(?:libc|nix|rustix)\b/, "system calls that open or read files"],
        [qr/\b(?:read_dir|read_link|canonicalize)\b/, "listing a directory or resolving a link"],
        [qr/\bextern\b(?!\s*crate\b)/, "a foreign function can open a file around the gate"],
        [qr/\b(?:global_|naked_)?asm\s*!/, "assembly can make system calls that open files"],
        [qr/\b(?:no_mangle|export_name|link_section)\b/, "an exported symbol can replace a system function"],
        [$DEPENDENCY_FILE_CALL, "a function of a dependency reads or writes a file"],
    );
    push @rules, @file_system_rules if !lifts($kind, "file_system");
    my @database_rules = (
        [qr/\bConnection\s*>?\s*::\s*(?:r\#)?open(?!_in_memory\b)\w*/, "a database connection opens a file"],
        [qr/\btype\s+\w+[^;=]*=[^;]*\bConnection\b/, "an alias of the database connection hides from this check"],
    );
    push @rules, @database_rules if !lifts($kind, "database");
    push @rules, [$CONNECTION_LIMIT, "a raised connection limit lets SQL attach a database file"]
        if !lifts($kind, "limits");
    for my $rule (@rules) {
        while ($code =~ /$rule->[0]/g) {
            $at->($-[0], $rule->[1]);
        }
    }
    if (!lifts($kind, "target_code")) {
        # The attributes of a test module declaration are test code too, and so are
        # the bans of unsafe code of a crate root.
        my $targets = $code;
        substr($targets, $_->[0], $_->[1]) = blank(substr($targets, $_->[0], $_->[1]))
            for @{ $source->{test_declarations} }, @{ $source->{root_bans} // [] };
        while ($targets =~ /$TARGET_CONDITION/g) {
            $at->($-[0], "the name of a condition for particular targets, which clippy on Linux may not see: write the code without the name or move it into the gate");
        }
    }
    if (!lifts($kind, "file_system")) {
        my $lints = without_lint_bans($code);
        while ($lints =~ /\bunsafe_code\b/gi) {
            $at->($-[0], "lifting the ban on unsafe code lets code call the system directly");
        }
    }
    while ($code =~ /\#\s*!?\s*(\[(?:[^\[\]]++|(?1))*\])/g) {
        $at->($-[0], "a module path attribute can pull in any file") if $1 =~ /\bpath\s*=/;
    }
    while ($code =~ /\buse\b[^;]*;/g) {
        my ($span, $offset) = ($&, $-[0]);
        $at->($offset, "running a program") if $span =~ /\bprocess\b/;
        $at->($offset, "a renamed database item hides from this check")
            if !lifts($kind, "database") && $span =~ /\brusqlite\b/ && $span =~ /\bas\s+(?!_\W)/;
        $at->($offset, "a renamed connection limit hides from this check")
            if $span =~ /$CONNECTION_LIMIT\s*as\s+(?!_\W)/;
    }
    # A `use` item, or a group of paths (`::{`), that holds a macro variable or
    # repetition anywhere before the `;` that ends it: the macro can import anything
    # under a new name. The group also shows where a macro variable holds the keyword
    # `use` itself. An item with a path segment from a macro variable (`use std::$b;`)
    # gives the reason of that rule too. `use<...>` is no item: it bounds what an
    # `impl Trait` type captures (`impl Iterator<Item = $t> + use<'a>`).
    my $import;
    while ($code =~ /(?<![\$\#])\buse\b(?!\s*<)|::\s*\{|[;\$]/g) {
        if ($& eq ";") {
            undef $import;
        } elsif ($& ne "\$") {
            $import //= $-[0];
        } elsif (defined $import) {
            $at->($import, "an import built from a macro variable can bring in anything");
            undef $import;
        }
    }
    my @definitions = macro_spans($code, $MACRO_DEFINITION);
    while ($code =~ /\binclude(?:_str|_bytes)?\s*!/g) {
        my $offset = $-[0];
        my $rest = substr($code, $offset);
        my $name = $rest =~ /\Ainclude_(?:str|bytes)\s*!\s*\(\s*"S(\d+)"\s*\)/ ? $strings[$1] : "";
        if ($name !~ $PLAIN_NAME) {
            $at->($offset, "including anything but a plain file name next to the source");
        } elsif (grep { $_->[0] <= $offset && $offset < $_->[1] } @definitions) {
            # The compiler takes the file next to the code that calls the macro, which
            # may be in any directory.
            $at->($offset, "an include inside a macro definition reads a file next to where the macro is called");
        } else {
            check_included($path =~ s{[^/]*\z}{}r . $name, sub { $at->($offset, $_[0]) });
        }
    }
    while ($code =~ /"S(\d+)"/g) {
        $at->($-[0], "attaching a database opens a file") if defined file_sql_at(string_text($strings[$1]));
    }
}

# Where the first SQL that opens a database file starts in a text, or undef: `ATTACH`
# with `AS` anywhere after it, whatever expression stands between, `ATTACH` with what
# can only begin its expression, and `VACUUM [<schema>] INTO`. Only the first `ATTACH`
# is followed to an `AS`: an `AS` after a later one is after the first one too, and
# following each one would take time that grows with the square of the text.
sub file_sql_at {
    my ($text) = @_;
    my @starts;
    push @starts, $-[0] if $text =~ $ATTACH_START;
    push @starts, $-[0] if $text =~ $VACUUM_INTO;
    if ($text =~ /$ATTACH/g) {
        my $first = $-[0];
        push @starts, $first if $text =~ /\G.*?$AS/s;
    }
    return min(@starts);
}

# Checks that a crate root holds both bans of unsafe code of @ROOT_BANS at the level
# of the file: in code, so not in a comment or string, and outside every bracket, so
# outside every macro call, macro definition and inline module. A crate root that is
# missing holds neither. Keeps the spans of the bans in the source of that root.
sub check_root_bans {
    my ($relative, $source) = @_;
    my %found;
    if ($source) {
        my $code = $source->{code};
        my ($depth, @spans) = (0);
        while ($code =~ /\#\s*!\s*$BRACKETS|[(){}\[\]]/g) {
            my ($token, $start) = ($&, $-[0]);
            if (length($token) == 1) {
                $depth += $token =~ /[({\[]/ ? 1 : -1;
                next;
            }
            next if $depth != 0;
            (my $flat = $token) =~ s/\s+//g;
            $flat =~ s/"S(\d+)"/"$source->{strings}[$1]"/g;
            my @bans = grep { $flat =~ $_->[0] } @ROOT_BANS;
            next if !@bans;
            $found{ $_->[1] } = 1 for @bans;
            push @spans, [$start, length $token];
        }
        $source->{root_bans} = \@spans;
    }
    for my $ban (grep { !$found{ $_->[1] } } @ROOT_BANS) {
        report("$dir/$relative", 0, "the crate root must ban unsafe code with this attribute", $ban->[1]);
    }
}

# The code with the path of each call of the file creation mask blanked, outside macro
# calls and definitions: a macro may take the path apart and put it together with
# anything. The parenthesis and the arguments keep their text, so every rule still
# reads them, and so do the lines and brackets around the call.
sub without_creation_mask_calls {
    my ($code) = @_;
    my @macros = macro_spans($code, qr/$MACRO_DEFINITION|$MACRO_CALL/);
    # The spans and the calls come in order: one pass over both finds the span each
    # call may be in.
    my ($next, @calls) = (0);
    while ($code =~ /$CREATION_MASK_CALL/g) {
        my ($start, $end) = ($-[0], $+[0]);
        $next++ while $next < @macros && $macros[$next][1] <= $start;
        next if $next < @macros && $macros[$next][0] <= $start;
        push @calls, [$start, $end];
    }
    substr($code, $_->[0], $_->[1] - $_->[0]) = blank(substr($code, $_->[0], $_->[1] - $_->[0])) for @calls;
    return $code;
}

# The code with `forbid(...)` and `deny(...)` blanked where they ban lints: as the
# whole of an attribute, or as one of the attributes that a `cfg_attr` attribute
# adds after its condition. Every other spelling keeps its text: a path (`tool::deny`)
# or a raw identifier (`r#deny`) names some other attribute, and an argument of
# another attribute (`wrap(deny(...))`) goes to whatever that attribute does. An
# attribute inside a macro call or definition keeps its text, and so does every macro
# argument: the macro may take a lint name out of it and put it into any other
# attribute.
sub without_lint_bans {
    my ($code) = @_;
    my $lints = $code;
    # The spans come in order and do not overlap, and the attributes come in order:
    # one pass over both finds the span each attribute may be in.
    my @macros = macro_spans($code, qr/$MACRO_DEFINITION|$MACRO_CALL/);
    my $next = 0;
    while ($code =~ /\#\s*!?\s*$BRACKETS/g) {
        my ($start, $attribute) = ($-[0], $&);
        $next++ while $next < @macros && $macros[$next][1] <= $start;
        next if $next < @macros && $macros[$next][0] <= $start;
        substr($lints, $start, length $attribute) = without_bans_in_attribute($attribute);
    }
    return $lints;
}

# An attribute, `#[...]` or `#![...]`, with the lint bans it holds blanked: its whole
# body when that is `forbid(...)` or `deny(...)`, or each argument of `cfg_attr` after
# the condition that is.
sub without_bans_in_attribute {
    my ($attribute) = @_;
    return $attribute =~ s/\A\#\s*!?\s*\[\s*\K$LINT_BAN(?=\s*\]\z)/blank($&)/er
        if $attribute !~ /\A\#\s*!?\s*\[\s*cfg_attr\s*\(/gc;
    my $blanked = $attribute;
    $attribute =~ /\G$ATTRIBUTE_ARGUMENT/gc;
    while ($attribute =~ /\G,\s*/gc) {
        my $at = pos($attribute);
        if ($attribute =~ /\G$LINT_BAN(?=\s*[,)])/gc) {
            substr($blanked, $at, pos($attribute) - $at) = blank($&);
        } else {
            $attribute =~ /\G$ATTRIBUTE_ARGUMENT/gc;
        }
    }
    return $blanked;
}

# The spans of the macros in the code that start as the given pattern does, calls or
# definitions, from the name of the macro to the bracket that closes its tokens; one
# whose tokens do not close runs to the end of the code. A macro inside another one
# that the pattern matches is part of the outer span.
sub macro_spans {
    my ($code, $start_pattern) = @_;
    my @spans;
    while ($code =~ /$start_pattern\s*(?=[(\[{])/g) {
        my $start = $-[0];
        if ($code !~ /\G$TOKEN_TREE/gc) {
            push @spans, [$start, length $code];
            last;
        }
        push @spans, [$start, pos($code)];
    }
    return @spans;
}

# Checks the text that a source file takes in with `include_str!` or `include_bytes!`
# as SQL, as it is, for it may be run as SQL; a file the check cannot read fails at the
# include.
sub check_included {
    my ($file, $at_include) = @_;
    my $in;
    if (!-f $file || !open($in, "<:raw", $file)) {
        $at_include->("the check cannot read the included file, so it cannot check it");
        return;
    }
    my $text = do { local $/; <$in> };
    close($in);
    my $start = file_sql_at($text);
    return if !defined $start;
    my $line = 1 + (substr($text, 0, $start) =~ tr/\n//);
    report($file, $line, "attaching a database opens a file", (split /\n/, substr($text, $start))[0] // "");
}

# The text of a string literal with its escapes resolved, as SQL receives it: an
# escaped line break, quote, tab or code point separates or quotes SQL words too.
sub string_text {
    my ($content) = @_;
    my %simple = (n => "\n", r => "\r", t => "\t", 0 => "\0", "\\" => "\\", "'" => "'", '"' => '"');
    $content =~ s{\\(?:\n\s*|([nrt0\\'"])|x([0-9A-Fa-f]{2})|u\{([0-9A-Fa-f_]+)\})}{
        defined $1 ? $simple{$1} : defined $2 ? chr(hex $2) : defined $3 ? chr(hex($3 =~ tr/_//dr)) : ""
    }ge;
    return $content;
}

# Replaces comments by spaces and each string literal by `"S<n>"`, its content kept
# in `@$strings`; line breaks stay where they were. The bytes are read token by token,
# as the compiler reads them: a name, a raw identifier (`r#name`), a number, a
# lifetime or label (`'a`, `'r#a`) and a literal with its suffix (`"a"suffix`,
# `'a'suffix`) are taken whole, so the prefix of a raw string (`r"`, `br#"`, `cr"`)
# starts one only where a token starts, never inside a name (`r#r"`), a lifetime
# (`'r"`) or a suffix (`"a"r"`). The prefix of a byte or C literal that is not raw
# (`b"`, `c"`, `b'`) reads as a name before the literal. A comment or literal that
# does not close runs to the end of the text, which the compiler rejects.
sub strip {
    my ($text, $strings) = @_;
    my $out = "";
    # Where the reading of the last character literal that did not close stopped.
    my $unclosed = -1;
    pos($text) = 0;
    while (pos($text) < length $text) {
        if ($text =~ m{\G//[^\n]*}gc) {
            $out .= blank($&);
        } elsif ($text =~ m{\G/\*}gc) {
            $out .= blank("/*" . block_comment_rest(\$text));
        } elsif ($text =~ /\G[bc]?r(\#*)"/gc) {
            my $content = raw_string_rest(\$text, $1);
            $out .= literal($content, $strings) . suffix(\$text);
        } elsif ($text =~ /\G"((?:[^"\\]++|\\.)*+)"?/sgc) {
            my $content = $1;
            $out .= literal($content, $strings) . suffix(\$text);
        } elsif ($text =~ /\G'/gc) {
            $out .= quote_rest(\$text, \$unclosed);
        } elsif ($text =~ /\G$WIDE_SPACE/gc) {
            $out .= $&;
        } elsif ($text =~ /\G(?:r\#)?$NAME_BYTE+/gc) {
            $out .= $&;
        } else {
            $text =~ m{\G(?:[^"'/0-9A-Za-z_\x80-\xFF]++|[\s\S])}gc;
            $out .= $&;
        }
    }
    return $out;
}

# The rest of a block comment after its `/*`, read on from the position of the text:
# a `/*` inside opens a nested comment, so the comment ends at the `*/` that closes
# the first one.
sub block_comment_rest {
    my ($text) = @_;
    my ($start, $depth) = (pos($$text), 1);
    while ($depth > 0) {
        $$text =~ m{\G(?:[^/*]++|/(?!\*)|\*(?!/))*+}gc;
        if ($$text =~ m{\G/\*}gc) {
            $depth++;
        } elsif ($$text =~ m{\G\*/}gc) {
            $depth--;
        } else {
            last;
        }
    }
    return substr($$text, $start, pos($$text) - $start);
}

# The content of a raw string after its opening quote, read on from the position of
# the text past the quote and the same number of `#` that close it.
sub raw_string_rest {
    my ($text, $hashes) = @_;
    my $start = pos($$text);
    my $close = index($$text, "\"$hashes", $start);
    $close = length $$text if $close < 0;
    pos($$text) = min($close + 1 + length $hashes, length $$text);
    return substr($$text, $start, $close - $start);
}

# The suffix of a literal at the position of the text, which is part of the literal:
# a name right after it, such as `r` in `"a"r`.
sub suffix {
    my ($text) = @_;
    return $$text =~ /\G(?!\d)$NAME_BYTE+/gc ? $& : "";
}

# What a quote turns into, read on from the position of the text after it: a
# character literal with its suffix turns into `' '`, and a lifetime or label, raw or
# not, stays code. A quote with one character and a quote after it is a character
# literal, so `'a'` is one and `'a` is a lifetime; a backslash starts an escape.
sub quote_rest {
    my ($text, $unclosed) = @_;
    my $start = pos($$text);
    if ($$text !~ /\G(?:[^\\\x80-\xFF]|[\x80-\xFF][\x80-\xBF]*)'/gc) {
        return "'$&" if $$text =~ /\G(?:r\#)?$NAME_BYTE+/gc;
        return "'" if !escaped_literal_rest($text, $unclosed);
    }
    my $read = substr($$text, $start, pos($$text) - $start);
    return "' '" . ("\n" x ($read =~ tr/\n//)) . suffix($text);
}

# Reads the rest of a character literal that holds an escape, or of any other that
# the readings above do not take, on from the position of the text after its quote,
# and tells whether a quote closes it: the first quote that no backslash escapes,
# unless a line break or `/` comes first, as the compiler reads. An escape has no
# length limit: `'\u{1_0_F_F_F_F}'` is one character, and its `_` may repeat at will.
# Where a literal does not close, the quote that opened it stays code and the
# position at which the reading stopped is kept in `$unclosed`: every quote before
# that position was read as escaped, so reading on from right after one of them
# stops there too, without a closing quote. Such a quote stays code without being
# read again, which keeps the time in proportion to the text.
sub escaped_literal_rest {
    my ($text, $unclosed) = @_;
    my $start = pos($$text);
    return 0 if $start <= $$unclosed;
    $$text =~ m{\G(?:\\[\s\S]|[^'\\\n/])*+}gc;
    return 1 if $$text =~ /\G'/gc;
    $$unclosed = pos($$text);
    pos($$text) = $start;
    return 0;
}

sub literal {
    my ($content, $strings) = @_;
    push @$strings, $content;
    return "\"S$#$strings\"" . ("\n" x ($content =~ tr/\n//));
}

sub blank {
    my ($text) = @_;
    (my $spaces = $text) =~ s/[^\n]/ /g;
    return $spaces;
}

# Reads a source file and finds its module declarations. A `mod` counts as a
# declaration only at item level: inside no bracket but the braces of inline module
# bodies, so not in a macro call or definition, a function body or an expression.
# Every other `mod` is loose: a macro may emit it with any attribute. Returns the
# text, the stripped code with its strings, the declarations, the names of the loose
# modules and the spans of the inline test modules.
sub parse_source {
    my ($path) = @_;
    open(my $in, "<:raw", $path) or die "error: cannot read $path: $!\n";
    my $bytes = do { local $/; <$in> };
    close($in);
    my @strings;
    # Strings and comments are masked on the bytes of the file: every character that
    # starts or ends one is in ASCII, and no byte of a UTF-8 character outside ASCII is.
    # Masking characters instead takes time that grows with the square of a large file
    # that holds a few characters outside ASCII.
    my $code = strip($bytes, \@strings);
    $_ = utf8_text($_) for $code, @strings;
    my %source = (
        text => utf8_text($bytes), code => $code, strings => \@strings, declarations => [], loose => [],
        exempt => [], test_declarations => [],
    );
    my (@open, $pending);
    while ($code =~ /(?<![\w\#\$])mod\b|[{}()\[\]]/g) {
        my ($token, $offset) = ($&, $-[0]);
        if ($token eq "mod") {
            my $tail = substr($code, $offset);
            my $item = !grep { $_->{kind} ne "module" } @open;
            if (!$item || $tail !~ /\Amod\s+(?:r\#)?(\w+)\s*([;{])/) {
                push @{ $source{loose} }, $tail =~ /\Amod\s+(?:r\#)?(\w+)/ ? $1 : $ANY_MODULE;
                next;
            }
            my ($name, $inline, $end) = ($1, $2 eq "{", $offset + $+[0]);
            my ($attributes, $start) = attributes_before($code, $offset);
            my $test = test_attributes($attributes) || grep { $_->{test} } @open;
            push @{ $source{declarations} }, {
                name => $name, inline => $inline, test => $test ? 1 : 0,
                within => [map { $_->{name} } @open],
            };
            push @{ $source{test_declarations} }, [$start, $end - $start] if $test && !$inline;
            $pending = { kind => "module", name => $name, test => $test, start => $start } if $inline;
        } elsif ($token eq "{" && $pending) {
            push @open, $pending;
            undef $pending;
        } elsif ($token =~ /[{(\[]/) {
            push @open, { kind => "other" };
        } else {
            my $closed = pop @open;
            next if !$closed || !$closed->{test} || grep { $_->{test} } @open;
            push @{ $source{exempt} }, [$closed->{start}, $offset + 1 - $closed->{start}];
        }
    }
    return \%source;
}

# The characters of UTF-8 bytes, a byte that is no UTF-8 taken for U+FFFD; a text in
# ASCII stays as it is.
sub utf8_text {
    my ($bytes) = @_;
    return $bytes =~ /[^\x00-\x7F]/ ? decode("UTF-8", $bytes) : $bytes;
}

# The outer attributes and visibility right before the offset of a `mod`, and where
# they start.
sub attributes_before {
    my ($code, $offset) = @_;
    my $prefix = substr($code, 0, $offset);
    return ("", $offset) if $prefix !~ /((?:\#\s*$BRACKETS\s*)*)(?:pub\s*(?:\([^()]*\)\s*)?)?\z/;
    return ($1, $-[1]);
}

# Tells whether outer attributes limit an item to test builds: one is a test
# attribute and the others are neutral or further conditions.
sub test_attributes {
    my ($attributes) = @_;
    my $test = 0;
    while ($attributes =~ /\#\s*$BRACKETS/g) {
        (my $flat = substr($1, 1, -1)) =~ s/\s+//g;
        if ($flat =~ /\Acfg\((.*)\)\z/s) {
            $test ||= test_condition($1);
        } elsif ($flat !~ $NEUTRAL_ATTRIBUTE) {
            return 0;
        }
    }
    return $test;
}

# Tells whether a `cfg` condition, written without white space, holds only in test
# builds: `test`, or `all(...)` with `test` among its own conditions.
sub test_condition {
    my ($condition) = @_;
    return 1 if $condition eq "test";
    return 0 if $condition !~ /\Aall\((.*)\)\z/s;
    my ($depth, $part, @parts) = (0, "");
    for my $char (split //, $1) {
        $depth += $char eq "(" ? 1 : $char eq ")" ? -1 : 0;
        if ($char eq "," && $depth == 0) {
            push @parts, $part;
            $part = "";
        } else {
            $part .= $char;
        }
    }
    return scalar grep { $_ eq "test" } @parts, $part;
}

# The files that count as test code: exemptable files whose every declaration is a
# test one, while no module of their name is declared outside test code. A file in
# test code makes its own declarations test ones, so the set grows until it is stable.
sub test_only_files {
    my ($sources) = @_;
    my %test;
    my $grown = 1;
    while ($grown) {
        my (%declared, %production);
        for my $relative (keys %$sources) {
            my $source = $sources->{$relative};
            $production{$_} = 1 for @{ $source->{loose} };
            for my $declaration (@{ $source->{declarations} }) {
                my $in_test = $test{$relative} || $declaration->{test};
                $production{ $declaration->{name} } = 1 if !$in_test;
                next if $declaration->{inline};
                push @{ $declared{$_} }, $in_test for module_files($relative, $declaration);
            }
        }
        $grown = 0;
        for my $relative (keys %$sources) {
            next if $test{$relative} || $relative !~ $EXEMPTABLE || $relative =~ $PROGRAM_ROOT;
            my $declarations = $declared{$relative} or next;
            next if grep { !$_ } @$declarations;
            next if $production{$ANY_MODULE} || $production{ module_name($relative) };
            $test{$relative} = 1;
            $grown = 1;
        }
    }
    return %test;
}

# The two files a declaration of a file module can name.
sub module_files {
    my ($relative, $declaration) = @_;
    my $parent = $relative =~ m{\A(?:lib|main)\.rs\z|\Abin/[^/]+\.rs\z|\Abin/[^/]+/main\.rs\z|(?:\A|/)mod\.rs\z}
        ? ($relative =~ m{\A(.*)/} ? $1 : "")
        : $relative =~ s/\.rs\z//r;
    my $base = join "/", grep { $_ ne "" } $parent, @{ $declaration->{within} }, $declaration->{name};
    return ("$base.rs", "$base/mod.rs");
}

# The name of the module a file holds.
sub module_name {
    my ($relative) = @_;
    return $relative =~ m{([^/]+)/mod\.rs\z} ? $1 : $relative =~ m{([^/]+)\.rs\z} ? $1 : "";
}
PERL
