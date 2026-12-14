#!/usr/bin/env bash
# Checks with clippy where the bans of clippy.toml are lifted.
#
# The bans of clippy.toml (`disallowed-methods`, `disallowed-types` and
# `disallowed-macros`) are the clippy lints `clippy::disallowed_methods`,
# `clippy::disallowed_types` and `clippy::disallowed_macros`. Where one stands at
# `deny`, an attribute or a lower level in a manifest can lift it. This check lets a
# banned item be used only in the files that `tools/lints/clippy-allow.txt` lists for
# its lint, whatever lifts the ban there. It runs clippy on the workspace with the
# three lints at `--force-warn`, which no attribute and no level but `forbid` lowers,
# so clippy reports every use of a banned item in the code it builds, and fails:
# - a use in a file that the list does not name for its lint. A use that a macro
#   writes, also a macro of a crate outside the workspace, counts in the file of the
#   outermost macro call. A use in a file outside the root, in one that the check
#   cannot read or in one that the compiler names by its full path, such as code that
#   a build script writes, fails whatever the list says;
# - an entry for a file that does not exist, or that no use matches while every run
#   with lifted bans succeeds;
# - a run with lifted bans that fails, whose compiler errors it names, or that ends
#   without its last line: such a run may miss uses.
# These runs build every target (build scripts too) of every crate of the workspace,
# with the default features and with the TypeScript bindings feature of the core
# crate, as the Clippy steps of CI do. A use that several targets or runs report
# counts once.
#
# It also runs clippy as the Clippy steps of CI do, with the same two feature sets,
# and fails on every message with a place in clippy.toml, such as one about a field
# that clippy no longer reads, on every message that says a path leads to no item or
# to one of the wrong kind, which clippy only warns about, also under `-D warnings`,
# and when the run fails.
#
# Before these runs, which set CLIPPY_CONF_DIR to the root, it fails and stops on:
# - a `clippy.toml` or `.clippy.toml` other than clippy.toml at the root, in the
#   directory of a crate of the workspace or in one above it up to the root: clippy
#   reads the first one it finds from the crate up, and so would the steps of CI;
# - a line of `.cargo/config.toml` or `.cargo/config` at the root with, outside a
#   comment, `clippy`, `rustc`, `rustflags` or `include` in any case, a backslash or
#   a multi-line string: such a file can set CLIPPY_CONF_DIR or CLIPPY_ARGS, add
#   `--cap-lints allow`, name a compiler or a wrapper, make `cargo clippy` an alias or
#   pull in another file, and an escape can spell those words.
# It refuses to run with environment variables that carry compiler flags, name the
# compiler or put a program around it.
#
# What the check cannot see, so that other means must cover it:
# - a lint at `forbid`, as the network bans stand today: `forbid` wins over
#   `--force-warn`, so an allow of it (error E0453) and a use without one fail the
#   run and the check; the list has work to do once the level is `deny`;
# - cargo configuration outside the repository, in the directories above it and in
#   the cargo home, which can silence the runs as the files above can;
# - which attribute lifts a ban: an allow, one inside `cfg_attr` or written by a
#   macro, `expect`, a lint group, `allow(warnings)` and a manifest level are alike;
#   an allow that covers no use stays unseen until a use is written below it;
# - how many uses a listed file holds: a new use there needs no new entry;
# - code that no run builds: for other targets, other feature combinations, release
#   builds only (`cfg(not(debug_assertions))`), under `cfg(not(clippy))`, doctests,
#   and crates that a path dependency brings in without being workspace crates;
# - a path of clippy.toml with `allow-invalid = true`, or of a crate that no build
#   depends on: clippy keeps quiet about both, also when they are misspelled;
# - an entry taken out of clippy.toml: what it banned is then allowed everywhere.
#
# Usage: tools/lints/check-clippy-allows.sh [ALLOW_FILE]
#        tools/lints/check-clippy-allows.sh --root DIR [--lifted-json FILE]...
#            [--normal-json FILE]... [ALLOW_FILE]
#   ALLOW_FILE defaults to `clippy-allow.txt` next to this script. The first form
#   runs clippy on this repository. The second runs no cargo: it reads the JSON
#   messages of earlier runs with lifted bans and with the flags of CI, at least
#   one, finds the files below DIR, and looks for clippy configuration files in DIR
#   alone, as it knows no crates.
# Exit status: 0 when all passes, 1 on a failure above, 2 on a usage error, such as
# an entry of the list that is no plain path from the root, or without a temporary
# directory.
set -euo pipefail

