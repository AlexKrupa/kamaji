#!/usr/bin/env bash
set -euo pipefail

# `cargo test` starts one test binary at a time. Each binary has its own test daemons, so this
# script starts all binaries at the same time. The arguments go to each binary, as a name filter.
# `cargo test` sets these variables from `.cargo/config.toml`, but this script starts the test
# binaries with no cargo.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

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
pids=()
for binary in "${binaries[@]}"; do
  "$binary" -q "$@" >"$logs/$(basename "$binary")" 2>&1 &
  pids+=("$!")
done

failed=0
for index in "${!binaries[@]}"; do
  log="$logs/$(basename "${binaries[$index]}")"
  if wait "${pids[$index]}"; then
    echo "$(basename "${binaries[$index]}"): $(grep 'test result' "$log")"
  else
    failed=1
    cat "$log"
  fi
done
exit "$failed"
