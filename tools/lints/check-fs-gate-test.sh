#!/usr/bin/env bash
# Tests tools/lints/check-fs-gate.sh on small synthetic crates: every way around the
# file gate must fail the check, and ordinary code, comments, strings and test code
# must pass it. Each case is a source directory of its own, written to a temporary
# directory and removed at the end.
#
# Usage: tools/lints/check-fs-gate-test.sh
# Exit status: 0 when every case behaves as expected, 1 when one does not, 2 on a
# usage error.
set -euo pipefail

readonly USAGE="usage: $0"
readonly FAIL=1
readonly PASS=0
readonly USAGE_ERROR=2
# Seconds a case may take: every rule must take time in proportion to its input, and
# the large cases below take far longer than this with a rule that does not.
readonly TIME_LIMIT=10
# The two bans of unsafe code that the check asks of each crate root, `lib.rs` and the
# programs (`main.rs`, `bin/*.rs`, `bin/*/main.rs`). `expect` adds them at the end of
# each crate root of a case, creating a missing `lib.rs`, where they move no line of
# the case; a case about the crate roots themselves calls `as_written`.
readonly ROOT_FORBID='#![cfg_attr(target_os = "linux", forbid(unsafe_code))]'
readonly ROOT_DENY='#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]'
readonly ROOT_BANS="$ROOT_FORBID
$ROOT_DENY"
# The reasons the check gives, one per rule: a failing case must give the reason of
# the rule it was written for, not just fail.
readonly FILE_SYSTEM="the file system module, under any name"
readonly SYSTEM_CALL_CRATE="system calls that open or read files"
readonly LISTING="listing a directory or resolving a link"
readonly FOREIGN_FUNCTION="a foreign function can open a file around the gate"
readonly ASSEMBLY="assembly can make system calls that open files"
readonly EXPORTED_SYMBOL="an exported symbol can replace a system function"
readonly LINT_LIFTED="lifting the ban on unsafe code lets code call the system directly"
readonly FILE_FUNCTION="a function of a dependency reads or writes a file"
readonly PROGRAM="running a program"
readonly MACRO_PATH="a path taken from a macro variable can name any module"
readonly MACRO_EXPRESSION="a macro expression can put a name together from parts"
readonly MACRO_IMPORT="an import built from a macro variable can bring in anything"
readonly OUTSIDE_ASCII="a character outside ASCII in code, which this check cannot read as the compiler does"
readonly SHEBANG="a shebang line, which the compiler skips, can hide the code after it from this check"
readonly RENAMED_CRATE="a renamed crate hides from this check"
readonly OPEN_DATABASE="a database connection opens a file"
readonly CONNECTION_ALIAS="an alias of the database connection hides from this check"
readonly RENAMED_DATABASE_ITEM="a renamed database item hides from this check"
readonly CONNECTION_LIMIT="a raised connection limit lets SQL attach a database file"
readonly RENAMED_CONNECTION_LIMIT="a renamed connection limit hides from this check"
readonly PATH_ATTRIBUTE="a module path attribute can pull in any file"
readonly INCLUDE="including anything but a plain file name next to the source"
readonly UNREADABLE_INCLUDE="the check cannot read the included file, so it cannot check it"
readonly MACRO_INCLUDE="an include inside a macro definition reads a file next to where the macro is called"
readonly FILE_SQL="attaching a database opens a file"
readonly BUILD_SCRIPT="a build script can read any file into the crate"
readonly PROGRAM_DIRECTORY="programs that Cargo builds from here are out of reach of this check"
readonly TARGET_PATH="a target path moves source files out of reach of this check"
readonly UNREADABLE_TOML="the check cannot read this TOML, so it cannot check it"
readonly COMPILER_FLAG="a compiler flag can build test code into the library"
readonly ENVIRONMENT_ENTRY="an environment entry can set compiler flags or a compiler"
readonly COMPILER_WRAPPER="a compiler wrapper can add compiler flags"
readonly INCLUDED_CONFIGURATION="an included configuration file is out of reach of this check"
readonly SYMBOLIC_LINK="a symbolic link below the source directory hides files from this check"
readonly TARGET_CODE="the name of a condition for particular targets, which clippy on Linux may not see: write the code without the name or move it into the gate"
readonly ROOT_BAN="the crate root must ban unsafe code with this attribute"