readonly USAGE="usage: $0 [ALLOW_FILE]
       $0 --root DIR [--lifted-json FILE]... [--normal-json FILE]... [ALLOW_FILE]"
# The flags of every clippy run of the check, as in the Clippy steps of CI.
readonly RUN_FLAGS=(--workspace --all-targets --locked)
# The feature that the second run of each kind turns on, as CI does.
readonly BINDINGS_FEATURE=aipdx-core/ts
# Lift the three bans wherever an attribute or a manifest lowers them.
readonly LIFT_FLAGS=(--force-warn clippy::disallowed_methods --force-warn clippy::disallowed_types
    --force-warn clippy::disallowed_macros)
# Environment variables that add compiler flags, name the compiler or put a program
# around it: `--cap-lints allow` among such flags silences the lifted bans.
readonly BUILD_VARIABLE='^((CARGO_ENCODED_|CARGO_BUILD_|CARGO_TARGET_[A-Z0-9_]+_)?RUSTFLAGS|(CARGO_BUILD_)?RUSTC((_WORKSPACE)?_WRAPPER)?)$'

usage_error() {
    echo "$USAGE" >&2
    exit 2
}

# Fails with a usage error when one of the environment variables above is set.
check_environment() {
    local name
    while IFS= read -r name; do
        if [[ $name =~ $BUILD_VARIABLE && -n ${!name} ]]; then
            echo "error: $name is set, and it could change how the compiler reports the bans; unset it" >&2
            exit 2
        fi
    done < <(compgen -e)
}

# Runs clippy with the given arguments and writes its JSON messages to a file, with
# clippy.toml at the root as the configuration. The exit status of cargo does not
# count: the messages and the last line of the run tell what happened.
clippy_json() {
    local out=$1
    shift
    CLIPPY_CONF_DIR=$root cargo clippy --message-format json "$@" </dev/null >"$out" || true
}

