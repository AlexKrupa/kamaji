#!/usr/bin/env bash
set -u

here=$(cd "$(dirname "$0")" && pwd)
script="$here/wait.sh"
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

# Fake kamaji: logs its arguments, then answers from FAKE_OUT (stdout), FAKE_ERR (stderr),
# and FAKE_CODE (exit code). With FAKE_PID, it writes its PID to that file and blocks.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/kamaji" <<'FAKE'
#!/bin/sh
echo "$*" >>"$FAKE_LOG"
[ -z "${FAKE_PID:-}" ] || { echo "$$" >"$FAKE_PID"; exec sleep 60; }
[ -z "${FAKE_OUT:-}" ] || printf '%s\n' "$FAKE_OUT"
[ -z "${FAKE_ERR:-}" ] || printf '%s\n' "$FAKE_ERR" >&2
exit "${FAKE_CODE:-0}"
FAKE
chmod +x "$tmp/bin/kamaji"
export KAMAJI="$tmp/bin/kamaji" TMPDIR="$tmp" FAKE_LOG="$tmp/calls.log"
export CLAUDE_CODE_SESSION_ID=session-1 CLAUDE_PID=4242

# run <env assignments...>: runs wait.sh with the hook input of $tmp/stdin, sets code, stdout, and
# stderr.
run() {
  env "$@" "$script" <"$tmp/stdin" >"$tmp/stdout" 2>"$tmp/stderr"
  code=$?
  stdout=$(cat "$tmp/stdout")
  stderr=$(cat "$tmp/stderr")
}

fresh() { rm -rf "$tmp/kamaji-wait" "$FAKE_LOG"; : >"$FAKE_LOG"; : >"$tmp/stdin"; }

fresh
run FAKE_CODE=0
check "exit 0, no output: exit 0" 0 "$code"
check "exit 0, no output: no stderr" "" "$stderr"
check "exit 0, no output: no stdout" "" "$stdout"
check "empty input: wait --session <id> --harness-pid <pid>, no inherit flag" \
  "wait --session session-1 --harness-pid 4242" "$(cat "$FAKE_LOG")"

fresh
events=$'{"kind":"comment","key":"k","role":"mine"}\n{"kind":"merged","key":"k","role":"mine"}'
run FAKE_CODE=0 FAKE_OUT="$events"
check "exit 0, event lines: exit 2" 2 "$code"
check "exit 0, event lines: the lines on stderr" "$events" "$stderr"
check "exit 0, event lines: no stdout" "" "$stdout"

fresh
run FAKE_CODE=1 FAKE_ERR="token expired"
check "exit 1: exit 2" 2 "$code"
check "exit 1: error row on stderr" "kamaji error: token expired" "$stderr"

run FAKE_CODE=1 FAKE_ERR="token expired"
check "exit 1 with the same text again: exit 0" 0 "$code"
check "exit 1 with the same text again: no stderr" "" "$stderr"

run FAKE_CODE=1 FAKE_ERR="network down"
check "exit 1 with a different text: exit 2" 2 "$code"
check "exit 1 with a different text: error row" "kamaji error: network down" "$stderr"

CLAUDE_CODE_SESSION_ID=session-2 run FAKE_CODE=1 FAKE_ERR="network down"
check "the same text in another session: exit 2" 2 "$code"

fresh
run FAKE_CODE=1 FAKE_ERR="token expired"
run FAKE_CODE=0
run FAKE_CODE=1 FAKE_ERR="token expired"
check "exit 1, then exit 0, then the same text: exit 2" 2 "$code"
check "exit 1, then exit 0, then the same text: error row" "kamaji error: token expired" "$stderr"

fresh
upgrade='the state format changed. The watch of this session ended. Run `kamaji watch` again.'
run FAKE_CODE=1 FAKE_ERR="kamaji: $upgrade"
run FAKE_CODE=1 FAKE_ERR="kamaji: $upgrade"
check "two upgrade errors in a row: the second one wakes Claude" 2 "$code"
check "two upgrade errors in a row: the second error row, with one prefix" \
  "kamaji error: $upgrade" "$stderr"

fresh
run FAKE_CODE=2 FAKE_ERR="unknown subcommand wait"
check "exit 2 of kamaji (an old binary): exit 2" 2 "$code"
check "exit 2 of kamaji (an old binary): error row" \
  "kamaji error: unknown subcommand wait" "$stderr"