if (($# > 0)); then
    echo "$USAGE" >&2
    exit 2
fi

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
readonly CHECK=$script_dir/check-fs-gate.sh
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
# The check reads cargo configuration up to the repository root, the first directory
# that holds `.git`; this one keeps it inside the cases.
mkdir "$work/.git"
failures=0
# The reason that the next case must give, set by `because` and used up by `expect`.
reason=""
# Whether `expect` adds the bans of the crate root to the next case; `as_written`
# clears it for one case.
add_root_bans=1

# Creates the source directory of a case and prints its path.
new_case() {
    local dir=$work/$1/src
    mkdir -p "$dir"
    printf '%s\n' "$dir"
}

# Writes standard input to a file of a case.
put() {
    mkdir -p "$(dirname -- "$1")"
    cat >"$1"
}

# Writes standard input to a file of a case with each `<U+XXXX>` in it turned into
# that character, so that this script itself stays in ASCII.
put_unicode() {
    mkdir -p "$(dirname -- "$1")"
    perl -CSD -pe 's/<U\+([0-9A-F]{4,6})>/chr hex $1/ge' >"$1"
}

# Sets the reason that the next case must give, or a part of its message.
because() {
    reason=$1
}

# Adds the bans of a crate root at the end of `lib.rs` of a source directory, creating
# a missing one, and of each program root that it holds.
add_root_bans_to() {
    local root
    for root in "$1/lib.rs" "$1/main.rs" "$1"/bin/*.rs "$1"/bin/*/main.rs; do
        if [[ $root == "$1/lib.rs" || -f $root ]]; then
            printf '\n%s\n' "$ROOT_BANS" >>"$root"
        fi
    done
}

# Has the next case checked with its crate roots as written, without the bans that
# `expect` adds.
as_written() {
    add_root_bans=0
}

# Runs the check on a case and compares its exit status with the expected one, and
# its message with the reason set by `because`, if any.
expect() {
    local name=$1 wanted=$2 status=0 wanted_reason=$reason add=$add_root_bans
    reason=""
    add_root_bans=1
    shift 2
    if ((add)) && [[ -d ${1-} ]]; then
        add_root_bans_to "$1"
    fi
    timeout "$TIME_LIMIT" "$CHECK" "$@" >/dev/null 2>"$work/$name.err" || status=$?
    if ((status != wanted)); then
        echo "FAIL $name: exit $status, expected $wanted" >&2
        sed 's/^/    /' "$work/$name.err" >&2
        failures=$((failures + 1))
    elif [[ -n $wanted_reason ]] && ! grep -qF -- "$wanted_reason" "$work/$name.err"; then
        echo "FAIL $name: the reason \"$wanted_reason\" is missing" >&2
        sed 's/^/    /' "$work/$name.err" >&2
        failures=$((failures + 1))
    else
        echo "ok   $name"
    fi
}

# Checks that the last run of a case reported nothing on a file of its source
# directory.
not_reported() {
    local name=$1 file=$2
    if grep -qF -- "/src/$file:" "$work/$name.err"; then
        echo "FAIL $name: $file is reported" >&2
        sed 's/^/    /' "$work/$name.err" >&2
        failures=$((failures + 1))
    else
        echo "ok   $name reports nothing on $file"
    fi
}

# A case with a single `lib.rs` read from standard input.
lib_case() {
    local name=$1 wanted=$2 dir
    dir=$(new_case "$name")
    put "$dir/lib.rs"
    expect "$name" "$wanted" "$dir"
}

# Ways around the gate: each one must fail.
because "$FILE_SYSTEM"
lib_case open-a-file "$FAIL" <<'RS'
use std::fs::File;
pub fn f() { let _ = File::open("x"); }
RS
because "$FILE_SYSTEM"
lib_case read-a-file "$FAIL" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
lib_case stat-through-the-fs-module "$FAIL" <<'RS'
pub fn f() { let _ = std::fs::metadata("x"); }
RS
because "$FILE_SYSTEM"
lib_case module-renamed-in-a-group "$FAIL" <<'RS'
use std::fs::{self as f};
pub fn g(a: &str, b: &str) { let _ = f::copy(a, b); }
RS
because "$FILE_SYSTEM"
lib_case module-in-a-multi-line-group "$FAIL" <<'RS'
use std::{
    fs,
    io,
};
RS
because "$FILE_SYSTEM"
lib_case standard-library-renamed "$FAIL" <<'RS'
use std as s;
pub fn f() { let _ = s::fs::read_to_string("x"); }
RS
because "$FILE_SYSTEM"
lib_case raw-identifier "$FAIL" <<'RS'
use std::r#fs::read;
RS
because "$FILE_SYSTEM"
lib_case unix-extension-module "$FAIL" <<'RS'
use std::os::unix::fs::FileExt;
RS
because "$MACRO_PATH"
lib_case path-from-a-macro-variable "$FAIL" <<'RS'
macro_rules! m { ($a:ident, $f:ident) => { std::$a::$f } }
pub fn f() { let _ = m!(process, Command); }
RS
because "$PROGRAM"
lib_case run-a-program "$FAIL" <<'RS'
pub fn f() { let _ = std::process::Command::new("cat"); }
RS
because "$PROGRAM"
lib_case program-module-renamed-in-a-group "$FAIL" <<'RS'
use std::{process as pr};
pub fn f() { let _ = <pr::Command>::new("cat"); }
RS
because "$INCLUDE"
lib_case include-text-in-brackets "$FAIL" <<'RS'
pub const X: &str = include_str!["/etc/hostname"];
RS
because "$INCLUDE"
lib_case include-text-in-braces "$FAIL" <<'RS'
pub const X: &str = include_str!{"../../../../etc/hostname"};
RS
because "$INCLUDE"
lib_case include-bytes-from-a-parent "$FAIL" <<'RS'
pub const X: &[u8] = include_bytes!("../secret");
RS
because "$INCLUDE"
lib_case include-text-by-absolute-path "$FAIL" <<'RS'
pub const X: &str = include_str!("/etc/hostname");
RS
because "$INCLUDE"
lib_case include-code "$FAIL" <<'RS'
include!("evil.inc");
RS
because "$INCLUDE"
lib_case include-through-a-macro "$FAIL" <<'RS'
macro_rules! inc { ($e:expr) => { include_str!($e) } }
pub const X: &str = inc!("/etc/hostname");
RS
because "$PATH_ATTRIBUTE"
lib_case module-path-attribute "$FAIL" <<'RS'
#[path = "/etc/evil.rs"]
mod evil;
RS
because "$PATH_ATTRIBUTE"
lib_case module-path-in-cfg-attr "$FAIL" <<'RS'
#[cfg_attr(all(), path = "evil.rs")]
mod evil;
RS
because "$SYSTEM_CALL_CRATE"
lib_case system-call-crate "$FAIL" <<'RS'
pub const FLAGS: i32 = libc::O_RDONLY;
RS
because "$RENAMED_CRATE"
lib_case renamed-crate "$FAIL" <<'RS'
extern crate std as s;
RS
# Foreign code: a system function called around the gate, and the lint levels that
# would let unsafe code do so.
because "$FOREIGN_FUNCTION"
lib_case foreign-function-that-needs-no-unsafe-call "$FAIL" <<'RS'
unsafe extern "C" { safe fn getpid() -> i32; }
pub fn f() -> i32 { getpid() }
RS
because "$FOREIGN_FUNCTION"
lib_case linked-foreign-block-without-an-abi "$FAIL" <<'RS'
#[link(name = "c")]
extern { fn open(path: *const u8, flags: i32) -> i32; }
RS
because "$FOREIGN_FUNCTION"
lib_case function-with-a-foreign-abi "$FAIL" <<'RS'
pub extern "C" fn f() {}
RS
because "$FOREIGN_FUNCTION"
lib_case foreign-function-pointer "$FAIL" <<'RS'
pub type Open = unsafe extern "C" fn(*const u8, i32) -> i32;
RS
because "$ASSEMBLY"
lib_case inline-assembly "$FAIL" <<'RS'
pub fn f() { core::arch::asm!("syscall"); }
RS
because "$ASSEMBLY"
lib_case global-assembly "$FAIL" <<'RS'
std::arch::global_asm!(".globl open");
RS
for symbol in 'no_mangle' 'export_name = "open"' 'link_section = ".init_array"'; do
    because "$EXPORTED_SYMBOL"
    lib_case "exported-symbol-$(printf '%s' "$symbol" | tr -c 'a-z' '-')" "$FAIL" <<RS
#[unsafe($symbol)]
pub static HOOK: u8 = 0;
RS
done
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-on-an-item "$FAIL" <<'RS'
#[allow(unsafe_code)]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-for-the-module "$FAIL" <<'RS'
#![allow(unsafe_code)]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-expected "$FAIL" <<'RS'
#[expect(unsafe_code, reason = "a system call")]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-lowered-to-a-warning "$FAIL" <<'RS'
#[warn(clippy::all, unsafe_code)]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-on-one-platform "$FAIL" <<'RS'
#[cfg_attr(target_os = "macos", allow(unsafe_code))]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-through-a-macro "$FAIL" <<'RS'
macro_rules! lint { ($level:meta) => { #[$level] pub fn f() {} } }
lint!(allow(unsafe_code));
RS
# A macro can turn a ban it takes as an argument into an allowance.
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-through-a-macro-from-a-ban "$FAIL" <<'RS'
macro_rules! lint { (deny($l:ident)) => { #[allow($l)] pub fn f() {} } }
lint!(deny(unsafe_code));
RS
because "$LINT_LIFTED"
lib_case unsafe-code-allowed-through-a-macro-from-a-ban-attribute "$FAIL" <<'RS'
macro_rules! lint { (#[forbid($l:ident)]) => { #[allow($l)] pub fn f() {} } }
lint!(#[forbid(unsafe_code)]);
RS
# White space may stand between the name of a macro and its `!`.
because "$LINT_LIFTED"
lib_case unsafe-code-banned-in-a-macro-call-spaced-out "$FAIL" <<'RS'
macro_rules! lint { (#[deny($l:ident)] $i:item) => { #[allow($l)] $i } }
lint ! { #[deny(unsafe_code)] pub fn f() {} }
RS
because "$LINT_LIFTED"
lib_case unsafe-code-banned-in-a-macro-definition "$FAIL" <<'RS'
macro_rules! lint { () => { #[deny(unsafe_code)] pub fn f() {} } }
RS
because "$LINT_LIFTED"
lib_case unsafe-code-under-an-attribute-of-another-crate-named-deny "$FAIL" <<'RS'
#[lint_tools::deny(unsafe_code)]
pub fn f() {}
RS
because "$LINT_LIFTED"
lib_case unsafe-code-under-a-raw-attribute-of-another-crate-named-deny "$FAIL" <<'RS'
#[lint_tools::r#deny(unsafe_code)]
pub fn f() {}
RS
# An attribute of another crate can turn a ban among its arguments into an allowance.
because "$LINT_LIFTED"
lib_case unsafe-code-banned-in-the-arguments-of-another-attribute "$FAIL" <<'RS'
#[lint_tools::wrap(deny(unsafe_code))]
pub fn f() {}
RS
# Functions of dependencies that write or read a file at a path.
because "$FILE_FUNCTION"
lib_case export-type-bindings "$FAIL" <<'RS'
pub fn f(cfg: &ts_rs::Config) { let _ = crate::Info::export_all(cfg); }
RS
because "$FILE_FUNCTION"
lib_case export-type-bindings-through-the-trait "$FAIL" <<'RS'
pub fn f(cfg: &ts_rs::Config) { let _ = <crate::Info as ts_rs::TS>::export(cfg); }
RS
because "$FILE_FUNCTION"
lib_case export-function-taken-as-a-value "$FAIL" <<'RS'
pub fn f() -> fn(&ts_rs::Config) -> Result<(), ts_rs::ExportError> { crate::Info::export_all }
RS
because "$FILE_FUNCTION"
lib_case back-up-a-database-into-a-file "$FAIL" <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = c.backup(rusqlite::MAIN_DB, "copy.db", None); }
RS
because "$FILE_FUNCTION"
lib_case restore-a-database-with-type-arguments "$FAIL" <<'RS'
pub fn f(c: &mut rusqlite::Connection) { let _ = c.restore::<_, _, fn(_)>(rusqlite::MAIN_DB, "a.db", None); }
RS
because "$FILE_FUNCTION"
lib_case load-a-database-extension "$FAIL" <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = rusqlite::Connection::load_extension_enable(c); }
RS
# A raw identifier names the same function.
because "$FILE_FUNCTION"
lib_case export-type-bindings-through-a-raw-identifier "$FAIL" <<'RS'
pub fn f(cfg: &ts_rs::Config) { let _ = crate::Info::r#export(cfg); }
RS
because "$FILE_FUNCTION"
lib_case back-up-a-database-through-a-raw-identifier "$FAIL" <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = c.r#backup(rusqlite::MAIN_DB, "copy.db", None); }
RS
because "$OPEN_DATABASE"
lib_case open-a-database-through-a-raw-identifier "$FAIL" <<'RS'
pub fn f() { let _ = rusqlite::Connection::r#open("x.db"); }
RS
because "$LISTING"
lib_case list-a-directory-through-path "$FAIL" <<'RS'
pub fn f(p: &std::path::Path) { let _ = p.read_dir(); }
RS
because "$LISTING"
lib_case resolve-a-link-through-path "$FAIL" <<'RS'
pub fn f(p: &std::path::Path) { let _ = p.canonicalize(); }
RS
because "$OPEN_DATABASE"
lib_case open-a-database "$FAIL" <<'RS'
pub fn f() { let _ = rusqlite::Connection::open("x.db"); }
RS
because "$RENAMED_DATABASE_ITEM"
lib_case database-connection-renamed "$FAIL" <<'RS'
use rusqlite::Connection as C;
RS
because "$CONNECTION_ALIAS"
lib_case database-connection-alias "$FAIL" <<'RS'
type C = rusqlite::Connection;
RS
because "$FILE_SQL"
lib_case attach-a-database "$FAIL" <<'RS'
pub const SQL: &str = "attach database 'other.db' as other";
RS
for sql in "ATTACH 'other.db' AS other" "attach ?1 as other" "ATTACH :path AS other" \
    "attach other_db as other" "ATTACH lower('A.DB') AS other" "attach 'a' || '.db' as other"; do
    because "$FILE_SQL"
    lib_case "attach-a-database-as-$(printf '%s' "$sql" | tr -c 'A-Za-z0-9' '-')" "$FAIL" <<RS
pub const SQL: &str = "$sql";
RS
done
because "$FILE_SQL"
lib_case copy-a-database-into-a-file "$FAIL" <<'RS'
pub const SQL: &str = "VACUUM INTO 'copy.db'";
RS
# SQLite needs no white space after `ATTACH` and takes comments for white space.
because "$FILE_SQL"
lib_case attach-a-database-in-parentheses "$FAIL" <<'RS'
pub const SQL: &str = "ATTACH('a.db') AS x";
RS
because "$FILE_SQL"
lib_case attach-a-database-after-a-block-comment "$FAIL" <<'RS'
pub const SQL: &str = "ATTACH/**/'a.db' AS x";
RS
because "$FILE_SQL"
lib_case attach-a-database-without-spaces "$FAIL" <<'RS'
pub const SQL: &str = "ATTACH'a.db'AS x";
RS
because "$FILE_SQL"
lib_case attach-a-database-after-a-line-comment "$FAIL" <<'RS'
pub const SQL: &str = "ATTACH--note
'a.db' AS x";
RS
because "$FILE_SQL"
lib_case attach-a-database-after-an-escaped-line-break "$FAIL" <<'RS'
pub const SQL: &str = "ATTACH--note\n'a.db' AS x";
RS
because "$FILE_SQL"
lib_case copy-a-database-of-a-schema-into-a-file "$FAIL" <<'RS'
pub const SQL: &str = "VACUUM main INTO 'copy.db'";
RS
because "$FILE_SQL"
lib_case copy-a-database-into-a-file-after-a-comment "$FAIL" <<'RS'
pub const SQL: &str = "VACUUM/**/INTO 'copy.db'";
RS
because "$FILE_SQL"
lib_case copy-a-database-of-a-quoted-schema-into-a-file "$FAIL" <<'RS'
pub const SQL: &str = "VACUUM\"main\"INTO'copy.db'";
RS

# A case whose `lib.rs` holds the given SQL in a raw string.
sql_case() {
    local name=$1 wanted=$2 sql=$3 dir
    dir=$(new_case "$name")
    printf 'pub const SQL: &str = r#"%s"#;\n' "$sql" >"$dir/lib.rs"
    expect "$name" "$wanted" "$dir"
}
# Every name quoting of SQLite names the schema, and any expression can stand
# between `ATTACH` and `AS`, also right after `ATTACH`.
because "$FILE_SQL"
sql_case copy-a-database-of-a-single-quoted-schema-into-a-file "$FAIL" "VACUUM 'main' INTO 'copy.db'"
because "$FILE_SQL"
sql_case copy-a-database-of-a-schema-with-a-doubled-quote-into-a-file "$FAIL" \
    "VACUUM 'ma''in' INTO 'copy.db'"
because "$FILE_SQL"
sql_case copy-a-database-of-a-schema-with-a-doubled-double-quote-into-a-file "$FAIL" \
    "VACUUM \"ma\"\"in\" INTO 'copy.db'"
because "$FILE_SQL"
sql_case copy-a-database-of-a-schema-whose-name-holds-a-dollar-into-a-file "$FAIL" \
    "VACUUM ma\$in INTO 'copy.db'"
because "$FILE_SQL"
sql_case attach-a-database-in-brackets "$FAIL" "ATTACH[a.db]AS x"
because "$FILE_SQL"
sql_case attach-a-database-in-backticks "$FAIL" 'ATTACH`a.db`AS x'
because "$FILE_SQL"
sql_case attach-a-database-from-a-named-parameter "$FAIL" "ATTACH:p AS x"
because "$FILE_SQL"
sql_case attach-a-database-from-an-at-parameter "$FAIL" "ATTACH@p AS x"
because "$FILE_SQL"
sql_case attach-a-database-after-a-sign "$FAIL" "ATTACH+'a.db'AS x"
because "$FILE_SQL"
sql_case attach-a-database-from-a-case-expression "$FAIL" "ATTACH CASE WHEN 1 THEN 'a.db' END AS x"
because "$FILE_SQL"
sql_case attach-a-database-from-a-negation "$FAIL" "ATTACH NOT 0 AS x"
because "$FILE_SQL"
sql_case attach-a-database-across-lines "$FAIL" "ATTACH
    'a.db'
AS x"
because "$FILE_SQL"
sql_case attach-a-database-from-an-expression-with-as-on-the-next-line "$FAIL" "ATTACH NOT ?1
AS x"
# A numbered parameter ends at its last digit, so `AS` may follow it right away.
because "$FILE_SQL"
sql_case attach-a-database-from-a-numbered-parameter-right-before-as "$FAIL" "ATTACH ?1AS x"
because "$FILE_SQL"
sql_case attach-a-database-from-an-expression-that-ends-in-a-numbered-parameter "$FAIL" \
    "ATTACH NOT ?123aS x"
# The first of two strings that run time puts together.
because "$FILE_SQL"
lib_case attach-a-database-split-across-two-strings "$FAIL" <<'RS'
pub const SQL: [&str; 2] = ["ATTACH DATABASE ?1 ", "AS x"];
RS

# SQL in a file that a source file takes in, next to that source file: the check
# reports the line of the included file.
dir=$(new_case attach-a-database-in-an-included-file)
put "$dir/lib.rs" <<'RS'
pub mod schema;
RS
put "$dir/schema/mod.rs" <<'RS'
pub const SCHEMA: &str = include_str!("v1.sql");
RS
put "$dir/schema/v1.sql" <<'SQL'
CREATE TABLE t (x INTEGER);
ATTACH 'other.db' AS other;
SQL
because "/schema/v1.sql:2: $FILE_SQL"
expect attach-a-database-in-an-included-file "$FAIL" "$dir"
dir=$(new_case copy-a-database-from-included-bytes)
put "$dir/lib.rs" <<'RS'
pub const SCRIPT: &[u8] = include_bytes!("copy.txt");
RS
put "$dir/copy.txt" <<'SQL'
VACUUM /* the whole file */ INTO 'copy.db';
SQL
because "$FILE_SQL"
expect copy-a-database-from-included-bytes "$FAIL" "$dir"
# The check reports the line of the first SQL that opens a file.
dir=$(new_case copy-and-attach-a-database-in-an-included-file)
put "$dir/lib.rs" <<'RS'
pub const SCHEMA: &str = include_str!("v1.sql");
RS
put "$dir/v1.sql" <<'SQL'
VACUUM INTO ?1;
CREATE TABLE t (x INTEGER);
ATTACH 'other.db' AS other;
SQL
because "/v1.sql:1: $FILE_SQL"
expect copy-and-attach-a-database-in-an-included-file "$FAIL" "$dir"
because "$UNREADABLE_INCLUDE"
lib_case include-a-file-that-is-not-there "$FAIL" <<'RS'
pub const SCHEMA: &str = include_str!("missing.sql");
RS
# An include inside a macro definition takes the file next to the code that calls
# the macro, not next to the definition: here the harmless `v1.sql` next to the
# definition is not the one built in.
dir=$(new_case attach-a-database-through-a-macro-called-from-another-directory)
put "$dir/lib.rs" <<'RS'
#[macro_use]
mod defs;
pub mod sub;
RS
put "$dir/defs.rs" <<'RS'
macro_rules! schema {
    () => {
        include_str!("v1.sql")
    };
}
RS
put "$dir/v1.sql" <<'SQL'
CREATE TABLE t (x INTEGER);
SQL
put "$dir/sub/mod.rs" <<'RS'
pub fn schema() -> &'static str {
    schema!()
}
RS
put "$dir/sub/v1.sql" <<'SQL'
ATTACH 'other.db' AS other;
SQL
because "/defs.rs:3: $MACRO_INCLUDE"
expect attach-a-database-through-a-macro-called-from-another-directory "$FAIL" "$dir"
dir=$(new_case copy-a-database-through-a-macro-called-from-another-directory)
put "$dir/lib.rs" <<'RS'
macro_rules! script { () => { include_bytes!("copy.txt") } }
pub mod sub;
RS
put "$dir/copy.txt" <<'SQL'
SELECT 1;
SQL
put "$dir/sub/mod.rs" <<'RS'
pub const SCRIPT: &[u8] = script!();
RS
put "$dir/sub/copy.txt" <<'SQL'
VACUUM INTO 'copy.db';
SQL
because "$MACRO_INCLUDE"
expect copy-a-database-through-a-macro-called-from-another-directory "$FAIL" "$dir"
# Every way to write a macro definition, with a harmless file next to it.
macro_include_case() {
    local name=$1 dir
    dir=$(new_case "$name")
    put "$dir/lib.rs"
    put "$dir/v1.sql" <<<'CREATE TABLE t (x INTEGER);'
    because "$MACRO_INCLUDE"
    expect "$name" "$FAIL" "$dir"
}
macro_include_case include-in-a-macro-defined-in-parentheses <<'RS'
macro_rules! schema ( () => { include_str!("v1.sql") } );
RS
macro_include_case include-in-a-macro-defined-in-brackets <<'RS'
macro_rules! schema [ () => { include_bytes!("v1.sql") } ];
RS
macro_include_case include-in-a-macro-with-a-raw-name-spaced-out <<'RS'
macro_rules ! r#schema{ () => { include_str!("v1.sql") } }
RS
macro_include_case include-in-a-later-arm-of-a-macro <<'RS'
macro_rules! schema {
    (none) => { "" };
    (v1) => { concat!(include_str!("v1.sql"), "") };
}
RS
macro_include_case include-in-a-macro-defined-by-a-macro <<'RS'
macro_rules! outer { () => { macro_rules! inner { () => { include_str!("v1.sql") } } } }
RS
macro_include_case include-in-a-macro-defined-inside-a-macro-call <<'RS'
macro_rules! keep { ($($i:tt)*) => { $($i)* } }
keep! {
    macro_rules! schema { () => { include_str!("v1.sql") } }
}
RS
macro_include_case include-in-a-macro-under-a-test-attribute <<'RS'
#[cfg(test)]
macro_rules! schema { () => { include_str!("v1.sql") } }
RS
because "$INCLUDE"
lib_case include-code-of-a-plain-name-in-a-macro "$FAIL" <<'RS'
macro_rules! code { () => { include!("v1.rs"); } }
RS
# Outside a macro definition, the check still reads the included file: in an
# argument of a macro call and after a definition.
dir=$(new_case attach-a-database-in-a-file-included-in-a-macro-argument)
put "$dir/lib.rs" <<'RS'
pub const SCHEMA: &str = concat!(include_str!("v1.sql"), "");
RS
put "$dir/v1.sql" <<'SQL'
ATTACH 'other.db' AS other;
SQL
because "/v1.sql:1: $FILE_SQL"
expect attach-a-database-in-a-file-included-in-a-macro-argument "$FAIL" "$dir"
dir=$(new_case attach-a-database-in-a-file-included-after-a-macro-definition)
put "$dir/lib.rs" <<'RS'
macro_rules! two { () => { 2 } }
pub const SCHEMA: &str = include_str!("v1.sql");
RS
put "$dir/v1.sql" <<'SQL'
ATTACH 'other.db' AS other;
SQL
because "/v1.sql:1: $FILE_SQL"
expect attach-a-database-in-a-file-included-after-a-macro-definition "$FAIL" "$dir"
because "$FILE_SYSTEM"
lib_case code-after-a-quote-character "$FAIL" <<'RS'
pub fn f() -> char { let quote = '"'; let _ = std::fs::read("x"); quote }
RS
because "$FILE_SYSTEM"
lib_case test-module-also-built-with-a-feature "$FAIL" <<'RS'
#[cfg(any(test, feature = "extra"))]
mod helpers { pub fn f() { let _ = std::fs::read("x"); } }
RS
because "$FILE_SYSTEM"
lib_case test-module-whose-attribute-a-macro-drops "$FAIL" <<'RS'
macro_rules! keep { (#[$a:meta] mod $n:ident { $($b:tt)* }) => { pub mod $n { $($b)* } } }
keep! {
#[cfg(test)]
mod evil { pub fn f() { let _ = std::fs::read("x"); } }
}
RS
because "$FILE_SYSTEM"
lib_case test-module-in-a-nested-macro-definition "$FAIL" <<'RS'
macro_rules! outer { () => { macro_rules! inner { () => {
    #[cfg(test)] mod t { pub fn f() { let _ = std::fs::read("x"); } }
} } } }
RS
because "$FILE_SYSTEM"
lib_case test-module-under-cfg-attr "$FAIL" <<'RS'
#[cfg_attr(feature = "extra", cfg(test))]
mod helpers { pub fn f() { let _ = std::fs::read("x"); } }
RS
because "$FILE_SYSTEM"
lib_case test-module-under-not-not-test "$FAIL" <<'RS'
#[cfg(not(not(test)))]
mod helpers { pub fn f() { let _ = std::fs::read("x"); } }
RS
because "$FILE_SYSTEM"
lib_case test-module-whose-all-holds-test-only-inside "$FAIL" <<'RS'
#[cfg(all(any(test, feature = "extra")))]
mod helpers { pub fn f() { let _ = std::fs::read("x"); } }
RS
because "$FILE_SYSTEM"
lib_case code-after-a-raw-string-that-holds-a-quote "$FAIL" <<'RS'
#[cfg(test)]
mod t { const S: &str = r##"a"#}b"##; }
pub fn f() { let _ = std::fs::read("x"); }
RS

# A `tests.rs` file whose declaration only looks like a test module.
tests_file_case() {
    local name=$1 dir
    dir=$(new_case "$name")
    put "$dir/lib.rs"
    put "$dir/tests.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
    expect "$name" "$FAIL" "$dir"
}
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-cfg-test-in-a-comment <<'RS'
/*
#[cfg(test)]
mod tests;
*/
pub mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-cfg-test-in-a-string <<'RS'
pub const NOTE: &str = "
#[cfg(test)]
mod tests;
";
pub mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-whose-attribute-a-macro-drops <<'RS'
macro_rules! keep { (#[$a:meta] mod $n:ident;) => { pub mod $n; } }
keep! {
#[cfg(test)]
mod tests;
}
RS

because "$FILE_SYSTEM"
tests_file_case tests-file-also-declared-for-builds-without-tests <<'RS'
#[cfg(test)]
mod tests;
#[cfg(not(test))]
pub mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-also-declared-for-a-feature <<'RS'
#[cfg(test)]
mod tests;
#[cfg(feature = "extra")]
pub mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-also-declared-under-a-raw-name <<'RS'
#[cfg(test)]
mod tests;
#[cfg(not(test))]
pub mod r#tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-cfg-attr <<'RS'
#[cfg_attr(all(), cfg(test))]
mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-any-test <<'RS'
#[cfg(any(test, feature = "extra"))]
mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-not-not-test <<'RS'
#[cfg(not(not(test)))]
mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-declared-under-another-attribute <<'RS'
#[cfg(test)]
#[some_crate::keep]
mod tests;
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-whose-name-a-macro-also-declares <<'RS'
#[cfg(test)]
mod tests;
macro_rules! declare { () => { pub mod tests; } }
declare!();
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-next-to-a-module-named-by-a-macro <<'RS'
#[cfg(test)]
mod tests;
macro_rules! declare { ($name:ident) => { pub mod $name; } }
declare!(tests);
RS
because "$FILE_SYSTEM"
tests_file_case tests-file-whose-attribute-a-macro-definition-drops <<'RS'
macro_rules! keep { () => {
#[cfg(test)]
mod tests;
} }
RS

dir=$(new_case tests-file-with-an-inner-test-attribute)
put "$dir/lib.rs" <<'RS'
pub mod tests;
RS
put "$dir/tests.rs" <<'RS'
#![cfg(test)]
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect tests-file-with-an-inner-test-attribute "$FAIL" "$dir"

dir=$(new_case module-with-an-inner-test-attribute)
put "$dir/lib.rs" <<'RS'
mod helper;
RS
put "$dir/helper.rs" <<'RS'
#![cfg(test)]
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect module-with-an-inner-test-attribute "$FAIL" "$dir"

dir=$(new_case testutil-also-declared-for-builds-without-tests)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod testutil;
#[cfg(not(test))]
pub mod testutil;
RS
put "$dir/testutil.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect testutil-also-declared-for-builds-without-tests "$FAIL" "$dir"

# Cargo also builds `src/bin/<name>.rs` as a program of its own, so a test declaration
# of a neighbour program cannot exempt it.
for name in tests testutil; do
    dir=$(new_case "program-named-$name-in-the-bin-directory")
    put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
    put "$dir/bin/app.rs" <<RS
#[cfg(test)]
mod $name;
fn main() {}
RS
    put "$dir/bin/$name.rs" <<'RS'
fn main() { let _ = std::fs::read("x"); }
RS
    because "$FILE_SYSTEM"
    expect "program-named-$name-in-the-bin-directory" "$FAIL" "$dir"
done
# `bin/testutil/main.rs` is a file of the `testutil` module for a test declaration,
# but Cargo builds it as the program `testutil`.
dir=$(new_case program-in-a-testutil-directory-of-the-bin-directory)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod bin {
    mod testutil;
}
RS
put "$dir/bin/testutil/mod.rs" <<'RS'
mod main;
RS
put "$dir/bin/testutil/main.rs" <<'RS'
fn main() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect program-in-a-testutil-directory-of-the-bin-directory "$FAIL" "$dir"
# A program in a directory of its own keeps its test file next to `main.rs`; Cargo
# does not build that file as a program.
dir=$(new_case test-file-of-a-program-in-its-own-directory)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
put "$dir/bin/app/main.rs" <<'RS'
#[cfg(test)]
mod tests;
fn main() {}
RS
put "$dir/bin/app/tests.rs" <<'RS'
fn reads() { let _ = std::fs::read("x"); }
RS
expect test-file-of-a-program-in-its-own-directory "$PASS" "$dir"

# Programs that Cargo builds from directories next to the source directory.
for programs in examples benches; do
    dir=$(new_case "programs-in-$programs")
    put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
    put "$dir/../$programs/tests.rs" <<'RS'
fn main() { let _ = std::fs::read("x"); }
RS
    because "$PROGRAM_DIRECTORY"
    expect "programs-in-$programs" "$FAIL" "$dir"
done

# The exemption is for `tests.rs` and the `testutil` module only, not for names that
# merely contain them.
for name in tests2 mytests testutil_extra helpers; do
    dir=$(new_case "test-file-named-$name")
    put "$dir/lib.rs" <<RS
#[cfg(test)]
mod $name;
RS
    put "$dir/$name.rs" <<'RS'
fn f() { let _ = std::fs::read("x"); }
RS
    because "$FILE_SYSTEM"
    expect "test-file-named-$name" "$FAIL" "$dir"
done

# The test declaration sits in an inner module and names `a/tests.rs`; the plain one
# at the top names `tests.rs`.
dir=$(new_case tests-file-declared-for-tests-only-in-another-module)
put "$dir/lib.rs" <<'RS'
pub mod tests;
mod a {
    #[cfg(test)]
    mod tests;
}
RS
put "$dir/a/tests.rs" <<'RS'
RS
put "$dir/tests.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect tests-file-declared-for-tests-only-in-another-module "$FAIL" "$dir"

dir=$(new_case testutil-file-below-a-production-module)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod testutil;
pub mod helpers;
RS
put "$dir/testutil/mod.rs" <<'RS'
RS
put "$dir/helpers.rs" <<'RS'
pub mod testutil;
RS
put "$dir/helpers/testutil.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect testutil-file-below-a-production-module "$FAIL" "$dir"

dir=$(new_case tests-file-without-cfg-test)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
mod tests;
RS
put "$dir/tests.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$FILE_SYSTEM"
expect tests-file-without-cfg-test "$FAIL" "$dir"

dir=$(new_case build-script)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
put "$dir/../build.rs" <<'RS'
fn main() {}
RS
because "$BUILD_SCRIPT"
expect build-script "$FAIL" "$dir"

# A manifest that moves a target's source elsewhere.
manifest_case() {
    local name=$1 dir
    dir=$(new_case "$name")
    put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
    mkdir -p "$dir/../other"
    put "$dir/../other/lib.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
    put "$dir/../Cargo.toml"
    expect "$name" "$FAIL" "$dir"
}
because "$TARGET_PATH"
manifest_case library-path-in-the-manifest <<'TOML'
[package]
name = "p"

[lib]
path = "other/lib.rs"
TOML
because "$TARGET_PATH"
manifest_case binary-path-in-the-manifest <<'TOML'
[package]
name = "p"

[[bin]]
name = "b"
path = "other/lib.rs"
TOML
because "$TARGET_PATH"
manifest_case library-path-as-a-dotted-key <<'TOML'
lib.path = "other/lib.rs"

[package]
name = "p"
TOML
because "$TARGET_PATH"
manifest_case library-path-under-a-quoted-key <<'TOML'
[package]
name = "p"
[lib]
"path" = "other/lib.rs"
TOML
because "$TARGET_PATH"
manifest_case library-path-under-a-literal-key <<'TOML'
[package]
name = "p"
[lib]
'path' = "other/lib.rs"
TOML
because "$TARGET_PATH"
manifest_case library-path-under-an-escaped-key <<'TOML'
[package]
name = "p"
[lib]
"pat\u0068" = "other/lib.rs"
TOML
because "$TARGET_PATH"
manifest_case library-path-as-a-dotted-quoted-key <<'TOML'
lib."path" = "other/lib.rs"
[package]
name = "p"
TOML
because "$TARGET_PATH"
manifest_case library-path-in-an-inline-table <<'TOML'
lib = { name = "p", path = "other/lib.rs" }
[package]
name = "p"
TOML
because "$TARGET_PATH"
manifest_case binary-path-in-an-array-of-inline-tables <<'TOML'
bin = [
    { name = "b", path = "other/lib.rs" },
]
[package]
name = "p"
TOML
because "$TARGET_PATH"
manifest_case library-path-under-a-spaced-header <<'TOML'
[package]
name = "p"
[ lib ]
path = "other/lib.rs"
TOML
because "$BUILD_SCRIPT"
manifest_case build-script-key <<'TOML'
[package]
name = "p"
build = "gen.rs"
TOML
because "$BUILD_SCRIPT"
manifest_case build-script-under-a-quoted-key <<'TOML'
[package]
name = "p"
"build" = "gen.rs"
TOML
because "$BUILD_SCRIPT"
manifest_case build-script-as-a-dotted-key <<'TOML'
package.name = "p"
package.build = "gen.rs"
TOML
because "$UNREADABLE_TOML"
manifest_case manifest-the-check-cannot-read <<'TOML'
[package]
name = "p
TOML

# Cargo configuration that turns test code on or changes the compiler. Each case is
# a repository of its own, with `.git` at its root, the crate in `crates/core` and the
# configuration file at the given place.
config_case() {
    local name=$1 place=$2 repo=$work/$1
    mkdir -p "$repo/.git" "$repo/crates/core/src"
    put "$repo/crates/core/src/lib.rs" <<'RS'
#[cfg(test)]
pub mod helpers { pub fn f() { let _ = std::fs::read("x"); } }
RS
    put "$repo/$place"
    expect "$name" "$FAIL" "$repo/crates/core/src"
}
because "$COMPILER_FLAG"
config_case cfg-test-flag-next-to-the-crate crates/core/.cargo/config.toml <<'TOML'
[build]
rustflags = ["--cfg", "test"]
TOML
because "$COMPILER_FLAG"
config_case cfg-test-flag-at-the-repository-root .cargo/config <<'TOML'
[target.x86_64-unknown-linux-gnu]
rustflags = "-C debuginfo=1 --cfg=test"
TOML
because "$COMPILER_FLAG"
config_case argument-file-between-root-and-crate crates/.cargo/config.toml <<'TOML'
target.'cfg(unix)'.rustflags = ["-C", "debuginfo=1", "@flags.txt"]
TOML
because "$COMPILER_FLAG"
config_case escaped-cfg-flag .cargo/config.toml <<'TOML'
build = { rustflags = ["\u002d-cfg", "test"] }
TOML
because "$ENVIRONMENT_ENTRY"
config_case compiler-flags-in-the-environment-table .cargo/config.toml <<'TOML'
[env]
RUSTFLAGS = "--cfg test"
TOML
because "$ENVIRONMENT_ENTRY"
config_case encoded-compiler-flags-as-an-environment-table .cargo/config.toml <<'TOML'
[env.CARGO_ENCODED_RUSTFLAGS]
value = "-Cdebuginfo=1"
force = true
TOML
because "$COMPILER_WRAPPER"
config_case compiler-wrapper .cargo/config.toml <<'TOML'
[build]
rustc-wrapper = "tools/wrap"
TOML
because "$INCLUDED_CONFIGURATION"
config_case included-configuration .cargo/config.toml <<'TOML'
include = "more.toml"
TOML
because "$UNREADABLE_TOML"
config_case configuration-the-check-cannot-read .cargo/config.toml <<'TOML'
[build
rustflags = ["--cfg", "test"]
TOML

dir=$(new_case linked-directory)
mkdir -p "$work/elsewhere"
put "$work/elsewhere/hidden.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
ln -s "$work/elsewhere" "$dir/linked"
because "$SYMBOLIC_LINK"
expect linked-directory "$FAIL" "$dir"

dir=$(new_case database-entry-allows-only-the-database)
put "$dir/db.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
put "$work/database-entry-allows-only-the-database/allow.txt" <<'TXT'
db.rs database
TXT
because "$FILE_SYSTEM"
expect database-entry-allows-only-the-database "$FAIL" "$dir" \
    "$work/database-entry-allows-only-the-database/allow.txt"

dir=$(new_case database-entry-allows-no-foreign-code)
put "$dir/db.rs" <<'RS'
#[allow(unsafe_code)]
unsafe extern "C" { fn sqlite3_open(name: *const u8, db: *mut *mut u8) -> i32; }
RS
put "$work/database-entry-allows-no-foreign-code/allow.txt" <<'TXT'
db.rs database
TXT
because "$FOREIGN_FUNCTION"
expect database-entry-allows-no-foreign-code "$FAIL" "$dir" \
    "$work/database-entry-allows-no-foreign-code/allow.txt"

# The gate entry lifts the file system rules only.
gate_case() {
    local name=$1 dir
    dir=$(new_case "$name")
    put "$dir/lib.rs" <<'RS'
pub mod safefs;
RS
    put "$dir/safefs/mod.rs" <<'RS'
pub mod helper;
RS
    put "$dir/safefs/helper.rs"
    expect "$name" "$FAIL" "$dir" "$work/gate-allow.txt"
}
put "$work/gate-allow.txt" <<'TXT'
safefs/ gate
TXT
because "$PROGRAM"
gate_case program-run-by-the-gate <<'RS'
pub fn f() { let _ = std::fs::read("x"); let _ = std::process::Command::new("sh"); }
RS
because "$PATH_ATTRIBUTE"
gate_case module-path-attribute-in-the-gate <<'RS'
#[path = "/etc/evil.rs"]
mod evil;
RS
because "$INCLUDE"
gate_case code-included-by-the-gate <<'RS'
include!("evil.inc");
RS

# Ordinary code: each one must pass.
lib_case plain-code "$PASS" <<'RS'
use std::io::Read;
use std::path::Path;
pub fn size(p: &Path) -> bool { p.metadata().is_ok() && p.exists() }
pub fn read(mut r: impl Read) -> String { let mut s = String::new(); let _ = r.read_to_string(&mut s); s }
pub fn process(line: &str) -> usize { let safefs = line.len(); safefs }
pub struct SafeFs { pub fs_count: usize }
pub const NOTE: &str = "an attachment";
RS
lib_case rule-words-in-comments-and-strings "$PASS" <<'RS'
//! std::fs::read and include!("x") in a module comment.
/// fs::read in a doc comment.
pub fn f() -> (&'static str, &'static str, &'static str) {
    // std::fs::File::open("x") in a line comment.
    /* include_str!["/etc/hostname"] in a /* nested */ block comment */
    let a = "std::fs::read(\"x\") and process::Command";
    let b = r#"fs "quoted" #[path = "x"]"#;
    let c = b"libc::open";
    (a, b, std::str::from_utf8(c).unwrap_or_default())
}
pub fn g<'a>(x: &'a str) -> &'a str { let _ = ('\'', '"', '\u{1F600}'); x }
RS
lib_case unsafe-code-banned-and-foreign-words-elsewhere "$PASS" <<'RS'
#![cfg_attr(target_os = "linux", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code, clippy::undocumented_unsafe_blocks))]
//! No `extern "C"` block, `asm!`, `#[no_mangle]` or `allow(unsafe_code)` here.
#[deny(UNSAFE_CODE)]
pub fn external(asm: u8, linked: bool) -> &'static str {
    let _ = (asm, linked);
    "extern \"C\" { } and allow(unsafe_code) in a string"
}
RS
lib_case unsafe-code-banned-among-the-attributes-of-cfg-attr "$PASS" <<'RS'
#[cfg_attr(test, allow(dead_code), forbid(unsafe_code),)]
pub fn f() {}
RS
lib_case unsafe-code-banned-after-a-macro-call "$PASS" <<'RS'
macro_rules! two { () => { 2 } }
pub const N: [u8; 2] = [two!(), 1];
#[deny(unsafe_code)]
pub fn f() {}
RS
lib_case module-and-attribute-named-like-a-file-function "$PASS" <<'RS'
pub mod export;
use crate::export::{self as report, Report};
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, export_to = "gen/"))]
pub struct Info { pub backup: bool }
pub fn f(info: &Info, cfg: &ts_rs::Config) -> (Report, bool, String) {
    let text = <Info as ts_rs::TS>::export_to_string(cfg).unwrap_or_default();
    (crate::export::Report::default(), info.backup && report::restored(), text)
}
RS
lib_case glob-import-from-a-module-named-like-a-file-function "$PASS" <<'RS'
pub mod export;
use crate::export::*;
RS
dir=$(new_case include-a-file-next-to-the-source)
put "$dir/lib.rs" <<'RS'
pub const SCHEMA: &str = include_str!("v1.sql");
RS
put "$dir/v1.sql" <<'SQL'
-- Attachments of a message, kept as rows; reattach them as needed.
CREATE TABLE attachments (id INTEGER PRIMARY KEY, name TEXT);
SQL
expect include-a-file-next-to-the-source "$PASS" "$dir"
# The file name is next to the including file, in its directory.
dir=$(new_case include-a-file-next-to-a-source-in-a-directory)
put "$dir/lib.rs" <<'RS'
pub mod schema;
RS
put "$dir/schema/mod.rs" <<'RS'
pub const SCHEMA: &str = include_str!("v1.sql");
RS
put "$dir/schema/v1.sql" <<'SQL'
CREATE TABLE t (x INTEGER);
SQL
expect include-a-file-next-to-a-source-in-a-directory "$PASS" "$dir"
# A file included in an argument of a macro call or after a macro definition is read
# next to the source; a macro definition in a comment or a string is none, and a
# macro may name a constant that includes the file outside the macro.
dir=$(new_case include-a-file-outside-macro-definitions)
put "$dir/lib.rs" <<'RS'
// macro_rules! commented { () => { include_str!("v1.sql") } }
pub const WORDS: &str = "macro_rules! quoted { () => {";
macro_rules! two { () => { 2 } }
pub const SCHEMA: &str = include_str!("v1.sql");
pub const BOTH: &str = concat!(include_str!("v1.sql"), "");
macro_rules! schema { () => { crate::SCHEMA } }
pub fn schema() -> &'static str { schema!() }
RS
put "$dir/v1.sql" <<'SQL'
CREATE TABLE t (x INTEGER);
SQL
expect include-a-file-outside-macro-definitions "$PASS" "$dir"
lib_case anonymous-database-import "$PASS" <<'RS'
use rusqlite as _;
pub fn f() { let _ = rusqlite::Connection::open_in_memory(); }
RS
lib_case raw-identifiers-named-like-file-functions "$PASS" <<'RS'
pub fn f() -> crate::r#export::Report { crate::r#export::Report::default() }
pub fn g() { let _ = rusqlite::Connection::r#open_in_memory(); }
RS
lib_case inline-test-modules "$PASS" <<'RS'
pub fn f() {}

#[cfg(test)]
mod tests {
    #[test]
    fn reads() { let _ = std::fs::read("x"); }
}

#[cfg(all(test, unix))]
mod unix_tests {
    fn helper() { if true { let _ = std::fs::read_dir("."); } }
}
RS
lib_case test-modules-under-nested-and-stacked-conditions "$PASS" <<'RS'
pub fn f() {}

#[cfg(all(test, any(unix, all(windows, target_env = "msvc"))))]
mod nested {
    fn reads() { let _ = std::fs::read("x"); }
}

/// Tests that need a Unix file system.
#[cfg(unix)]
#[cfg(all(target_os = "linux", test))]
#[allow(clippy::unwrap_used, reason = "tests")]
pub(crate) mod stacked {
    fn reads() { let _ = std::fs::read("x"); }
}
RS
lib_case messages-that-say-attach "$PASS" <<'RS'
pub const HINT: &str = "Attach the log file to the issue";
pub const NOTE: &str = "attachments are kept; attach them again later";
pub const ASK: &str = "Please attach, then send";
pub const ITEM: &str = "a vacuum cleaner";
RS
sql_case text-that-says-attach-before-punctuation "$PASS" "Attach: the log, then [send] it (now)"
sql_case words-that-only-contain-attach "$PASS" "reattach the attachment as text; attached as a file"
sql_case name-that-starts-with-attach "$PASS" "SELECT attach\$id AS id FROM t"
sql_case vacuum-without-into "$PASS" "VACUUM main; -- moves the free pages into the end"
# Many words "attach" and no "as": the check must still finish within the time limit.
dir=$(new_case many-attach-words-in-one-string)
perl -e 'print "pub const NOTE: &str = \"", "attach x " x 20000, "\";\n"' >"$dir/lib.rs"
expect many-attach-words-in-one-string "$PASS" "$dir"
dir=$(new_case many-attach-words-in-an-included-file)
put "$dir/lib.rs" <<'RS'
pub const NOTES: &str = include_str!("notes.txt");
RS
perl -e 'print "attach x " x 50000, "\n"' >"$dir/notes.txt"
expect many-attach-words-in-an-included-file "$PASS" "$dir"
# Many SQL block comments: each one must end at its own `*/`.
dir=$(new_case many-vacuum-words-between-comments-in-one-string)
perl -e 'print "pub const NOTE: &str = \"", "vacuum /*x*/ " x 30000, "\";\n"' >"$dir/lib.rs"
expect many-vacuum-words-between-comments-in-one-string "$PASS" "$dir"
dir=$(new_case many-attach-words-between-comments-in-an-included-file)
put "$dir/lib.rs" <<'RS'
pub const NOTES: &str = include_str!("notes.txt");
RS
perl -e 'print "attach /*x*/ " x 30000, "\n"' >"$dir/notes.txt"
because "/notes.txt:1: $FILE_SQL"
expect many-attach-words-between-comments-in-an-included-file "$FAIL" "$dir"
# Many attributes and many macro calls in one file.
dir=$(new_case many-attributes-and-macro-calls)
perl -e 'print "#[a] m!(); " x 30000, "\n"' >"$dir/lib.rs"
expect many-attributes-and-macro-calls "$PASS" "$dir"
lib_case raw-string-that-holds-a-quote "$PASS" <<'RS'
pub const NOTE: &str = r#"say "fs" and "process::Command" here"#;
RS
lib_case test-module-inside-an-inline-module "$PASS" <<'RS'
pub mod platform {
    pub fn f() {}

    #[cfg(test)]
    mod tests {
        fn reads() { let _ = std::fs::read("x"); }
    }
}
RS

dir=$(new_case dependency-paths-in-the-manifest)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
put "$dir/../Cargo.toml" <<'TOML'
[package]
name = "p"

[dependencies]
near = { path = "../near" }

[target.'cfg(unix)'.dependencies.far]
path = "../far"

[dev-dependencies]
helper = { path = "../helper" } # a [lib] path = "x" in a comment

[ target . "cfg(windows)" . build-dependencies . tool ]
path = "../tool"
TOML
expect dependency-paths-in-the-manifest "$PASS" "$dir"

dir=$(new_case manifest-that-only-mentions-paths)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
put "$dir/../Cargo.toml" <<'TOML'
[package]
name = "p"
version.workspace = true # build = "gen.rs" in a comment
description = """
[lib]
path = "other/lib.rs"
"""
readme = 'README.md'

[lib]
crate-type = ["rlib"] # path = "other/lib.rs" in a comment

[dependencies]
serde = { workspace = true, optional = true }

[features]
extra = ["dep:serde"]

[[bench]]
name = "speed"
harness = false
TOML
expect manifest-that-only-mentions-paths "$PASS" "$dir"

repo=$work/ordinary-cargo-configuration
mkdir -p "$repo/.git" "$repo/crates/core/src"
put "$repo/crates/core/src/lib.rs" <<'RS'
pub fn f() {}
RS
put "$repo/.cargo/config.toml" <<'TOML'
[env]
# Where generated bindings go; "RUSTFLAGS = '--cfg test'" in a comment.
TS_RS_EXPORT_DIR = { value = "src/lib/gen", relative = true }

[build]
rustflags = ["-C", "debuginfo=1"]

[target.x86_64-unknown-linux-gnu]
linker = "cc"

[alias]
t = "test -p core"
TOML
expect ordinary-cargo-configuration "$PASS" "$repo/crates/core/src"

dir=$(new_case tests-file-under-cfg-test)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod tests;
RS
put "$dir/tests.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
expect tests-file-under-cfg-test "$PASS" "$dir"

dir=$(new_case test-files-declared-in-several-ways)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod testutil;
pub mod gate;
pub mod plain;
#[cfg(test)]
mod inline {
    mod tests;
}
RS
put "$dir/plain.rs" <<'RS'
#[cfg(test)]
mod tests;
RS
put "$dir/gate/mod.rs" <<'RS'
#[cfg(unix)]
#[cfg(all(unix, test))]
pub(crate) mod tests;
RS
for file in testutil/mod.rs testutil/fixtures.rs gate/tests.rs plain/tests.rs inline/tests.rs; do
    put "$dir/$file" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
done
printf 'pub mod fixtures;\n' >>"$dir/testutil/mod.rs"
expect test-files-declared-in-several-ways "$PASS" "$dir"

dir=$(new_case the-gate-itself)
put "$dir/safefs/mod.rs" <<'RS'
use std::fs::{self, OpenOptions};
pub fn f(p: &std::path::Path) {
    let _ = fs::read_link(p);
    let _ = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(p);
}
RS
expect the-gate-itself "$PASS" "$dir"

dir=$(new_case foreign-code-in-the-gate)
put "$dir/safefs/sys.rs" <<'RS'
#![allow(unsafe_code)]
#[expect(unsafe_code, reason = "the system call the standard library does not wrap")]
unsafe extern "C" { fn openat(dir: i32, path: *const u8, flags: i32) -> i32; }
RS
expect foreign-code-in-the-gate "$PASS" "$dir"

dir=$(new_case database-entry)
put "$dir/db.rs" <<'RS'
pub fn f(p: &std::path::Path) { let _ = rusqlite::Connection::open(p); }
RS
put "$work/database-entry/allow.txt" <<'TXT'
# The one file that opens the database.
db.rs database
TXT
expect database-entry "$PASS" "$dir" "$work/database-entry/allow.txt"

# Overlapping entries: a `gate` directory entry and a `database` entry of each of many
# files in it, the directory written first or last. The longest path decides: the
# files of an entry of their own open the database, the other file of the directory
# uses the file system. The entries come out of a hash in any order, and with this
# many files an order that happens to give each file its own entry is rare.
readonly OVERLAPPING_FILES=12
overlap_case() {
    local name=$1 directory_first=$2 dir allow i
    dir=$(new_case "$name")
    allow=$work/$name/allow.txt
    printf 'pub mod d;\n' >"$dir/lib.rs"
    put "$dir/d/gate.rs" <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
    printf 'pub mod gate;\n' >"$dir/d/mod.rs"
    : >"$allow"
    ((directory_first)) && printf 'd/ gate\n' >>"$allow"
    for ((i = 1; i <= OVERLAPPING_FILES; i++)); do
        printf 'pub mod db%02d;\n' "$i" >>"$dir/d/mod.rs"
        printf 'pub fn f(p: &std::path::Path) { let _ = rusqlite::Connection::open(p); }\n' >"$dir/d/$(printf 'db%02d' "$i").rs"
        printf 'd/db%02d.rs database\n' "$i" >>"$allow"
    done
    ((directory_first)) || printf 'd/ gate\n' >>"$allow"
    expect "$name" "$PASS" "$dir" "$allow"
}
overlap_case overlapping-entries-directory-first 1
overlap_case overlapping-entries-directory-last 0

# A case with one module, `m.rs`, read from standard input, which the allow list
# names with the given kind.
kind_case() {
    local name=$1 wanted=$2 kind=$3 dir
    dir=$(new_case "$name")
    printf 'pub mod m;\n' >"$dir/lib.rs"
    put "$dir/m.rs"
    printf 'm.rs %s\n' "$kind" >"$work/$name/allow.txt"
    expect "$name" "$wanted" "$dir" "$work/$name/allow.txt"
}

# Connection limits: only a limits entry may name one, to set it or to read it.
because "$CONNECTION_LIMIT"
lib_case connection-limit-raised "$FAIL" <<'RS'
use rusqlite::limits::Limit;
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 10); }
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-read "$FAIL" <<'RS'
pub fn f(c: &rusqlite::Connection) -> i32 { c.limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED).unwrap_or(0) }
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-through-a-called-method "$FAIL" <<'RS'
use rusqlite::{Connection, limits::Limit};
pub fn f(c: &Connection) { let _ = Connection::set_limit(c, Limit::SQLITE_LIMIT_LENGTH, 1 << 30); }
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-through-a-renamed-type "$FAIL" <<'RS'
use rusqlite::limits::Limit as L;
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(L::SQLITE_LIMIT_ATTACHED, 10); }
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-through-a-type-alias "$FAIL" <<'RS'
type L = rusqlite::limits::Limit;
pub const A: L = L::SQLITE_LIMIT_ATTACHED;
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-through-a-glob "$FAIL" <<'RS'
use rusqlite::limits::Limit::*;
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(SQLITE_LIMIT_ATTACHED, 10); }
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-renamed "$FAIL" <<'RS'
pub use rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED as ATTACHED;
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-through-a-raw-identifier "$FAIL" <<'RS'
pub const A: rusqlite::limits::Limit = rusqlite::limits::Limit::r#SQLITE_LIMIT_ATTACHED;
RS
because "$CONNECTION_LIMIT"
lib_case connection-limit-in-a-macro-argument "$FAIL" <<'RS'
macro_rules! raise { ($c:expr, $l:ident) => { $c.set_limit(rusqlite::limits::Limit::$l, 10) } }
pub fn f(c: &rusqlite::Connection) { let _ = raise!(c, SQLITE_LIMIT_ATTACHED); }
RS
# A macro meta-variable expression can put the name of a limit together from parts
# that are not the name; no entry lifts the rule, not even the gate one.
because "$MACRO_EXPRESSION"
lib_case connection-limit-put-together-by-a-macro-expression "$FAIL" <<'RS'
use rusqlite::limits::Limit::*;
macro_rules! join { ($a:ident, $b:ident) => { ${concat($a, $b)} } }
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(join!(SQLITE_LIMIT, _ATTACHED), 10); }
RS
because "$MACRO_EXPRESSION"
kind_case macro-expression-spaced-out-in-the-gate "$FAIL" gate <<'RS'
macro_rules! each { ($($x:expr),*) => { [$($x + $ { index() }),*] } }
pub const A: [usize; 2] = each!(1, 2);
RS
# `${` in strings, format strings, comments and after a character literal is no
# macro expression.
lib_case dollar-and-brace-outside-macro-expressions "$PASS" <<'RS'
// ${concat(a, b)} in a comment.
pub const HOME: &str = "${HOME}";
pub const RAW: &str = r"${concat(SQLITE_LIMIT, _ATTACHED)}";
pub fn shown(x: u8) -> String { format!("${x}") }
pub fn is_dollar(c: char) -> bool { if c == '$' { true } else { false } }
pub fn is_dollar_byte(b: u8) -> bool { if b == b'$' { true } else { false } }
RS
because "$CONNECTION_LIMIT"
kind_case connection-limit-through-the-c-function-in-the-gate "$FAIL" gate <<'RS'
#[allow(unsafe_code)]
pub fn f(c: &rusqlite::Connection) { let _ = unsafe { rusqlite::ffi::sqlite3_limit(c.handle(), 7, 10) }; }
RS
because "$CONNECTION_LIMIT"
kind_case connection-limit-of-the-c-library-in-the-gate "$FAIL" gate <<'RS'
pub const A: i32 = rusqlite::ffi::SQLITE_LIMIT_ATTACHED;
RS
because "$CONNECTION_LIMIT"
kind_case connection-limit-in-the-database-entry "$FAIL" database <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 0); }
RS
because "$OPEN_DATABASE"
kind_case limits-entry-opens-no-database "$FAIL" limits <<'RS'
pub fn f(p: &std::path::Path) { let _ = rusqlite::Connection::open(p); }
RS
because "$RENAMED_DATABASE_ITEM"
kind_case limits-entry-renames-no-database-item "$FAIL" limits <<'RS'
pub use rusqlite::limits::Limit as L;
RS
because "$FILE_SYSTEM"
kind_case limits-entry-allows-no-file-system "$FAIL" limits <<'RS'
pub fn f() { let _ = std::fs::read("x"); }
RS
because "$LINT_LIFTED"
kind_case limits-entry-allows-no-unsafe-code "$FAIL" limits <<'RS'
#[allow(unsafe_code)]
pub fn f() {}
RS
# A limits entry may name a limit, but not hand it to other files under a new name.
because "$RENAMED_CONNECTION_LIMIT"
kind_case limits-entry-renames-no-connection-limit "$FAIL" limits <<'RS'
use rusqlite::limits::Limit;
pub(crate) use self::Limit::SQLITE_LIMIT_ATTACHED as A;
RS
because "$RENAMED_CONNECTION_LIMIT"
kind_case limits-entry-renames-no-connection-limit-in-a-group "$FAIL" limits <<'RS'
use rusqlite::limits::Limit;
pub(crate) use Limit::{
    SQLITE_LIMIT_LENGTH,
    SQLITE_LIMIT_ATTACHED as Attached,
};
RS
because "$RENAMED_CONNECTION_LIMIT"
kind_case limits-entry-renames-not-the-c-function "$FAIL" limits <<'RS'
use rusqlite::ffi;
pub(crate) use ffi::sqlite3_limit as set;
RS
# `as _` names nothing, a cast is no import, and other renames are no limit.
kind_case limits-entry-with-limits-that-keep-their-names "$PASS" limits <<'RS'
use rusqlite::limits::Limit;
use rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED as _;
use std::io::Result as IoResult;
pub(crate) fn attached_number() -> i64 { Limit::SQLITE_LIMIT_ATTACHED as i64 }
pub(crate) fn check() -> IoResult<()> { Ok(()) }
RS
kind_case connection-limits-in-the-limits-entry "$PASS" limits <<'RS'
use rusqlite::Connection;
use rusqlite::limits::Limit;
const ATTACHED_LIMIT: i32 = 0;
pub fn apply(conn: &Connection) -> rusqlite::Result<()> {
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, ATTACHED_LIMIT)?;
    let limit = conn.limit(Limit::SQLITE_LIMIT_ATTACHED)?;
    assert_eq!(limit, ATTACHED_LIMIT);
    Ok(())
}
RS
# A limits entry lifts the rule for its own file only: a module next to it that the
# allow list does not name still fails.
because "n.rs:1: $CONNECTION_LIMIT"
dir=$(new_case limits-entry-lifts-the-rule-for-its-own-file-only)
printf 'pub mod m;\npub mod n;\n' >"$dir/lib.rs"
put "$dir/m.rs" <<'RS'
pub fn apply(c: &rusqlite::Connection) -> rusqlite::Result<()> { c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 0) }
RS
put "$dir/n.rs" <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = c.set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED, 10); }
RS
printf 'm.rs limits\n' >"$work/limits-entry-lifts-the-rule-for-its-own-file-only/allow.txt"
expect limits-entry-lifts-the-rule-for-its-own-file-only "$FAIL" "$dir" \
    "$work/limits-entry-lifts-the-rule-for-its-own-file-only/allow.txt"
# Methods of the gate named like those of a connection, on receivers whose type the
# text does not show.
kind_case own-methods-named-like-connection-limits "$PASS" gate <<'RS'
pub struct Identities { limit: usize }
impl Identities {
    pub(super) fn set_limit(&mut self, limit: usize) { self.limit = limit; }
    pub(super) fn limit(&self) -> usize { self.limit }
}
pub struct Limits { per_changing_dir: usize }
pub struct Deny { changing: Identities, limits: Limits }
impl Deny {
    pub fn grow(&mut self, dirs: usize) -> usize {
        let changing_limit = dirs * self.limits.per_changing_dir;
        self.changing.set_limit(changing_limit);
        Identities::set_limit(&mut self.changing, changing_limit);
        self.changing.limit()
    }
}
RS
lib_case identifiers-that-only-hold-a-connection-limit-name "$PASS" <<'RS'
pub const MAX_SQLITE_LIMIT_ATTACHED: i32 = 0;
pub const SQLITE_LIMITS: usize = 12;
pub fn sqlite3_limits() -> usize { SQLITE_LIMITS }
pub fn sqlite_limit_attached() -> i32 { MAX_SQLITE_LIMIT_ATTACHED }
RS
lib_case connection-limit-words-in-comments-and-strings "$PASS" <<'RS'
// conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 10) in a comment.
pub const NOTE: &str = "SQLITE_LIMIT_ATTACHED and sqlite3_limit in a string";
RS
lib_case connection-limit-in-test-code "$PASS" <<'RS'
#[cfg(test)]
mod tests {
    use rusqlite::limits::Limit;
    #[test]
    fn raises() { let c = rusqlite::Connection::open_in_memory().unwrap(); c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 1).unwrap(); }
}
RS
dir=$(new_case connection-limit-in-a-test-file)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod tests;
RS
put "$dir/tests.rs" <<'RS'
use rusqlite::limits::Limit;
#[test]
fn raises() { let c = rusqlite::Connection::open_in_memory().unwrap(); c.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 1).unwrap(); }
RS
expect connection-limit-in-a-test-file "$PASS" "$dir"
# One long path that leads to no limit: the rule must take time in proportion to the
# code, not try the path again from each of its segments.
dir=$(new_case long-path-that-leads-to-no-connection-limit)
perl -e 'print "pub const P: usize = ", "m::" x 50000, "SQLITE_LIMITS;\n"' >"$dir/lib.rs"
expect long-path-that-leads-to-no-connection-limit "$PASS" "$dir"