# Runs the checks in perl: `configuration ROOT [METADATA]` before the clippy runs,
# `runs ROOT ALLOW_FILE KIND FILE...` on their messages.
checks() {
    perl - "$@" <<'PERL'
use strict;
use warnings;
use Cwd qw(abs_path);
use File::Basename qw(dirname);
use JSON::PP;

binmode(STDERR, ":encoding(UTF-8)");
my ($phase, $root, @rest) = @ARGV;
$root =~ s{/+\z}{};
my $real_root = abs_path($root);

# The lints of the three bans.
my %BANS = map { $_ => 1 } qw(clippy::disallowed_methods clippy::disallowed_types clippy::disallowed_macros);
# The names of the clippy configuration file.
my %CONFIGURATION = map { $_ => 1 } qw(clippy.toml .clippy.toml);
# What clippy says about a path of its configuration that leads nowhere.
my $NOWHERE = qr/does not refer to a reachable|expected a (?:function|type|macro), found/;
# What fails in a cargo configuration file outside a comment: a word that can change
# what clippy reports, an escape, a multi-line string.
my $CARGO_WORD = qr/clippy|rustc|rustflags|include|\\|"""|'''/i;
# Why a use in a file that no entry can name fails.
my $FULL_PATH = "a use of a banned item in a file that the compiler names by its full path, such as one that a "
    . "build script writes, which no allow list entry can name";
my $ELSEWHERE = "a use of a banned item outside the workspace or where the check cannot read";

my $JSON = JSON::PP->new;
my %printed;
my $status = 0;
# The uses of banned items, by file and lint, then by `line:column`, with what the
# runs say about them.
my %uses;
# Whether a run with lifted bans failed: an entry without uses then says nothing.
my $broken = 0;

if ($phase eq "configuration") {
    check_cargo_configuration();
    check_clippy_files(@rest ? members(@rest) : ());
    exit $status;
}
my ($allow_file, @runs) = @rest;
my %listed = read_allow($allow_file);
while (my ($kind, $file) = splice(@runs, 0, 2)) {
    (my $label = $file) =~ s{.*/}{};
    my @items = read_run($file, $label);
    if ($kind eq "lifted") {
        check_lifted($label, @items);
    } else {
        check_normal($label, @items);
    }
}
compare();
exit $status;

# Reports a failure once, however often the runs give it.
sub report {
    my ($where, $reason, $detail) = @_;
    my $line = "error: $where: $reason" . (length $detail ? ": $detail" : "");
    return if $printed{$line}++;
    print STDERR "$line\n";
    $status = 1;
}

# Reports a failure at the place of a span, or at the run when there is none.
sub report_at {
    my ($label, $span, $reason, $detail) = @_;
    my $where = $span ? relative($span->{file_name}) . ":$span->{line_start}:$span->{column_start}" : $label;
    report($where, $reason, $detail);
}

sub usage_error {
    print STDERR "error: $_[0]\n";
    exit 2;
}

# A file name of the compiler, relative to the root when it lies below it.
sub relative {
    my ($name) = @_;
    return $name =~ s{\A\Q$root\E/}{}r;
}

# Fails each line of the cargo configuration of the repository that names, outside a
# comment, what can change the report of clippy.
sub check_cargo_configuration {
    for my $name (".cargo/config.toml", ".cargo/config") {
        next if !-e "$root/$name";
        open(my $in, "<", "$root/$name") or usage_error("cannot read $root/$name: $!");
        while (my $line = <$in>) {
            # A `#` outside a quoted string starts a comment; an escape fails the line.
            (my $text = $line) =~ s/\A((?:[^"'#]|"[^"]*"|'[^']*')*)#.*/$1/s;
            next if $text !~ $CARGO_WORD;
            $text =~ s/\A\s+|\s+\z//g;
            report("$name:$.", "cargo configuration that may change what clippy reports", $text);
        }
    }
}

# The directories of the crates of the workspace, from `cargo metadata`.
sub members {
    open(my $in, "<", $_[0]) or usage_error("cannot read $_[0]: $!");
    my $metadata = eval { $JSON->decode(join("", <$in>)) };
    return map { dirname($_->{manifest_path}) } @{ $metadata->{packages} // [] } if ref $metadata eq "HASH";
    report($_[0] =~ s{.*/}{}r, "cargo does not tell the crates of the workspace, so the check cannot run clippy", "");
    return;
}

# Fails a clippy configuration file other than clippy.toml at the root in the root or
# in a directory from a crate up to the root: clippy reads the first one it finds.
sub check_clippy_files {
    my %directories = ($real_root => 1);
    for my $crate (@_) {
        my $directory = abs_path($crate) // $crate;
        for (; $directory ne $real_root && $directory ne "/"; $directory = dirname($directory)) {
            $directories{$directory} = 1;
        }
    }
    for my $directory (sort keys %directories) {
        for my $name (sort keys %CONFIGURATION) {
            my $path = "$directory/$name";
            next if $path eq "$real_root/clippy.toml" || !(-e $path || -l $path);
            report($path =~ s{\A\Q$real_root\E/}{}r,
                "a clippy configuration file that clippy reads in place of clippy.toml at the root", "");
        }
    }
}

# Reads the allow list: `<file> <lint>` per line, `#` starts a comment, the file is a
# path from the root. A file and lint may have one entry only.
sub read_allow {
    my ($file) = @_;
    open(my $in, "<", $file) or usage_error("cannot read $file: $!");
    my %entries;
    while (my $line = <$in>) {
        usage_error("$file:1: a byte order mark, which the list does not take") if $. == 1 && $line =~ /\A\xEF\xBB\xBF/;
        $line =~ s/#.*//;
        next if $line !~ /\S/;
        my @fields = split " ", $line;
        usage_error("$file:$.: expected `<file> <lint>`") if @fields != 2;
        my ($path, $lint) = @fields;
        usage_error("$file:$.: `$path` is not a path from the root without `.`, `..` or a leading `/`")
            if $path =~ m{\A/|(?:\A|/)\.\.?(?:/|\z)};
        usage_error("$file:$.: unknown lint `$lint`, expected one of " . join(", ", sort keys %BANS))
            if !$BANS{$lint};
        usage_error("$file:$.: `$path $lint` has an entry already") if exists $entries{"$path\0$lint"};
        $entries{"$path\0$lint"} = $.;
    }
    close($in);
    return %entries;
}

# Reads the JSON messages of a clippy run, one object per line.
sub read_run {
    my ($file, $label) = @_;
    open(my $in, "<", $file) or usage_error("cannot read $file: $!");
    my @items;
    while (my $line = <$in>) {
        my $item = eval { $JSON->decode($line) };
        if (ref $item ne "HASH") {
            report("$label:$.", "a line of the clippy run that is not a JSON object", "");
            next;
        }
        push @items, $item;
    }
    close($in);
    return @items;
}

sub primary_span {
    my ($message) = @_;
    my ($span) = grep { $_->{is_primary} } @{ $message->{spans} // [] };
    return $span;
}

# Reports a run that ended without its last line, `build-finished`, or that failed,
# and tells whether it did.
sub check_finished {
    my ($label, $reason, @items) = @_;
    my ($last) = grep { ($_->{reason} // "") eq "build-finished" } @items;
    if (!$last) {
        report($label, "the clippy run ended without its last line", "");
    } elsif (!$last->{success}) {
        report($label, $reason, "");
    }
    return !$last || !$last->{success};
}

sub messages {
    return map { $_->{message} } grep { ($_->{reason} // "") eq "compiler-message" } @_;
}

# A run with lifted bans: each message of a ban is a use, each error fails.
sub check_lifted {
    my ($label, @items) = @_;
    for my $message (messages(@items)) {
        my $code = $message->{code} ? $message->{code}{code} : "";
        if ($BANS{$code}) {
            add_use($label, $message, $code);
        } elsif ($message->{level} eq "error") {
            report_at($label, primary_span($message), "an error of the clippy run with lifted bans",
                $message->{message});
        }
    }
    $broken = 1 if check_finished($label, "the clippy run with lifted bans fails, so it may miss uses", @items);
}

# Records a use at the outermost macro call that leads to it, or where it is written.
sub add_use {
    my ($label, $message, $lint) = @_;
    my $written = primary_span($message);
    my $site = $written;
    my $call;
    while ($site && $site->{expansion}) {
        $call = $site->{expansion};
        $site = $call->{span};
    }
    my $detail = "$lint: $message->{message}";
    $detail .= ", written at " . relative($written->{file_name}) . ":$written->{line_start} by $call->{macro_decl_name}"
        if $call;
    my $file = $site && workspace_file($site->{file_name});
    if (!defined $file) {
        report_at($label, $site, $site && $site->{file_name} =~ m{\A/} ? $FULL_PATH : $ELSEWHERE, $detail);
        return;
    }
    $uses{"$file\0$lint"}{"$site->{line_start}:$site->{column_start}"}{$detail} = 1;
}

# The path of a readable file below the root, relative to it, or undef. The compiler
# names the source files of the workspace relative to its root.
sub workspace_file {
    my ($name) = @_;
    my $path = abs_path("$root/$name");
    return undef if !defined $path || !-f $path || !-r $path || index($path, "$real_root/") != 0;
    return substr($path, length("$real_root/"));
}

# A run with the flags of CI: a message about clippy.toml, or about a path that leads
# nowhere, fails, and so does a failed run.
sub check_normal {
    my ($label, @items) = @_;
    for my $message (messages(@items)) {
        my $span = primary_span($message);
        my $in_configuration = $span && $CONFIGURATION{ $span->{file_name} =~ s{.*/}{}r };
        next if !$in_configuration && $message->{message} !~ $NOWHERE;
        report_at($label, $span, "a clippy.toml entry that leads nowhere or draws a warning", $message->{message});
    }
    check_finished($label, "the clippy run fails; the Clippy step of CI shows why", @items);
}

# Compares the uses found with the list.
sub compare {
    for my $key (sort keys %uses) {
        next if $listed{$key};
        my ($file, $lint) = split /\0/, $key;
        for my $place (sort { by_place() } keys %{ $uses{$key} }) {
            report("$file:$place", "a use of a banned item in a file that the allow list does not list for its lint",
                join("; ", sort keys %{ $uses{$key}{$place} }));
        }
    }
    for my $key (sort grep { !$uses{$_} } keys %listed) {
        my ($file, $lint) = split /\0/, $key;
        my $where = "$allow_file:$listed{$key}";
        if (!-f "$root/$file") {
            report($where, "an allow list entry for a file that does not exist", "$file $lint");
        } elsif (!$broken) {
            report($where, "an allow list entry that no use matches", "$file $lint");
        }
    }
}

# Orders `line:column` places.
sub by_place {
    my @a = split /:/, $a;
    my @b = split /:/, $b;
    return $a[0] <=> $b[0] || $a[1] <=> $b[1];
}
PERL
}

root=""
allow_file=""
runs=()
while (($# > 0)); do
    case $1 in
        --root | --lifted-json | --normal-json)
            (($# >= 2)) || usage_error
            case $1 in
                --root) root=$2 ;;
                --lifted-json) runs+=(lifted "$2") ;;
                *) runs+=(normal "$2") ;;
            esac
            shift 2
            ;;
        -*) usage_error ;;
        *)
            [[ -z $allow_file ]] || usage_error
            allow_file=$1
            shift
            ;;
    esac
done

# An empty CDPATH keeps `cd` from printing the directory into the result.
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
allow_file=${allow_file:-$script_dir/clippy-allow.txt}
if [[ -n $root ]]; then
    ((${#runs[@]} > 0)) || usage_error
    if [[ ! -d $root ]]; then
        echo "error: $root is not a directory" >&2
        exit 2
    fi
    checks configuration "$root"
else
    ((${#runs[@]} == 0)) || usage_error
    check_environment
    if [[ ! -f $allow_file ]]; then
        echo "error: $allow_file is not a file" >&2
        exit 2
    fi
    # Cargo reads its configuration from the directory it runs in, so it runs in the
    # workspace root; the list keeps its place.
    allow_file=$(CDPATH='' cd -- "$(dirname -- "$allow_file")" && pwd -P)/$(basename -- "$allow_file")
    root=$(CDPATH='' cd -- "$script_dir/../.." && pwd -P)
    cd -- "$root"
    if ! work=$(mktemp -d); then
        echo "error: cannot make a temporary directory; set TMPDIR to a writable one" >&2
        exit 2
    fi
    trap 'rm -rf -- "$work"' EXIT
    cargo metadata --no-deps --format-version 1 </dev/null >"$work/metadata.json" || true
    checks configuration "$root" "$work/metadata.json"
    clippy_json "$work/normal.jsonl" "${RUN_FLAGS[@]}" -- -D warnings
    clippy_json "$work/normal-bindings.jsonl" "${RUN_FLAGS[@]}" --features "$BINDINGS_FEATURE" -- -D warnings
    clippy_json "$work/lifted.jsonl" "${RUN_FLAGS[@]}" -- "${LIFT_FLAGS[@]}"
    clippy_json "$work/lifted-bindings.jsonl" "${RUN_FLAGS[@]}" --features "$BINDINGS_FEATURE" -- "${LIFT_FLAGS[@]}"
    runs+=(normal "$work/normal.jsonl" normal "$work/normal-bindings.jsonl"
        lifted "$work/lifted.jsonl" lifted "$work/lifted-bindings.jsonl")
fi
checks runs "$root" "$allow_file" "${runs[@]}"
