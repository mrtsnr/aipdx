#!/usr/bin/env bash
# Checks with clippy where the bans of clippy.toml are lifted.
#
# The bans of clippy.toml (`disallowed-methods`, `disallowed-types` and
# `disallowed-macros`) are the clippy lints `clippy::disallowed_methods`,
# `clippy::disallowed_types` and `clippy::disallowed_macros`. Where a lint stands at
# `deny`, an attribute or a lower level in a manifest can lift it. This check lets a
# banned item be used only in the files that `tools/lints/clippy-allow.txt` lists for
# its lint, whatever lifts the ban there. It runs clippy on the workspace once more
# with the three lints at `--force-warn`, which no attribute and no level but
# `forbid` lowers, so clippy reports every use of a banned item in the code it
# builds, and fails:
# - a use in a file that the list does not name for its lint. A use that a macro
#   writes, also a macro of a crate outside the workspace, counts in the file of the
#   outermost macro call, where the code is compiled, not in the file of the macro;
#   a use in a file outside the workspace root, or at a place that the check cannot
#   read, fails whatever the list says;
# - an entry of the list that names a file that does not exist, or that no use
#   matches while every run with lifted bans succeeds;
# - a run with lifted bans that fails, such as one with an error of the compiler,
#   whose errors it names, or one that ends without its last line: such a run may
#   miss uses, so the check does not read it as clean.
# These runs build every target (`--all-targets`, build scripts too) of every crate
# of the workspace, once with the default features and once with the TypeScript
# bindings feature of the core crate, as the Clippy steps of CI do. A use that
# several targets or runs report counts once.
#
# What the check cannot see, so that other means must cover it:
# - a lint at `forbid`, as the workspace manifest sets the network bans today:
#   `forbid` wins over `--force-warn`, so an allow of it (error E0453) and a use of it
#   without one are errors that fail the run and the check. No use of such a lint
#   can be listed; the list has work to do once its level is `deny`;
# - compiler flags from cargo configuration files: `--cap-lints allow` in the
#   `rustflags` of a `.cargo/config.toml` silences the runs with lifted bans
#   altogether, so a use in a file that the list does not name stays unseen (and
#   each entry of the list fails as unmatched); `-A` and `--cap-lints warn` there do
#   not. The check refuses to run with the environment variables that carry compiler
#   flags, name the compiler or put a program around it;
# - which attribute lifts a ban: an allow, one that a macro writes, one inside
#   `cfg_attr`, `expect`, a lint group, `allow(warnings)` and a level in a manifest
#   are all the same to it. An allow that covers no use lifts nothing and stays
#   unseen until a use is written below it;
# - how many uses a listed file holds: a new use there needs no new entry;
# - code that no run builds: code for other targets than the one clippy runs on, and
#   other feature combinations than those of CI;
# - an entry taken out of clippy.toml: what it banned is then allowed everywhere.
#
# Usage: tools/lints/check-clippy-allows.sh [ALLOW_FILE]
#        tools/lints/check-clippy-allows.sh --root DIR --lifted-json FILE...
#            [ALLOW_FILE]
#   ALLOW_FILE defaults to `clippy-allow.txt` next to this script. The first form
#   runs clippy on the workspace of this repository. The second form runs no cargo:
#   it reads the JSON messages of earlier runs with lifted bans (`--lifted-json`)
#   and finds the source files and the files of the list below DIR.
# Exit status: 0 when every use is listed, 1 when not or when a clippy run fails, 2
# on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 [ALLOW_FILE]
       $0 --root DIR --lifted-json FILE... [ALLOW_FILE]"
# The flags of every clippy run of the check, as in the Clippy steps of CI.
readonly RUN_FLAGS=(--workspace --all-targets --locked)
# The feature that the second run turns on, as CI does.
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

# Runs clippy with the given arguments and writes its JSON messages to a file. A
# clippy configuration directory from the environment would replace the one of the
# repository. The exit status of cargo does not count: the messages and the last
# line of the run tell what happened.
clippy_json() {
    local out=$1
    shift
    env -u CLIPPY_CONF_DIR cargo clippy --message-format json "$@" </dev/null >"$out" || true
}

root=""
allow_file=""
runs=()
while (($# > 0)); do
    case $1 in
        --root | --lifted-json)
            (($# >= 2)) || usage_error
            case $1 in
                --root) root=$2 ;;
                *) runs+=("$2") ;;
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
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    clippy_json "$work/lifted.jsonl" "${RUN_FLAGS[@]}" -- "${LIFT_FLAGS[@]}"
    clippy_json "$work/lifted-bindings.jsonl" "${RUN_FLAGS[@]}" --features "$BINDINGS_FEATURE" -- "${LIFT_FLAGS[@]}"
    runs+=("$work/lifted.jsonl" "$work/lifted-bindings.jsonl")
fi

# Not `exec`: the temporary directory goes when the shell exits.
perl - "$root" "$allow_file" "${runs[@]}" <<'PERL'
use strict;
use warnings;
use Cwd qw(abs_path);
use JSON::PP;

binmode(STDERR, ":encoding(UTF-8)");
my ($root, $allow_file, @runs) = @ARGV;
$root =~ s{/+\z}{};
my $real_root = abs_path($root);

# The lints of the three bans.
my %BANS = map { $_ => 1 } qw(clippy::disallowed_methods clippy::disallowed_types clippy::disallowed_macros);

my $JSON = JSON::PP->new;
my %listed = read_allow($allow_file);
# The uses of banned items, by file and lint, then by `line:column`, with what the
# runs say about them.
my %uses;
my %printed;
my $status = 0;
# Whether a run with lifted bans failed: an entry without uses then says nothing.
my $broken = 0;

for my $file (@runs) {
    (my $label = $file) =~ s{.*/}{};
    check_lifted($label, read_run($file, $label));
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

# Reads the allow list: `<file> <lint>` per line, `#` starts a comment. A file and
# lint may have one entry only.
sub read_allow {
    my ($file) = @_;
    open(my $in, "<", $file) or usage_error("cannot read $file: $!");
    my %entries;
    while (my $line = <$in>) {
        $line =~ s/#.*//;
        next if $line !~ /\S/;
        my @fields = split " ", $line;
        usage_error("$file:$.: expected `<file> <lint>`") if @fields != 2;
        my ($path, $lint) = @fields;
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
        report_at($label, $site, "a use of a banned item outside the workspace or where the check cannot read",
            $detail);
        return;
    }
    $uses{"$file\0$lint"}{"$site->{line_start}:$site->{column_start}"}{$detail} = 1;
}

# The path of a readable file below the root, relative to it, or undef. The compiler
# names the files of the workspace relative to its root.
sub workspace_file {
    my ($name) = @_;
    my $path = abs_path("$root/$name");
    return undef if !defined $path || !-f $path || !-r $path || index($path, "$real_root/") != 0;
    return substr($path, length("$real_root/"));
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
