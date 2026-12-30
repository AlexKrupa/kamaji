#!/usr/bin/env bash
set -euo pipefail

# `cargo test` starts one test binary at a time. Each binary has its own test daemons, so this
# script starts all binaries at the same time. The arguments go to each binary, as a name filter.
# `cargo test` sets these variables from `.cargo/config.toml`, but this script starts the test
# binaries with no cargo.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
# Per binary: with too many daemons at the same time, forge rounds are slow
# and checks reach their time limits.
export RUST_TEST_THREADS=${RUST_TEST_THREADS:-2}

crate=$(cd "$(dirname "$0")" && pwd)
logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT

# `set -e` stops the script after a failed build only in an assignment, not in `< <(...)`.
built=$(
  cargo test -q --locked --no-run --message-format=json --manifest-path "$crate/Cargo.toml" |
    jq -r 'select(.profile.test == true and .executable != null) | .executable'
)
mapfile -t binaries <<<"$built"

cd "$crate"
for binary in "${binaries[@]}"; do
  log="$logs/$(basename "$binary")"
  # A file for each result: bash can lose the exit status of a job that ended long before its `wait`.
  { "$binary" -q "$@" >"$log" 2>&1 && touch "$log.passed"; } &
done
wait

failed=0
for binary in "${binaries[@]}"; do
  log="$logs/$(basename "$binary")"
  if [ -e "$log.passed" ]; then
    echo "$(basename "$binary"): $(grep 'test result' "$log")"
  else
    failed=1
    cat "$log"
  fi
done
exit "$failed"
