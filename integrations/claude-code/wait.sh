#!/usr/bin/env bash
# Usage: wait.sh <hook-input.json
# Runs as a Claude Code hook (SessionStart, Stop, and StopFailure, with asyncRewake). Runs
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
#   set, or the same error text again), 2 wake Claude (the asyncRewake code)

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

error_file=$(mktemp) || exit 0
trap 'rm -f "$error_file"' EXIT
output=$("$kamaji" wait --session "$session" --harness-pid "$harness_pid" "${flags[@]}" 2>"$error_file")
code=$?
error=$(<"$error_file")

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
