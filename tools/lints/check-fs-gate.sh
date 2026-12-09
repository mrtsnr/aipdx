#!/usr/bin/env bash
# Checks that the core crate reads files only through its file-opening gate.
#
# clippy forbids `File::open`, `File::open_buffered` and `std::fs::read` in every
# workspace crate. The other ways to read a file, list a directory, resolve a link,
# copy a file or run a program stay allowed by clippy, because the desktop crate needs
# some of them. This check forbids them in the core crate outside the gate: every line
# of the source directory is matched against the rules in the Perl program below,
# except
# - full-line comments;
# - the files and directories of the allow list, each with its reason;
# - test-only files: a `tests.rs` file or the `testutil` module, when the parent
#   module declares it right under `#[cfg(test)]` or `#[cfg(all(test, ...))]`. A test
#   module written inline in a source file is checked like the rest of that file.
#
# A rule names an API, not a use of it, so a rule word in a string literal fails the
# check too; rephrase the string. The check reads source text: it does not expand
# macros or follow re-exports of other crates, so code review still matters.
#
# Usage: tools/lints/check-fs-gate.sh [SOURCE_DIR]
#   SOURCE_DIR defaults to the `src` directory of the core crate.
# Exit status: 0 when no rule matches, 1 when one does, 2 on a usage error.
set -euo pipefail

readonly USAGE="usage: $0 [SOURCE_DIR]"

# Paths relative to the source directory that may use the APIs below: a file, or a
# directory ending in `/`. Add an entry only with its reason, as narrow as the code
# allows (for example the one file of the database layer that opens the database).
readonly ALLOW=(
    "safefs/" # the file-opening gate itself
)

if (($# > 1)); then
    echo "$USAGE" >&2
    exit 2
fi

# An empty CDPATH keeps `cd` from printing the directory into `root`.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
source_dir=${1:-$root/crates/aipdx-core/src}
if [[ ! -d $source_dir ]]; then
    echo "error: $source_dir is not a directory" >&2
    exit 2
fi

exec perl -e '
use strict;
use warnings;
use File::Find;

my ($dir, @allow) = @ARGV;

# Each rule: a pattern and what it stands for.
my @rules = (
    [qr/\bOpenOptions\b/, "OpenOptions opens files"],
    [qr/\bFile\s*>?\s*::\s*(?:open|open_buffered|options)\b/, "File::open and File::options open files"],
    [qr/\b(?:File|OpenOptions|fs)\s+as\b/, "a renamed file API hides from this check"],
    [qr/\bfs\s*::\s*(?:read|read_to_string|read_dir|read_link|copy|canonicalize)\b/,
        "std::fs functions that read, list, copy or resolve"],
    [qr/\b(?:read_dir|read_link|canonicalize)\b/, "listing a directory or resolving a link"],
    [qr/(?<![.\w])read_to_string\b/, "std::fs::read_to_string reads a file"],
    [qr/(?<![.\w:])copy\s*\(/, "std::fs::copy reads a file"],
    [qr/\bprocess\s*::|\bCommand\s*::\s*new\b/, "running a program"],
    [qr/\binclude(?:_str|_bytes)?\s*!\s*\(\s*(?!"[A-Za-z0-9_][A-Za-z0-9_.-]*"\s*\))/,
        "including anything but a plain file name next to the source"],
    [qr/#\s*!?\s*\[\s*path\s*=/, "a module path attribute can pull in any file"],
    [qr/\b(?:libc|nix|rustix)\s*::\s*(?:\w+\s*::\s*)*(?:open|read|pread|mmap|sendfile|splice)\w*\b/,
        "system calls that open or read files"],
    [qr/\bConnection\s*::\s*open(?!_in_memory\b)\w*/, "a database connection opens a file"],
);

my @files;
find({ no_chdir => 1, wanted => sub { push @files, $_ if -f $_ && /\.rs\z/ } }, $dir);
my $status = 0;
for my $path (sort @files) {
    (my $relative = $path) =~ s{\A\Q$dir\E/?}{};
    next if grep { $relative eq $_ || (m{/\z} && index($relative, $_) == 0) } @allow;
    next if test_only($relative);
    open(my $source, "<", $path) or die "error: cannot read $path: $!\n";
    while (my $line = <$source>) {
        next if $line =~ m{\A\s*//};
        for my $rule (@rules) {
            next unless $line =~ $rule->[0];
            chomp(my $code = $line);
            $code =~ s/\A\s+//;
            print STDERR "error: $path:$.: $rule->[1]: $code\n";
            $status = 1;
        }
    }
    close($source);
}
exit $status;

# A `tests.rs` file or a file of the `testutil` module counts as test-only when the
# module that declares it does so right under a `cfg(test)` attribute.
sub test_only {
    my ($relative) = @_;
    my ($parent, $module);
    if ($relative =~ m{\A(?:(.*)/)?tests\.rs\z}) {
        ($parent, $module) = ($1 // "", "tests");
    } elsif ($relative =~ m{\A(?:(.*)/)?testutil(?:\.rs|/.*)\z}) {
        ($parent, $module) = ($1 // "", "testutil");
    } else {
        return 0;
    }
    my @declaring = $parent eq "" ? ("lib.rs", "main.rs") : ("$parent.rs", "$parent/mod.rs");
    for my $candidate (@declaring) {
        open(my $source, "<", "$dir/$candidate") or next;
        my @lines = <$source>;
        close($source);
        for my $index (1 .. $#lines) {
            next unless $lines[$index] =~ /\A\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\Q$module\E\s*;/;
            return 1 if $lines[$index - 1] =~ /\A\s*#\[cfg\(\s*(?:all\(\s*)?test\b/;
        }
    }
    return 0;
}
' "$source_dir" "${ALLOW[@]}"
