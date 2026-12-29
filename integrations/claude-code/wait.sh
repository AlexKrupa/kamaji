#!/usr/bin/env bash
# Usage: wait.sh <hook-input.json
# Runs as a Claude Code hook (SessionStart, Stop, and StopFailure, with asyncRewake). During a turn,
# hooks/delivery.ts runs it and uses its stderr text and exit code 2. Runs
#   kamaji wait --session "$CLAUDE_CODE_SESSION_ID" --harness-pid "$CLAUDE_PID"
# and wakes Claude when kamaji gives events or an error. The binary is
# ${KAMAJI:-$HOME/.local/bin/kamaji}: the hook gets the PATH of Claude Code, not of the Bash tool.
# Input: the hook input JSON on stdin. For the SessionStart source `clear`, wait.sh adds
#   --inherit-watches: after /clear, the new session of the same harness process takes the
#   watches. With a `cwd`, it adds --dir <cwd>: the daemon starts the watches of the session from
#   the state of the work of that folder. No input, or input that is not JSON, adds no flag.
# Writes ${TMPDIR:-/tmp}/kamaji-wait/<session>.error: the last error text that woke Claude. Claude
# wakes one time for one error text. An exit 0 of kamaji deletes the file. An error text that says
# to run `kamaji watch` again always wakes Claude: kamaji gives it one time for each format
# change.
# Output: nothing on stdout. On exit 2, stderr has the event lines of kamaji, or the error text of
#   kamaji with the prefix `kamaji error: ` in place of `kamaji: `. Claude Code shows the stderr
#   text to Claude.
# Exit codes: 0 nothing to tell (no events, no watch, the session ID or the harness PID is not
#   set, or the same error text again), 2 wake Claude (the asyncRewake code), 143 after SIGTERM,
#   SIGINT, or SIGHUP, which also end kamaji

kamaji=${KAMAJI:-$HOME/.local/bin/kamaji}
session=${CLAUDE_CODE_SESSION_ID:-}
harness_pid=${CLAUDE_PID:-}
[[ -n $session && -n $harness_pid ]] || exit 0

state_dir=${TMPDIR:-/tmp}/kamaji-wait
state_file=$state_dir/${session//\//_}.error

input=$(cat)
flags=()
[[ $(jq -r '.source? // empty' <<<"$input" 2>/dev/null) == clear ]] && flags+=(--inherit-watches)
cwd=$(jq -r '.cwd? // empty' <<<"$input" 2>/dev/null)
[[ -n $cwd ]] && flags+=(--dir "$cwd")

result_dir=$(mktemp -d) || exit 0
trap 'rm -rf "$result_dir"' EXIT
# Bash runs a trap only after a foreground command ends, so kamaji runs in the background.
trap 'kill $! 2>/dev/null; exit 143' TERM INT HUP
"$kamaji" wait --session "$session" --harness-pid "$harness_pid" "${flags[@]}" \
  >"$result_dir/output" 2>"$result_dir/error" &
wait $!
code=$?
output=$(<"$result_dir/output")
error=$(<"$result_dir/error")

if [[ $code -eq 0 ]]; then
  rm -f "$state_file"
  [[ -n $output ]] || exit 0
  printf '%s\n' "$output" >&2
  exit 2
fi

[[ -n $error ]] || error="exit code $code, no message"
[[ $error != *'Run `kamaji watch` again'* && -f $state_file && $(<"$state_file") == "$error" ]] \
  && exit 0
mkdir -p "$state_dir"
printf '%s\n' "$error" >"$state_file"
echo "kamaji error: ${error#kamaji: }" >&2
exit 2
