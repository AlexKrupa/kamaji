#!/usr/bin/env bash
# Proves that the folder depends on no file outside it: copies it to a temporary folder, sets an empty
# home folder, and runs all shell tests there. Also fails if a file has a path of the setup that the
# folder is a part of. The herdr test needs the program, so this script builds it.
set -u

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

root="$tmp/standalone"
mkdir -p "$root" "$tmp/home/.local/bin" "$tmp/logs"
tar -C "$here" --exclude ./target -cf - . | tar -C "$root" -xf - || exit 1

cargo build -q --locked --manifest-path "$here/Cargo.toml" || exit 1
cp "$here/target/debug/watchd" "$tmp/home/.local/bin/watchd"

setup=".config/""agents"
if paths=$(grep -rnIF "$setup" "$root"); then
  printf 'FAIL a path of the setup: %s\n' "${paths//"$root/"/}"
  fail=1
else
  echo "ok   no path of the setup"
fi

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
  env -u WATCHD -u CLAUDE_CONFIG_DIR -u XDG_CONFIG_HOME -u XDG_STATE_HOME -u AGENT_INTEGRATIONS \
    HOME="$tmp/home" WATCHD_ROOT="$root" \
    xargs -0 -P 4 -I{} bash -c 'run_test "$1"' _ {} || fail=1

exit $fail
