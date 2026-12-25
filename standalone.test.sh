#!/usr/bin/env bash
# Proves that the repo depends on no file outside it: copies it to a temporary folder, sets an empty
# home folder, and runs all shell tests there. Also fails if a file has a path of the setup, or uses a
# workflow phase, a kind, or a skill of the setup by its name. The setup is the personal configuration
# that uses kamaji. The herdr test and the `/work` test need the program, so this script builds it.
set -u

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

root="$tmp/standalone"
mkdir -p "$root" "$tmp/home/.local/bin" "$tmp/logs"
tar -C "$here" --exclude ./target --exclude ./.git -cf - . | tar -C "$root" -xf - || exit 1

setup=".config/""agents"
if paths=$(grep -rnIF "$setup" "$root"); then
  printf 'FAIL a path of the setup: %s\n' "${paths//"$root/"/}"
  fail=1
else
  echo "ok   no path of the setup"
fi

# The test configuration has the phases, the kinds, and the skills of the workflow. `review` is also a
# route and a report label of kamaji.
workflow="$root/tests/support/workflow.toml"
phases=$(sed -nE 's/^\[phases\.(.+)\]$/\1/p; /^\[kinds\]$/,/^$/s/^([a-z-]+) = .*/\1/p' "$workflow" |
  grep -vx review)
workflow_skills=$(sed -nE 's/^skill = "(.+)"$/\1/p' "$workflow")
other_skills="android-capture android-compose-preview bump debug-gitlab deslop develop diagram
documenting draft-ticket fix-pr git-fixup gitlab gradle handoff kotlin mine-claude-sessions mine-prs
review-diff review-pr"
# Also words of kamaji: a route, a forge, and the built-in artifact. As a skill, they have a "/" before
# the name or "skill" next to it.
kamaji_words="bump gitlab handoff"

# Usage: names_in <mode> <name>... -- <path>... Prints the lines that use one of the names, with no
# tests. Mode "phases": a quoted string in code. Mode "skills": also a name in backticks, a slash
# command, or a name next to the word "skill".
names_in() {
  KAMAJI_WORDS=$kamaji_words perl -MFile::Find -e '
    my $mode = shift;
    my (@names, @files);
    while (defined(my $name = shift)) { last if $name eq "--"; push @names, $name }
    find({ no_chdir => 1, wanted => sub {
      push @files, $_ if -f && !m{\.test\.|/tests/};
    } }, @ARGV);
    my %own = map { $_ => 1 } split " ", $ENV{KAMAJI_WORDS};
    my $any = join "|", map quotemeta, @names;
    my $free = join "|", map quotemeta, grep { !$own{$_} } @names;
    my $use = $mode eq "phases"
      ? qr{(["\x27])(?:$any)\1}
      : qr{(["\x27`])(?:$free)\1|(?:^|[\s"\x27`(])/(?:$any)(?![\w./-])|\bskills? [`"\x27]?(?:$any)(?![\w-])|(?<![\w-])(?:$any)[`"\x27]? skill\b};
    for my $file (sort @files) {
      open my $lines, "<", $file or die "$file: $!";
      while (<$lines>) {
        last if $file =~ /\.rs$/ && /^mod tests \{/;
        print "$file:$.:$_" if $_ =~ $use;
      }
    }' "$@"
}

# shellcheck disable=SC2086
names=$(names_in phases $phases -- "$root/src" "$root/integrations" "$root/defaults.toml"
  names_in skills $workflow_skills $other_skills -- "$root/src" "$root/integrations" \
    "$root/defaults.toml" "$root/references" "$root/skills")
if [[ -z $phases || -z $workflow_skills ]]; then
  echo "FAIL no names in ${workflow#"$root/"}"
  fail=1
elif [[ -n $names ]]; then
  printf 'FAIL a name of the setup: %s\n' "${names//"$root/"/}"
  fail=1
else
  echo "ok   no name of the setup"
fi

cargo build -q --locked --manifest-path "$here/Cargo.toml" || exit 1
cp "$here/target/debug/kamaji" "$tmp/home/.local/bin/kamaji"

export root tmp
run_test() {
  local name=${1#"$root/"}
  local log="$tmp/logs/${name//\//_}"
  if (cd "$(dirname "$1")" && bash "$(basename "$1")") >"$log" 2>&1; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    grep -A3 '^FAIL' "$log" || tail -5 "$log"
    return 1
  fi
}
export -f run_test

# The variables of the user's session and setup must not reach the tests.
find "$root" -name '*.test.sh' ! -path "$root/standalone.test.sh" -print0 -o \
  -path '*/integrations/herdr/tests/test.sh' -print0 |
  env -u KAMAJI -u CLAUDE_CONFIG_DIR -u XDG_CONFIG_HOME -u XDG_STATE_HOME -u AGENT_INTEGRATIONS \
    HOME="$tmp/home" KAMAJI_ROOT="$root" \
    xargs -0 -P 4 -I{} bash -c 'run_test "$1"' _ {} || fail=1

exit $fail