# The file creation mask: a gate entry may call it by its whole path, right before its
# arguments and outside macros; every other spelling still runs into the rule on the
# process module.
because "m.rs:1: $PROGRAM"
kind_case creation-mask-imported-by-name "$FAIL" gate <<'RS'
use rustix::process::umask;
pub fn f() { umask(rustix::fs::Mode::RWXO); }
RS
because "m.rs:2: $PROGRAM"
kind_case creation-mask-module-imported "$FAIL" gate <<'RS'
use rustix::process;
pub fn f() { process::umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-imported-in-a-group "$FAIL" gate <<'RS'
use rustix::process::{umask, getpid};
RS
because "m.rs:1: $PROGRAM"
kind_case creation-mask-renamed "$FAIL" gate <<'RS'
use rustix::process::umask as mask;
pub fn f() { mask(rustix::fs::Mode::RWXO); }
RS
because "m.rs:2: $PROGRAM"
kind_case creation-mask-through-a-short-path "$FAIL" gate <<'RS'
use rustix::*;
pub fn f() { process::umask(fs::Mode::RWXO); }
RS
because "m.rs:2: $PROGRAM"
kind_case creation-mask-through-a-renamed-crate "$FAIL" gate <<'RS'
use rustix as r;
pub fn f() { r::process::umask(r::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case other-process-function-by-its-whole-path "$FAIL" gate <<'RS'
pub fn f() { let _ = rustix::process::getpid(); }
RS
because "$PROGRAM"
kind_case creation-mask-of-a-longer-name "$FAIL" gate <<'RS'
pub fn f() { rustix::process::umask_all(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-taken-as-a-value "$FAIL" gate <<'RS'
pub fn f() { let set = rustix::process::umask; set(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-with-spaces "$FAIL" gate <<'RS'
pub fn f() { rustix :: process :: umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-spaced-from-its-arguments "$FAIL" gate <<'RS'
pub fn f() { rustix::process::umask (rustix::fs::Mode::RWXO); }
RS
because "m.rs:2: $PROGRAM"
kind_case creation-mask-across-lines "$FAIL" gate <<'RS'
pub fn f() {
    rustix::process::
        umask(rustix::fs::Mode::RWXO);
}
RS
while read -r name prefix; do
    because "$PROGRAM"
    kind_case "creation-mask-below-$name" "$FAIL" gate <<RS
pub fn f() { ${prefix//_/ }rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
done <<'PREFIXES'
the-root ::
the-crate crate::
the-module self::
the-crate-spaced-out crate::_
PREFIXES
because "$PROGRAM"
kind_case creation-mask-through-a-raw-identifier "$FAIL" gate <<'RS'
pub fn f() { rustix::r#process::umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-through-a-raw-crate-name "$FAIL" gate <<'RS'
pub fn f() { r#rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-right-after-a-word "$FAIL" gate <<'RS'
pub fn f() -> rustix::fs::Mode { return rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "m.rs:1: $PROGRAM"
kind_case creation-mask-in-a-macro-definition "$FAIL" gate <<'RS'
macro_rules! mask { () => { rustix::process::umask(rustix::fs::Mode::RWXO) } }
pub fn f() { mask!(); }
RS
because "m.rs:3: $PROGRAM"
kind_case creation-mask-in-a-macro-call "$FAIL" gate <<'RS'
macro_rules! call { ($e:expr) => { $e } }
pub fn f() { let _ = vec![0]; rustix::process::umask(rustix::fs::Mode::RWXO); }
pub fn g() { let _ = call!(rustix::process::umask(rustix::fs::Mode::RWXO)); }
RS
because "$MACRO_PATH"
kind_case creation-mask-from-a-macro-variable "$FAIL" gate <<'RS'
macro_rules! call { ($m:ident) => { rustix::$m::umask(rustix::fs::Mode::RWXO) } }
RS
# A macro of the form that the check does not take for one, its variable named like
# the crate.
because "$MACRO_PATH"
kind_case creation-mask-after-a-macro-variable-sign "$FAIL" gate <<'RS'
pub macro call($rustix:ident) { $rustix::process::umask(rustix::fs::Mode::RWXO) }
RS
because "$PROGRAM"
kind_case creation-mask-hides-nothing-in-its-arguments "$FAIL" gate <<'RS'
pub fn f() { rustix::process::umask(rustix::fs::Mode::from_raw_mode(std::process::id())); }
RS
because "$MACRO_EXPRESSION"
kind_case creation-mask-hides-nothing-before-it "$FAIL" gate <<'RS'
pub fn f() { ${rustix::process::umask(rustix::fs::Mode::RWXO)}; }
RS
because "$PROGRAM"
kind_case creation-mask-hides-nothing-after-it "$FAIL" gate <<'RS'
pub fn f() { rustix::process::umask(rustix::fs::Mode::RWXO); std::process::exit(0) }
RS
because "$PROGRAM"
lib_case creation-mask-without-an-entry "$FAIL" <<'RS'
pub fn f() { rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-in-the-database-entry "$FAIL" database <<'RS'
pub fn f() { rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "$PROGRAM"
kind_case creation-mask-in-the-limits-entry "$FAIL" limits <<'RS'
pub fn f() { rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
kind_case creation-mask-in-the-gate "$PASS" gate <<'RS'
#[cfg(unix)]
use rustix::fs::Mode;
/// Bits that the mask removes.
#[cfg(unix)]
const CREATION_MASK: Mode = Mode::RWXG.union(Mode::RWXO);
#[cfg(unix)]
pub fn restrict_umask() {
    rustix::process::umask(CREATION_MASK);
}
#[cfg(not(unix))]
pub fn restrict_umask() {}
pub fn g() -> Mode { let previous = rustix::process::umask(CREATION_MASK); previous }
pub fn h() { let _ = vec![0]; std::hint::black_box(rustix::process::umask(CREATION_MASK)); }
RS
# Many calls of the file creation mask among four times as many macro calls: each call
# is matched to the macros around it in one pass.
dir=$(new_case many-creation-mask-calls-among-macro-calls)
printf 'pub mod m;\n' >"$dir/lib.rs"
perl -e 'print "pub fn f() {\n", "    m!(); m!(); m!(); m!(); rustix::process::umask(M);\n" x 10000, "}\n"' >"$dir/m.rs"
printf 'm.rs gate\n' >"$work/many-creation-mask-calls-among-macro-calls/allow.txt"
expect many-creation-mask-calls-among-macro-calls "$PASS" "$dir" \
    "$work/many-creation-mask-calls-among-macro-calls/allow.txt"

# Characters outside ASCII in code. Rust takes the marks U+200E and U+200F, and
# U+0085, U+2028 and U+2029, for white space, and the middle dot U+00B7 into a name;
# each case below passed every other rule with one of them. A case with a kind is a
# module `m.rs` that the allow list names with that kind, one without it is `lib.rs`.
unicode_case() {
    local name=$1 wanted=$2 kind=${3:-} dir
    dir=$(new_case "$name")
    if [[ -z $kind ]]; then
        put_unicode "$dir/lib.rs"
        expect "$name" "$wanted" "$dir"
        return
    fi
    printf 'pub mod m;\n' >"$dir/lib.rs"
    put_unicode "$dir/m.rs"
    printf 'm.rs %s\n' "$kind" >"$work/$name/allow.txt"
    expect "$name" "$wanted" "$dir" "$work/$name/allow.txt"
}
because "lib.rs:1: $OUTSIDE_ASCII (U+200E)"
unicode_case program-behind-left-to-right-marks "$FAIL" <<'RS'
pub fn f() { let _ = std::<U+200E>process<U+200E>::Command::new("true").spawn(); }
RS
because "lib.rs:1: $OUTSIDE_ASCII (U+200F)"
unicode_case program-behind-right-to-left-marks "$FAIL" <<'RS'
pub fn f() { let _ = std::<U+200F>process<U+200F>::Command::new("true").spawn(); }
RS
because "lib.rs:1: $OUTSIDE_ASCII (U+0085)"
unicode_case program-behind-next-line-marks "$FAIL" <<'RS'
pub fn f() { let _ = std::<U+0085>process<U+0085>::Command::new("true"); }
RS
because "lib.rs:1: $OUTSIDE_ASCII (U+2029)"
unicode_case program-behind-paragraph-separators "$FAIL" <<'RS'
pub fn f() { let _ = std::<U+2029>process<U+2029>::Command::new("true"); }
RS
because "lib.rs:3: $OUTSIDE_ASCII (U+200E)"
unicode_case program-behind-a-mark-on-a-later-line "$FAIL" <<'RS'
pub fn f() {}
pub const S: &str = "<U+00E9>";
pub fn g() { let _ = std::<U+200E>process<U+200E>::Command::new("true"); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case macro-variable-path-behind-a-mark "$FAIL" <<'RS'
macro_rules! m { ($m:ident) => { std::<U+200E>$m<U+200E>::Command::new("true") } }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case macro-expression-behind-a-mark "$FAIL" <<'RS'
macro_rules! m { ($a:ident) => { $<U+200E>{concat(std, $a)} } }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case renamed-crate-behind-a-mark "$FAIL" gate <<'RS'
extern<U+200E>crate std as s;
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case assembly-behind-a-mark "$FAIL" <<'RS'
pub fn f() { unsafe { core::arch::asm<U+200E>!("nop") } }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case file-method-behind-a-mark "$FAIL" <<'RS'
pub fn f(c: &rusqlite::Connection) { let _ = c.<U+200E>backup(rusqlite::DatabaseName::Main, "x", None); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case file-function-behind-a-mark "$FAIL" <<'RS'
pub fn f() { let _ = Bindings::<U+200E>export_all_to("x"); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case database-opened-behind-a-mark "$FAIL" <<'RS'
pub fn f(p: &std::path::Path) { let _ = rusqlite::Connection<U+200E>::open(p); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case connection-alias-behind-a-mark "$FAIL" <<'RS'
type<U+200E>C = rusqlite::Connection;
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case database-item-renamed-behind-a-mark "$FAIL" <<'RS'
use rusqlite::Connection as<U+200E>C;
pub fn f(p: &std::path::Path) { let _ = C::open(p); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case connection-limit-renamed-behind-a-mark "$FAIL" limits <<'RS'
use rusqlite::limits::Limit::SQLITE_LIMIT_ATTACHED as<U+200E>A;
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case module-path-attribute-behind-a-mark "$FAIL" <<'RS'
#[path<U+200E>= "/etc/evil.rs"]
mod evil;
RS
because "$OUTSIDE_ASCII (U+200F)"
unicode_case module-path-attribute-after-a-mark "$FAIL" <<'RS'
#<U+200F>[path = "/etc/evil.rs"]
mod evil;
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case include-behind-a-mark "$FAIL" <<'RS'
pub const P: &str = include_str<U+200E>!("/etc/passwd");
RS
dir=$(new_case include-in-a-macro-definition-behind-a-mark)
put_unicode "$dir/lib.rs" <<'RS'
macro_rules<U+200E>! m { () => { include_str!("v1.sql") } }
RS
put "$dir/v1.sql" <<'SQL'
SELECT 1;
SQL
because "$OUTSIDE_ASCII (U+200E)"
expect include-in-a-macro-definition-behind-a-mark "$FAIL" "$dir"
because "$OUTSIDE_ASCII (U+200E)"
unicode_case lint-ban-in-a-macro-call-behind-a-mark "$FAIL" <<'RS'
m<U+200E>!(#[deny(unsafe_code)] fn f() {});
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case creation-mask-below-the-root-behind-a-mark "$FAIL" gate <<'RS'
pub fn f() { ::<U+200E>rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "$OUTSIDE_ASCII (U+200E)"
unicode_case creation-mask-in-a-macro-call-behind-a-mark "$FAIL" gate <<'RS'
pub fn f() { let _ = vec<U+200E>![rustix::process::umask(rustix::fs::Mode::RWXO)]; }
RS
because "$OUTSIDE_ASCII (U+00B7)"
unicode_case creation-mask-after-a-middle-dot "$FAIL" gate <<'RS'
pub fn f() { a<U+00B7>rustix::process::umask(rustix::fs::Mode::RWXO); }
RS
because "$OUTSIDE_ASCII (U+00E9)"
unicode_case name-with-a-letter-outside-ascii "$FAIL" <<'RS'
pub fn caf<U+00E9>() {}
RS
because "$OUTSIDE_ASCII (U+10400)"
unicode_case name-with-a-letter-outside-the-basic-plane "$FAIL" <<'RS'
pub fn caf<U+10400>() {}
RS
# A lifetime or a literal suffix with a letter outside ASCII is read whole, byte by
# byte, so the quote after it starts the same literal as for the compiler; the file
# fails on the letter, and the code after the literal must stay in sight.
because "lib.rs:2: $PROGRAM"
unicode_case program-after-a-lifetime-with-a-letter-outside-ascii "$FAIL" <<'RS'
pub fn f<'<U+00E9>>() { let _ = '"'; }
pub fn zz() { let _ = std::process::Command::new::<&str>; }
RS
because "lib.rs:2: $PROGRAM"
unicode_case program-after-a-lifetime-with-a-letter-of-three-bytes "$FAIL" <<'RS'
pub fn f<'<U+4E2D>>() { let _ = '"'; }
pub fn zz() { let _ = std::process::Command::new::<&str>; }
RS
because "lib.rs:3: $PROGRAM"
unicode_case program-after-a-suffix-with-a-letter-of-three-bytes-before-a-raw-string "$FAIL" <<'RS'
macro_rules! m { ($($t:tt)*) => {} }
m!("a"<U+4E2D>r"\" ");
pub fn zz() { let _ = std::process::Command::new::<&str>; }
RS
because "lib.rs:1: $OUTSIDE_ASCII (U+FEFF)"
unicode_case byte-order-mark "$FAIL" <<'RS'
<U+FEFF>pub fn f() {}
RS
# The five characters that the compiler takes for white space end a name, a suffix or
# a lifetime before a raw string. Read as part of one, they turn the raw string into
# one that ends elsewhere, and inside a test module they would hide the code after it.
because "lib.rs:5: $PROGRAM"
unicode_case program-after-a-test-module-with-a-mark-before-a-raw-string "$FAIL" <<'RS'
#[cfg(test)]
mod t {
    pub const A: [&str; 2] = [<U+200E>r"\", " } "];
}
pub fn zz() { let _ = std::process::Command::new::<&str>; }
pub const S: &str = "}";
RS
because "lib.rs:5: $PROGRAM"
unicode_case program-after-a-test-module-with-a-next-line-before-a-raw-string "$FAIL" <<'RS'
#[cfg(test)]
mod t {
    pub const A: [&str; 2] = [<U+0085>r"\", " } "];
}
pub fn zz() { let _ = std::process::Command::new::<&str>; }
pub const S: &str = "}";
RS
because "lib.rs:6: $PROGRAM"
unicode_case program-after-a-test-module-with-a-name-and-a-line-separator "$FAIL" <<'RS'
#[cfg(test)]
mod t {
    macro_rules! m { ($($t:tt)*) => {} }
    m!(x<U+2028>r"\" " } ");
}
pub fn zz() { let _ = std::process::Command::new::<&str>; }
pub const S: &str = "}";
RS
because "lib.rs:6: $PROGRAM"
unicode_case program-after-a-test-module-with-a-suffix-and-a-paragraph-separator "$FAIL" <<'RS'
#[cfg(test)]
mod t {
    macro_rules! m { ($($t:tt)*) => {} }
    m!("a"<U+2029>r"\" " } ");
}
pub fn zz() { let _ = std::process::Command::new::<&str>; }
pub const S: &str = "}";
RS
because "lib.rs:6: $PROGRAM"
unicode_case program-after-a-test-module-with-a-lifetime-and-a-mark "$FAIL" <<'RS'
#[cfg(test)]
mod t {
    macro_rules! m { ($($t:tt)*) => {} }
    m!('a<U+200F>r"\" " } ");
}
pub fn zz() { let _ = std::process::Command::new::<&str>; }
pub const S: &str = "}";
RS
unicode_case characters-outside-ascii-in-comments-and-literals "$PASS" <<'RS'
//! Inner doc comment <U+00E9> <U+200E>.
/// Doc comment <U+011F> std::process::Command <U+2028>.
pub const A: &str = "<U+00E9> <U+200E> std::process::Command";
pub const B: &str = r#"say "<U+011F>" and <U+2029> here"#;
pub const C: &[u8] = "<U+00B7>".as_bytes();
pub const D: char = '<U+00E7>';
pub const E: char = '<U+200E>';
pub const F: &std::ffi::CStr = c"<U+00E9>";
/** Block doc comment <U+00FC>. */
/* Block comment <U+00FC> /* nested <U+00F6> */ still a comment */
// Line comment <U+23CE>
#[doc = "attribute doc <U+00E9>"]
pub fn g() {}
RS
# A test module is found in the masked code, so the characters that could make the
# masking differ from the compiler fail inside it too.
because "lib.rs:4: $OUTSIDE_ASCII (U+00E9)"
unicode_case character-outside-ascii-in-a-test-module "$FAIL" <<'RS'
pub fn f() {}
#[cfg(test)]
mod tests {
    fn caf<U+00E9>() {}
}
RS
because "lib.rs:3: $OUTSIDE_ASCII (U+2028)"
unicode_case white-space-outside-ascii-in-a-test-module "$FAIL" <<'RS'
#[cfg(test)]
mod tests {
    fn f() {<U+2028>}
}
RS
unicode_case characters-outside-ascii-in-comments-and-literals-of-a-test-module "$PASS" <<'RS'
#[cfg(test)]
mod tests {
    // Line comment <U+00E9> <U+200E>
    /* Block comment <U+2028> */
    const A: &str = "<U+00E9> <U+0085>";
    const C: char = '<U+2029>';
}
RS
dir=$(new_case character-outside-ascii-in-a-tests-file)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod tests;
RS
put_unicode "$dir/tests.rs" <<'RS'
fn caf<U+00E9>() {}
RS
expect character-outside-ascii-in-a-tests-file "$PASS" "$dir"
# A large file with one character outside ASCII, in a comment at its end: the check
# must mask strings and comments in time in proportion to the file.
dir=$(new_case large-file-with-a-character-outside-ascii-in-a-comment)
perl -e 'print "pub fn f() {\n", "    let _ = 1;\n" x 20000, "}\n// \xC3\xA9\n"' >"$dir/lib.rs"
expect large-file-with-a-character-outside-ascii-in-a-comment "$PASS" "$dir"
# A large file of escaped quotes after a quote, which no quote closes before the `/`
# or the line break: the check must read such a literal once, not again from each
# quote in it.
dir=$(new_case large-file-of-character-literals-that-do-not-close)
perl -e 'print "\x27", "\\\x27" x 20000, "\n\x27", "\\\x27" x 20000, "/\n"' >"$dir/lib.rs"
expect large-file-of-character-literals-that-do-not-close "$PASS" "$dir"

# Strings, comments and the tokens around them, read as the compiler reads them: a
# string that the check closes too early or too late hides code from every rule.
because "lib.rs:3: $PROGRAM"
lib_case program-after-a-lifetime-before-a-quote "$FAIL" <<'RS'
#![forbid(unsafe_code)]
pub fn hide() -> &'static str { 'r: { break 'r"\" " } }
pub fn run() { let _ = std::process::Command::new(PROGRAM).spawn(); } // "
const PROGRAM: &str = "true";
RS
because "lib.rs:4: $PROGRAM"
lib_case program-after-a-raw-identifier-before-a-quote "$FAIL" <<'RS'
#![forbid(unsafe_code)]
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(r#r"\" ");
pub fn run() { let _ = std::process::Command::new(PROGRAM).spawn(); } // "
const PROGRAM: &str = "true";
RS
because "lib.rs:4: $PROGRAM"
lib_case program-after-a-string-suffix-before-a-quote "$FAIL" <<'RS'
#![forbid(unsafe_code)]
macro_rules! eat { ($($t:tt)*) => {}; }
eat!("a"r"\" ");
pub fn run() { let _ = std::process::Command::new(PROGRAM).spawn(); } // "
const PROGRAM: &str = "true";
RS
# The compiler skips a shebang line, a first line that starts with `#!` where no `[`
# follows, in every source file.
because "lib.rs:1: $SHEBANG"
lib_case shebang-line-with-a-quote "$FAIL" <<'RS'
#! "
#![forbid(unsafe_code)]
pub fn run() { let _ = std::process::Command::new(PROGRAM).spawn(); } // "
const PROGRAM: &str = "true";
RS
because "lib.rs:1: $SHEBANG"
lib_case shebang-line-with-a-block-comment "$FAIL" <<'RS'
#! /*
#![forbid(unsafe_code)]
pub fn run() { let _ = std::process::Command::new("true").spawn(); }
// */
RS
because "lib.rs:1: $SHEBANG"
lib_case shebang-line-of-a-program "$FAIL" <<'RS'
#!/usr/bin/env rust-script
pub fn f() {}
RS
dir=$(new_case shebang-line-in-a-module)
put "$dir/lib.rs" <<'RS'
#![forbid(unsafe_code)]
mod m;
RS
put "$dir/m.rs" <<'RS'
#! "
pub fn run() {} // "
RS
because "m.rs:1: $SHEBANG"
expect shebang-line-in-a-module "$FAIL" "$dir"
because "lib.rs:1: $SHEBANG"
lib_case shebang-line-like-an-attribute-after-a-comment "$FAIL" <<'RS'
#! /* note */ [forbid(unsafe_code)]
pub fn f() {}
RS
lib_case inner-attributes-at-the-start-of-a-file "$PASS" <<'RS'
#!
  [forbid(unsafe_code)]
#! [doc = "#! \" /*"]
pub fn f() {}
RS
# Many small cases, modules of one crate checked in one run. Each module ends with a
# line that runs a program, which the check must report, and holds the words of that
# call elsewhere only inside strings and comments, which the check must not read. In
# a module whose string or comment does not close, which the compiler rejects, the
# last line is part of it.
token_dir=$(new_case token-reading)
token_cases=()
readonly LAST_LINE_CALL='pub fn run() { let _ = std::process::Command::new("true").spawn(); }'

# Writes a module from standard input, `<U+XXXX>` turned into that character, and the
# call after it; the check must report the call and nothing else.
token_case() {
    put_unicode "$token_dir/$1.rs"
    printf '%s\n' "$LAST_LINE_CALL" >>"$token_dir/$1.rs"
    token_cases+=("$1:$(wc -l <"$token_dir/$1.rs")")
}

# The same for a module whose last string or comment does not close: the check must
# report nothing.
unclosed_token_case() {
    put_unicode "$token_dir/$1.rs"
    printf '%s\n' "$LAST_LINE_CALL" >>"$token_dir/$1.rs"
    token_cases+=("$1:")
}

# Runs the check on all token cases at once and compares what it reports for each
# module with what it must report.
expect_token_cases() {
    local status=0 entry name line found wanted
    timeout "$TIME_LIMIT" "$CHECK" "$token_dir" >/dev/null 2>"$work/token-reading.err" || status=$?
    if ((status != FAIL)); then
        echo "FAIL token-reading: exit $status, expected $FAIL" >&2
        failures=$((failures + 1))
    fi
    for entry in "${token_cases[@]}"; do
        name=${entry%%:*} line=${entry#*:}
        found=$(grep -F -- "/$name.rs:" "$work/token-reading.err" || true)
        wanted=${line:+"error: $token_dir/$name.rs:$line: $PROGRAM: $LAST_LINE_CALL"}
        if [[ $found == "$wanted" ]]; then
            echo "ok   token-$name"
        else
            echo "FAIL token-$name: expected \"$wanted\"" >&2
            printf '%s\n' "$found" | sed 's/^/    /' >&2
            failures=$((failures + 1))
        fi
    done
}

# A prefix of a raw, byte or C string starts one only where a token starts.
token_case lifetime-before-a-quote <<'RS'
pub fn hide() -> &'static str { 'r: { break 'r"\" std::process::Command " } }
RS
token_case lifetime-like-a-byte-string-prefix <<'RS'
pub fn hide() -> &'static str { 'br: { break 'br"\" std::process::Command " } }
RS
token_case raw-lifetime-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!('r#r"\" std::process::Command ");
RS
token_case raw-identifier-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(r#r"\" std::process::Command ");
RS
token_case raw-identifier-like-a-byte-string-prefix <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(r#br"\" std::process::Command ");
RS
token_case string-suffix-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!("a"r"\" std::process::Command ");
RS
token_case character-suffix-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!('a'r"\" std::process::Command ");
RS
token_case raw-string-suffix-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(r#"a"#r"\" std::process::Command ");
RS
token_case byte-string-suffix-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(b"a"br"\" std::process::Command ");
RS
token_case number-suffix-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(1r"\" std::process::Command ");
RS
token_case hexadecimal-number-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(0x1fr"\" std::process::Command ");
RS
token_case exponent-before-a-quote <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(1e3r"\" std::process::Command ");
RS
# A raw string ends at a quote followed by as many `#` as it opened with.
token_case raw-string-with-fewer-hashes-inside <<'RS'
pub const A: &str = r##"a "# std::process::Command"##;
RS
token_case raw-byte-string-of-a-quote <<'RS'
pub const B: &[u8] = br#"""#;
pub const S: &str = "std::process::Command";
RS
token_case raw-c-string <<'RS'
pub const C: &core::ffi::CStr = cr#"x" std::process::Command"#;
RS
token_case raw-identifier-and-raw-string <<'RS'
pub fn f(r#r: u8) -> (u8, &'static str) { (r#r, r#"std::process::Command"#) }
RS
token_case raw-identifier-of-a-keyword <<'RS'
pub fn r#type() -> &'static str { "std::process::Command" }
RS
# Escapes in strings.
token_case escaped-quote-and-backslash <<'RS'
pub const S: (&str, &str) = ("\" std::process::Command", "\\");
pub const T: &str = "std::process::Command";
RS
token_case byte-string-with-an-escaped-quote <<'RS'
pub const B: &[u8] = b"\" std::process::Command";
RS
token_case c-string-with-an-escaped-quote <<'RS'
pub const C: &core::ffi::CStr = c"\" std::process::Command";
RS
token_case escaped-line-break <<'RS'
pub const S: &str = "a\
 std::process::Command";
RS
token_case comment-markers-in-strings <<'RS'
pub const S: (&str, &str) = ("// std::process::Command", "/* std::process::Command");
RS
token_case line-comment-marker-in-a-string-across-lines <<'RS'
pub const S: &str = "a
// std::process::Command";
RS
token_case apostrophe-in-a-string <<'RS'
pub const S: &str = "it's std::process::Command";
pub const C: char = 'x';
RS
token_case format-braces <<'RS'
pub fn f() -> String { format!("{{}} std::process::Command {}", 1) }
RS
# Character literals and lifetimes.
token_case character-of-a-quote <<'RS'
pub const C: char = '"';
pub const S: &str = "std::process::Command";
RS
token_case byte-character-of-a-quote <<'RS'
pub const B: u8 = b'"';
pub const S: &str = "std::process::Command";
RS
token_case character-of-an-escaped-apostrophe <<'RS'
pub const C: char = '\'';
pub const S: &str = "std::process::Command";
RS
token_case byte-character-of-an-escaped-apostrophe <<'RS'
pub const B: u8 = b'\'';
pub const S: &str = "std::process::Command";
RS
token_case character-of-a-backslash <<'RS'
pub const C: char = '\\';
pub const S: &str = "std::process::Command";
RS
token_case character-of-a-backslash-before-a-quote <<'RS'
pub const C: (char, char, &str) = ('\\','"', " std::process::Command");
RS
token_case character-of-an-escaped-apostrophe-before-a-quote <<'RS'
pub const C: (char, char, &str) = ('\'', '"', " std::process::Command");
RS
token_case character-of-a-letter-before-a-quote <<'RS'
pub const C: (char, char, &str) = ('a', '"', " std::process::Command");
RS
token_case character-of-a-unicode-escape <<'RS'
pub const C: char = '\u{22}';
pub const S: &str = "std::process::Command";
RS
# An escape has no length limit: `_` may repeat at will inside its braces.
token_case character-of-a-long-unicode-escape-before-a-quote <<'RS'
pub const C: (char, char, char, &str) = ('\u{1_0_F_F_F_F}', '\u{4________________________________1}', '"', " std::process::Command");
RS
token_case character-outside-ascii <<'RS'
pub const C: char = '<U+00E9>';
pub const S: &str = "<U+00E9>\" std::process::Command";
RS
token_case slash-and-star-characters <<'RS'
pub const C: (char, char) = ('/', '*');
pub const S: &str = "std::process::Command";
RS
token_case character-of-a-slash-before-an-apostrophe <<'RS'
pub const C: (char, &str) = ('/', "' std::process::Command");
RS
token_case lifetime-and-character-apart <<'RS'
pub fn f<'a>(x: &'a str) -> (char, &'a str) { ('a', x) }
pub const S: &str = "std::process::Command";
RS
token_case static-lifetime <<'RS'
pub const S: &'static str = "std::process::Command";
RS
token_case label <<'RS'
pub fn f() { 'outer: loop { break 'outer; } }
// ' std::process::Command
RS
# Comments.
token_case nested-block-comment <<'RS'
/* /* */ " std::process::Command */
RS
token_case block-comment-with-slashes-and-stars <<'RS'
/**/ pub const A: u8 = 1; /*/ std::process::Command **/
RS
token_case quote-in-a-line-comment <<'RS'
// " std::process::Command
RS
token_case quotes-in-doc-comments <<'RS'
/// " std::process::Command
//// " std::process::Command
/** " std::process::Command */
pub fn g() {}
RS
token_case attribute-with-a-quote <<'RS'
#[doc = "\" /* std::process::Command"]
pub fn g() {}
RS
token_case inner-attribute-with-a-quote <<'RS'
#![doc = "\" std::process::Command"]
RS
# White space and control characters.
token_case carriage-returns <<'RS'
pub const S: &str = "std::process::Command";<U+000D>
// "<U+000D>
RS
token_case nul-in-a-string-and-a-comment <<'RS'
pub const S: &str = "<U+0000> std::process::Command";
// <U+0000> "
RS
token_case vertical-tab-and-form-feed <<'RS'
pub fn f()<U+000B>{<U+000C>}
pub const S: &str = "std::process::Command";
RS
# Prefixes that the compiler reserves and rejects: the check reads a name and a string.
token_case reserved-prefixes <<'RS'
macro_rules! eat { ($($t:tt)*) => {}; }
eat!(k#foo "std::process::Command");
eat!(f"std::process::Command");
RS
unclosed_token_case unclosed-string <<'RS'
pub const S: &str = "
RS
unclosed_token_case unclosed-raw-string <<'RS'
pub const S: &str = r#"a"
RS
unclosed_token_case unclosed-nested-block-comment <<'RS'
/* /* */
RS
expect_token_cases

# Imports and paths that a macro builds from its variables: the call site names the
# module without `::` next to it (`m!(process)`), so only the macro shows the import.
because "lib.rs:1: $MACRO_IMPORT"
lib_case macro-variable-in-a-use-group "$FAIL" <<'RS'
macro_rules! m { ($b:ident) => { use std::{$b as p}; } }
m!(process);
pub fn f() { let _ = p::Command::new("true").spawn(); }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-after-a-comma-in-a-use-group "$FAIL" <<'RS'
macro_rules! m { ($b:ident) => { use std::{io, $b as p}; } }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-after-a-nested-use-group "$FAIL" <<'RS'
macro_rules! m { ($b:ident) => { use std::{io::{self, Read}, $b as p}; } }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-as-a-whole-use-path "$FAIL" <<'RS'
macro_rules! m { ($b:path) => { use $b as p; } }
RS
because "$MACRO_IMPORT"
lib_case macro-repetition-in-a-use-group "$FAIL" <<'RS'
macro_rules! m { ($($b:ident),*) => { use std::{$($b),*}; } }
RS
because "lib.rs:2: $MACRO_IMPORT"
lib_case macro-variable-in-a-use-item-across-lines "$FAIL" <<'RS'
macro_rules! m { ($b:ident) => {
    use std::{
        io,
        $b as p,
    };
} }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-in-a-use-item-of-a-declarative-macro "$FAIL" <<'RS'
pub macro m($b:ident) { use std::{$b as p}; }
RS
# The keyword `use` itself may come from a macro variable; the group of paths shows.
because "$MACRO_IMPORT"
lib_case macro-variable-in-a-use-group-of-a-keyword-from-a-macro-variable "$FAIL" <<'RS'
macro_rules! m { ($b:ident $u:tt) => { $u std::{$b as p}; } }
m!(process use);
RS
because "$MACRO_IMPORT"
lib_case macro-variable-in-a-use-group-of-the-crate "$FAIL" <<'RS'
macro_rules! m { ($name:ident) => { use crate::{$name}; } }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-in-a-use-group-of-the-root "$FAIL" <<'RS'
macro_rules! m { ($b:path) => { use{$b as p}; } }
RS
because "$MACRO_IMPORT"
lib_case macro-variable-in-a-use-group-after-white-space "$FAIL" <<'RS'
macro_rules! m { ($b:ident $u:tt) => { $u std:: {$b as p}; } }
RS
because "$MACRO_PATH"
lib_case path-joined-by-a-macro-repetition "$FAIL" <<'RS'
macro_rules! m { ($($a:ident)*) => { $($a)::*::Command::new("true").spawn() } }
pub fn f() { let _ = m!(std process); }
RS
because "$MACRO_PATH"
lib_case path-joined-by-a-macro-repetition-of-one-or-more "$FAIL" <<'RS'
macro_rules! m { ($($a:ident)*) => { $($a) :: +::Command::new("true") } }
RS
because "$MACRO_PATH"
lib_case path-joined-by-a-macro-repetition-in-a-pattern "$FAIL" <<'RS'
macro_rules! m { ($($part:ident)::*) => {} }
RS
# The token `use` before a macro variable in the pattern of a macro imports nothing,
# but fails as an import too.
because "lib.rs:1: $MACRO_IMPORT"
lib_case use-token-before-a-macro-variable-in-a-pattern "$FAIL" <<'RS'
macro_rules! m { (use $x:ident) => { pub fn $x() {} }; }
m!(use f);
RS
lib_case macro-variables-outside-use-items "$PASS" <<'RS'
use std::io::{self, Read};
macro_rules! make {
    ($name:ident, $t:ty, $e:expr) => {
        pub fn $name(x: $t) -> $t { let _ = $e; x }
    };
}
macro_rules! list { ($($x:expr),* $(,)?) => { vec![$($x),*] } }
macro_rules! imports { () => { use std::{fmt, io::Write}; }; ($x:expr) => { $x } }
macro_rules! raw { ($x:expr) => { r#use($x) } }
pub fn r#use(x: u8) -> u8 { x }
pub fn f(r: &mut dyn Read) -> io::Result<usize> { r.read(&mut [0; 1]) }
RS
# `use<...>` bounds what an `impl Trait` type captures; it imports nothing.
lib_case macro-variables-after-a-use-bound "$PASS" <<'RS'
macro_rules! items {
    ($t:ty, $field:ident) => {
        pub fn items(&self) -> impl Iterator<Item = &$t> + use <'_> { self.$field.iter() }
    };
}
RS
because "lib.rs:2: $MACRO_IMPORT"
lib_case macro-variable-in-a-use-item-after-a-use-bound "$FAIL" <<'RS'
macro_rules! m { ($b:ident) => {
    pub fn f() -> impl Sized + use<> { use std::{$b as p}; }
} }
RS
# Many groups of paths without a `;`: the rule on imports takes time in proportion to
# the code, not to the code after each group.
dir=$(new_case many-path-groups-without-a-semicolon)
perl -e 'print "pub fn f() { m!(", "::{} " x 60000, "); }\n"' >"$dir/lib.rs"
expect many-path-groups-without-a-semicolon "$PASS" "$dir"

# Code for particular targets: clippy reads only what Linux builds, so outside the gate
# and test code every condition that holds for some targets only fails, wherever it
# stands.
because "lib.rs:1: $TARGET_CODE"
lib_case target-os-condition "$FAIL" <<'RS'
#[cfg(target_os = "macos")]
pub fn f() {}
RS
because "lib.rs:3: $TARGET_CODE"
lib_case target-condition-split-over-lines "$FAIL" <<'RS'
pub fn f() {}
#[cfg(
    target_os = "macos"
)]
pub fn g() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case unix-condition "$FAIL" <<'RS'
#[cfg(unix)]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case windows-condition-of-cfg-attr "$FAIL" <<'RS'
#[cfg_attr(windows, derive(Debug))]
pub struct S;
RS
because "lib.rs:1: $TARGET_CODE"
lib_case target-family-condition "$FAIL" <<'RS'
#[cfg(target_family = "wasm")]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case target-condition-in-any "$FAIL" <<'RS'
#[cfg(any(unix))]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case target-condition-in-not "$FAIL" <<'RS'
#[cfg(not(windows))]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case target-condition-in-all-with-a-feature "$FAIL" <<'RS'
#[cfg(all(feature = "ts", unix))]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case target-condition-in-the-cfg-macro "$FAIL" <<'RS'
pub fn f() -> bool { cfg!(unix) }
RS
because "lib.rs:2: $TARGET_CODE"
lib_case target-condition-in-a-macro-call "$FAIL" <<'RS'
macro_rules! item { ($($t:tt)*) => { $($t)* }; }
item! { #[cfg(target_os = "linux")] pub fn f() {} }
RS
# The condition is only an argument of the macro call; `cfg` stands in the macro.
because "lib.rs:2: $TARGET_CODE"
lib_case target-condition-passed-as-a-macro-argument "$FAIL" <<'RS'
macro_rules! on { ($c:meta) => { #[cfg($c)] pub fn f() {} }; }
on!(unix);
RS
because "lib.rs:2: $TARGET_CODE"
lib_case target-os-condition-passed-as-a-macro-argument "$FAIL" <<'RS'
macro_rules! on { ($c:meta) => { #[cfg($c)] pub fn f() {} }; }
on!(target_os = "macos");
RS
for condition in 'target_arch = "x86"' 'target_env = "msvc"' 'target_vendor = "apple"' \
    'target_abi = "eabi"' 'target_pointer_width = "32"' 'target_endian = "big"' \
    'target_has_atomic = "64"' 'target_has_atomic_primitive_alignment = "128"'; do
    name=${condition%% *}
    because "lib.rs:1: $TARGET_CODE"
    lib_case "${name//_/-}-condition" "$FAIL" <<<"#[cfg($condition)]
pub fn f() {}"
done
because "lib.rs:1: $TARGET_CODE"
lib_case test-function-on-one-target "$FAIL" <<'RS'
#[cfg(all(test, unix))]
fn helper() {}
RS
dir=$(new_case module-declared-for-tests-or-one-target)
put "$dir/lib.rs" <<'RS'
pub mod scan;
RS
put "$dir/scan/mod.rs" <<'RS'
pub fn f() {}
#[cfg(any(test, unix))]
pub(crate) mod tests;
RS
put "$dir/scan/tests.rs" <<'RS'
pub fn g() {}
RS
because "scan/mod.rs:2: $TARGET_CODE"
expect module-declared-for-tests-or-one-target "$FAIL" "$dir"
because "m.rs:1: $TARGET_CODE"
kind_case target-condition-in-a-database-entry "$FAIL" database <<'RS'
#[cfg(windows)]
pub fn f() {}
RS
because "m.rs:1: $TARGET_CODE"
kind_case target-condition-in-a-limits-entry "$FAIL" limits <<'RS'
#[cfg(windows)]
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
lib_case further-ban-of-unsafe-code-for-one-target "$FAIL" <<'RS'
#![cfg_attr(windows, forbid(unsafe_code))]
pub fn f() {}
RS
dir=$(new_case root-bans-in-a-module-file)
printf 'pub mod m;\n' >"$dir/lib.rs"
printf '%s\n' "$ROOT_BANS" >"$dir/m.rs"
because "m.rs:1: $TARGET_CODE"
expect root-bans-in-a-module-file "$FAIL" "$dir"
kind_case target-conditions-in-the-gate "$PASS" gate <<'RS'
#[cfg(target_os = "macos")]
pub fn f() -> bool { cfg!(windows) }
#[cfg_attr(unix, derive(Debug))]
pub struct S;
#[cfg(any(target_family = "unix", target_os = "wasi"))]
pub fn g() {}
RS
lib_case target-conditions-in-an-inline-test-module "$PASS" <<'RS'
pub fn f() {}
#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn on_unix() { assert!(cfg!(target_os = "linux") || !cfg!(windows)); }
}
RS
dir=$(new_case target-conditions-in-a-tests-file)
put "$dir/lib.rs" <<'RS'
#[cfg(test)]
mod tests;
RS
put "$dir/tests.rs" <<'RS'
#![cfg(unix)]
#[cfg(target_os = "linux")]
fn on_linux() {}
RS
expect target-conditions-in-a-tests-file "$PASS" "$dir"
dir=$(new_case module-declared-for-tests-on-one-target)
put "$dir/lib.rs" <<'RS'
pub mod scan;
RS
put "$dir/scan/mod.rs" <<'RS'
pub fn f() {}
#[cfg(all(test, unix))]
pub(crate) mod tests;
RS
put "$dir/scan/tests.rs" <<'RS'
#[cfg(target_os = "linux")]
fn on_linux() {}
RS
expect module-declared-for-tests-on-one-target "$PASS" "$dir"
dir=$(new_case target-conditions-in-an-integration-test)
put "$dir/lib.rs" <<'RS'
pub fn f() {}
RS
put "$dir/../tests/memory.rs" <<'RS'
#![cfg(unix)]
#[cfg(target_os = "linux")]
fn on_linux() {}
RS
expect target-conditions-in-an-integration-test "$PASS" "$dir"
# A name that only holds a condition name, at its start or at its end, or that spells
# it in another case, is no condition.
lib_case target-conditions-in-comments-strings-and-names "$PASS" <<'RS'
//! Runs on every target; no `#[cfg(unix)]` here.
// cfg(unix), cfg!(windows) and #[cfg(target_os = "macos")] in a line comment.
/* #[cfg_attr(windows, derive(Debug))] in a /* nested */ block comment */
pub const A: &str = "cfg(unix) and target_os";
pub const B: &str = r#"#[cfg(windows)] with "quotes""#;
pub const C: &[u8] = b"target_family";
pub fn names(unix_time: u64, windows_open: bool) -> (u64, bool) { (unix_time, windows_open) }
pub struct Windows;
pub struct Host { pub my_unix: u64, pub kind: Windows }
RS

# The crate root must ban unsafe code with both of its attributes, in code at the
# level of the file; these cases are checked with their crate root as written.
as_written
lib_case root-bans-in-place "$PASS" <<'RS'
//! The core crate.
#![cfg_attr(target_os = "linux", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
pub fn f() {}
RS
as_written
lib_case root-bans-over-lines-with-comments-and-further-lints "$PASS" <<'RS'
#![cfg_attr(
    target_os = "linux", // where the tests run
    forbid(unsafe_code, clippy::undocumented_unsafe_blocks),
)]
#![cfg_attr(not(target_os = /* elsewhere */ "linux"), deny(unsafe_code))]
pub fn f() {}
RS
because "lib.rs:0: $ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-missing "$FAIL" <<'RS'
pub fn f() {}
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-in-comments "$FAIL" <<'RS'
// #![cfg_attr(target_os = "linux", forbid(unsafe_code))]
/* #![cfg_attr(not(target_os = "linux"), deny(unsafe_code))] */
pub fn f() {}
RS
because "$ROOT_BAN: $ROOT_DENY"
as_written
lib_case root-bans-in-strings "$FAIL" <<'RS'
pub const A: &str = "#![cfg_attr(target_os = \"linux\", forbid(unsafe_code))]";
pub const B: &str = r#"#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]"#;
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-ban-turned-into-allow "$FAIL" <<'RS'
#![cfg_attr(target_os = "linux", allow(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
RS
because "lib.rs:0: $ROOT_BAN: $ROOT_DENY"
as_written
lib_case root-ban-for-other-targets-turned-into-allow "$FAIL" <<'RS'
#![cfg_attr(target_os = "linux", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), allow(unsafe_code))]
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-ban-under-another-condition "$FAIL" <<'RS'
#![cfg_attr(target_os = "macos", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-ban-with-white-space-in-its-string "$FAIL" <<'RS'
#![cfg_attr(target_os = "lin ux", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-with-their-levels-swapped "$FAIL" <<'RS'
#![cfg_attr(target_os = "linux", deny(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), forbid(unsafe_code))]
RS
because "$ROOT_BAN: $ROOT_DENY"
as_written
lib_case root-ban-for-linux-only "$FAIL" <<<"$ROOT_FORBID"
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-ban-for-other-targets-only "$FAIL" <<<"$ROOT_DENY"
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-ban-for-every-target-in-another-way "$FAIL" <<'RS'
#![forbid(unsafe_code)]
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-inside-a-macro-call "$FAIL" <<'RS'
macro_rules! bans { ($($t:tt)*) => { $($t)* }; }
bans! {
    #![cfg_attr(target_os = "linux", forbid(unsafe_code))]
    #![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
}
RS
because "lib.rs:0: $ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-inside-a-macro-call-with-parentheses "$FAIL" <<'RS'
macro_rules! bans { ($($t:tt)*) => { $($t)* }; }
bans!(
    #![cfg_attr(target_os = "linux", forbid(unsafe_code))]
    #![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
);
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-inside-a-macro-call-with-brackets "$FAIL" <<'RS'
macro_rules! bans { ($($t:tt)*) => { $($t)* }; }
bans![
    #![cfg_attr(target_os = "linux", forbid(unsafe_code))]
    #![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
];
RS
because "$ROOT_BAN: $ROOT_FORBID"
as_written
lib_case root-bans-inside-an-inline-module "$FAIL" <<'RS'
pub mod inner {
    #![cfg_attr(target_os = "linux", forbid(unsafe_code))]
    #![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]
}
RS
dir=$(new_case root-bans-in-a-module-file-only)
printf 'pub mod m;\n' >"$dir/lib.rs"
printf '%s\n' "$ROOT_BANS" >"$dir/m.rs"
because "lib.rs:0: $ROOT_BAN"
as_written
expect root-bans-in-a-module-file-only "$FAIL" "$dir"
dir=$(new_case crate-root-missing)
printf 'pub fn f() {}\n' >"$dir/m.rs"
because "lib.rs:0: $ROOT_BAN"
as_written
expect crate-root-missing "$FAIL" "$dir"

# Each program that Cargo finds in the source directory is a crate root of its own,
# which the bans of `lib.rs` do not reach; it must hold the two bans too.
program_root_case() {
    local name=$1 wanted=$2 root=$3 dir
    dir=$(new_case "$name")
    printf '%s\n' "$ROOT_BANS" >"$dir/lib.rs"
    put "$dir/$root"
    as_written
    expect "$name" "$wanted" "$dir"
}
because "main.rs:0: $ROOT_BAN: $ROOT_FORBID"
program_root_case program-root-without-bans "$FAIL" main.rs <<'RS'
fn main() {}
RS
not_reported program-root-without-bans lib.rs
program_root_case program-root-with-bans "$PASS" main.rs <<RS
$ROOT_BANS
fn main() {}
RS
because "bin/tool.rs:0: $ROOT_BAN: $ROOT_DENY"
program_root_case program-in-the-bin-directory-without-bans "$FAIL" bin/tool.rs <<'RS'
fn main() {}
RS
because "bin/tool/main.rs:0: $ROOT_BAN: $ROOT_FORBID"
program_root_case program-in-a-directory-of-the-bin-directory-without-bans "$FAIL" bin/tool/main.rs <<'RS'
fn main() {}
RS
because "main.rs:0: $ROOT_BAN: $ROOT_DENY"
program_root_case program-root-with-the-linux-ban-only "$FAIL" main.rs <<<"$ROOT_FORBID
fn main() {}"
because "main.rs:0: $ROOT_BAN: $ROOT_FORBID"
program_root_case program-root-with-the-ban-for-other-targets-only "$FAIL" main.rs <<<"$ROOT_DENY
fn main() {}"
because "bin/tool.rs:0: $ROOT_BAN"
program_root_case program-root-that-calls-the-system-through-unsafe-code "$FAIL" bin/tool.rs <<'RS'
fn main() {
    let mut db = std::ptr::null_mut();
    let _ = unsafe { rusqlite::ffi::sqlite3_open(c"/etc/x".as_ptr(), &mut db) };
}
RS
because "main.rs:3: $TARGET_CODE"
program_root_case target-condition-next-to-the-bans-of-a-program-root "$FAIL" main.rs <<RS
$ROOT_BANS
#[cfg(unix)]
fn main() {}
RS
dir=$(new_case module-file-named-main-below-the-source-directory)
put "$dir/lib.rs" <<'RS'
pub mod sub;
RS
put "$dir/sub/mod.rs" <<'RS'
pub mod main;
RS
put "$dir/sub/main.rs" <<'RS'
pub fn f() {}
RS
expect module-file-named-main-below-the-source-directory "$PASS" "$dir"
# Modules of a program in a directory of its own are no crate roots, not even one
# named `main.rs` further down.
dir=$(new_case modules-of-a-program-in-the-bin-directory)
put "$dir/bin/tool/main.rs" <<'RS'
mod helper;
mod sub;
fn main() { helper::h(); }
RS
put "$dir/bin/tool/helper.rs" <<'RS'
pub fn h() {}
RS
put "$dir/bin/tool/sub/mod.rs" <<'RS'
pub mod main;
RS
put "$dir/bin/tool/sub/main.rs" <<'RS'
pub fn f() {}
RS
expect modules-of-a-program-in-the-bin-directory "$PASS" "$dir"
because "main.rs:0: $ROOT_BAN: $ROOT_FORBID"
program_root_case program-root-bans-inside-a-macro-call "$FAIL" main.rs <<RS
macro_rules! bans { (\$(\$t:tt)*) => { \$(\$t)* }; }
bans! {
$ROOT_BANS
}
fn main() {}
RS

# Conditions of tools, which hold on every target, are not named by the rule on code
# for particular targets.
lib_case tool-conditions-are-not-target-conditions "$PASS" <<'RS'
#[cfg(not(clippy))]
pub fn f() {}
#[cfg(clippy)]
pub fn g() {}
RS
# Names of other things that read like a condition for particular targets fail outside
# the gate and test code, and pass there.
because "lib.rs:1: $TARGET_CODE"
lib_case slice-method-named-like-a-target "$FAIL" <<'RS'
pub fn pairs(v: &[u8]) -> usize { v.windows(2).count() }
RS
because "lib.rs:1: $TARGET_CODE"
lib_case variable-named-like-a-target "$FAIL" <<'RS'
pub fn f() -> u8 { let unix = 1; unix }
RS
because "lib.rs:1: $TARGET_CODE"
lib_case function-named-like-a-target "$FAIL" <<'RS'
pub fn windows() {}
RS
dir=$(new_case module-named-like-a-target)
put "$dir/lib.rs" <<'RS'
pub mod unix;
RS
put "$dir/unix.rs" <<'RS'
pub fn f() {}
RS
because "lib.rs:1: $TARGET_CODE"
expect module-named-like-a-target "$FAIL" "$dir"
because "lib.rs:1: $TARGET_CODE"
lib_case path-of-a-module-for-one-target "$FAIL" <<'RS'
use std::os::unix::ffi::OsStrExt;
RS
kind_case names-like-targets-in-the-gate "$PASS" gate <<'RS'
use std::os::unix::ffi::OsStrExt;
pub mod unix {}
pub fn windows(v: &[u8]) -> usize { let unix = v.windows(2).count(); unix }
RS
lib_case names-like-targets-in-a-test-module "$PASS" <<'RS'
#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStrExt;
    mod unix {}
    fn windows(v: &[u8]) -> usize { let unix = v.windows(2).count(); unix }
}
RS

# Usage errors.
dir=$(new_case usage)
expect too-many-arguments "$USAGE_ERROR" "$dir" "$script_dir/fs-gate-allow.txt" extra
expect missing-source-directory "$USAGE_ERROR" "$work/missing"
expect missing-allow-list "$USAGE_ERROR" "$dir" "$work/missing.txt"
put "$work/bad-kind.txt" <<'TXT'
db.rs everything
TXT
expect unknown-allow-kind "$USAGE_ERROR" "$dir" "$work/bad-kind.txt"
put "$work/repeated-path.txt" <<'TXT'
db.rs database
db.rs database
TXT
because '`db.rs` has an entry already'
expect allow-list-path-repeated "$USAGE_ERROR" "$dir" "$work/repeated-path.txt"
put "$work/repeated-path-of-two-kinds.txt" <<'TXT'
sub/ gate
sub/ limits
TXT
because '`sub/` has an entry already'
expect allow-list-path-repeated-with-another-kind "$USAGE_ERROR" "$dir" "$work/repeated-path-of-two-kinds.txt"

if ((failures > 0)); then
    echo "$failures case(s) failed" >&2
    exit 1
fi
echo "all cases behave as expected"