fresh
run FAKE_CODE=1
check "exit 1, no text: exit 2" 2 "$code"
check "exit 1, no text: error row with the code" "kamaji error: exit code 1, no message" "$stderr"

args="wait --session session-1 --harness-pid 4242"
for source in startup resume compact fork; do
  fresh
  printf '{"session_id":"session-1","hook_event_name":"SessionStart","source":"%s"}' "$source" >"$tmp/stdin"
  run FAKE_CODE=0
  check "SessionStart source $source: no inherit flag" "$args" "$(cat "$FAKE_LOG")"
done

fresh
printf '{"session_id":"session-1","hook_event_name":"SessionStart","source":"clear"}' >"$tmp/stdin"
run FAKE_CODE=0
check "SessionStart source clear: the inherit flag" "$args --inherit-watches" "$(cat "$FAKE_LOG")"

fresh
printf '{"session_id":"session-1","hook_event_name":"Stop","stop_hook_active":false}' >"$tmp/stdin"
run FAKE_CODE=0
check "Stop input: no inherit flag" "$args" "$(cat "$FAKE_LOG")"

fresh
printf '{"session_id":"session-1","hook_event_name":"Stop","cwd":"/work/my app"}' >"$tmp/stdin"
run FAKE_CODE=0
check "input with cwd: --dir with the cwd" "$args --dir /work/my app" "$(cat "$FAKE_LOG")"

fresh
printf '{"session_id":"session-1","hook_event_name":"SessionStart","source":"clear","cwd":"/w"}' >"$tmp/stdin"
run FAKE_CODE=0
check "SessionStart source clear with cwd: both flags" "$args --inherit-watches --dir /w" "$(cat "$FAKE_LOG")"

fresh
printf 'not json' >"$tmp/stdin"
run FAKE_CODE=0
check "input that is not JSON: exit 0" 0 "$code"
check "input that is not JSON: no stderr" "" "$stderr"
check "input that is not JSON: no inherit flag" "$args" "$(cat "$FAKE_LOG")"

fresh
mkdir -p "$tmp/home/.local/bin"
cp "$tmp/bin/kamaji" "$tmp/home/.local/bin/kamaji"
run -u KAMAJI HOME="$tmp/home" PATH=/usr/bin:/bin FAKE_CODE=0
check "no KAMAJI: exit 0" 0 "$code"
check "no KAMAJI: runs ~/.local/bin/kamaji" "$args" "$(cat "$FAKE_LOG")"

fresh
env -u CLAUDE_CODE_SESSION_ID "$script" >"$tmp/stdout" 2>"$tmp/stderr"; code=$?
check "no CLAUDE_CODE_SESSION_ID: exit 0" 0 "$code"
check "no CLAUDE_CODE_SESSION_ID: no stderr" "" "$(cat "$tmp/stderr")"
check "no CLAUDE_CODE_SESSION_ID: kamaji not started" "" "$(cat "$FAKE_LOG")"

fresh
env -u CLAUDE_PID "$script" >"$tmp/stdout" 2>"$tmp/stderr"; code=$?
check "no CLAUDE_PID: exit 0" 0 "$code"
check "no CLAUDE_PID: no stderr" "" "$(cat "$tmp/stderr")"
check "no CLAUDE_PID: kamaji not started" "" "$(cat "$FAKE_LOG")"

for signal in TERM HUP; do
  fresh
  rm -f "$tmp/pid"
  FAKE_PID="$tmp/pid" "$script" <"$tmp/stdin" >"$tmp/stdout" 2>"$tmp/stderr" &
  script_pid=$!
  for _ in $(seq 50); do [ -s "$tmp/pid" ] && break; sleep 0.1; done
  kamaji_pid=$(cat "$tmp/pid")
  kill -s "$signal" "$script_pid"
  wait "$script_pid" 2>/dev/null
  code=$?
  for _ in $(seq 20); do kill -0 "$kamaji_pid" 2>/dev/null || break; sleep 0.1; done
  kill "$kamaji_pid" 2>/dev/null && state=running || state=ended
  check "SIG$signal: kamaji ends" ended "$state"
  check "SIG$signal: exit 143" 143 "$code"
  check "SIG$signal: no stderr" "" "$(cat "$tmp/stderr")"
done

exit "$fail"
