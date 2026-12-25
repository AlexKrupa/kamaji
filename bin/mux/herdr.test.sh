#!/usr/bin/env bash
set -u

here=$(cd "$(dirname "$0")" && pwd)
script="$here/herdr.sh"
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

# Fake herdr: logs each call on one line, with "|" for newlines in the arguments. Prints
# $MOCK_OUT, default {}. MOCK_FAIL=1 prints an error to stderr and exits 1. MOCK_ERROR prints its
# value to stderr and exits 1. MOCK_ERROR_agent_prompt does it for the subcommand "agent prompt".
mkdir -p "$tmp/bin"
cat >"$tmp/bin/herdr" <<'EOF'
#!/bin/sh
printf 'herdr %s' "$*" | tr '\n' '|' >>"$MOCK_LOG"; echo >>"$MOCK_LOG"
if [ -n "${MOCK_FAIL:-}" ]; then echo 'herdr: pane w1:p9 not found' >&2; exit 1; fi
if [ -n "${MOCK_ERROR:-}" ]; then printf '%s\n' "$MOCK_ERROR" >&2; exit 1; fi
command=$(printf '%s_%s' "$1" "${2:-}" | tr -c 'A-Za-z0-9_' _)
eval "error=\${MOCK_ERROR_$command:-}"
if [ -n "$error" ]; then printf '%s\n' "$error" >&2; exit 1; fi
printf '%s\n' "${MOCK_OUT:-{\}}"
EOF
chmod +x "$tmp/bin/herdr"

export PATH="$tmp/bin:$PATH" MOCK_LOG="$tmp/calls.log"

# Usage: operation NAME CALLS OUTPUT MOCK_OUT -- ARGUMENTS. Runs the script with ARGUMENTS and
# checks the herdr calls and the output.
operation() {
  local name=$1 calls=$2 output=$3 mock=$4 out code
  shift 5
  : >"$MOCK_LOG"
  out=$(MOCK_OUT=$mock "$script" "$@" 2>&1); code=$?
  check "$name: exit 0" 0 "$code"
  check "$name: herdr calls" "$calls" "$(cat "$MOCK_LOG")"
  check "$name: output" "$output" "$out"
}

operation pane-current "herdr pane current --current" "w1:p1" \
  '{"result":{"pane":{"pane_id":"w1:p1"}}}' -- pane-current

operation pane-run "herdr pane run w1:p1 echo 'a b'" "" '{}' -- pane-run w1:p1 "echo 'a b'"

operation workspace-first-pane "herdr pane list --workspace w1" "w1:p1" \
  '{"result":{"panes":[{"pane_id":"w1:p1"},{"pane_id":"w1:p2"}]}}' -- workspace-first-pane w1

operation workspace-close "herdr workspace close w1" "" '{}' -- workspace-close w1

operation "worktree-list leaves out prunable worktrees and prints an empty workspace for a closed one" \
  "herdr worktree list --cwd /repo" $'main\t/repo\tw1\nfeat\t/wt/feat\t' \
  '{"result":{"worktrees":[
    {"branch":"main","path":"/repo","open_workspace_id":"w1","is_prunable":false},
    {"branch":"feat","path":"/wt/feat","open_workspace_id":null,"is_prunable":false},
    {"branch":"gone","path":"/wt/gone","open_workspace_id":null,"is_prunable":true}]}}' \
  -- worktree-list /repo

operation worktree-open "herdr worktree open --cwd /repo --path /wt/feat --no-focus" \
  $'w2\tw2:p1' '{"result":{"workspace":{"workspace_id":"w2"},"root_pane":{"pane_id":"w2:p1"}}}' \
  -- worktree-open /repo /wt/feat

operation worktree-create "herdr worktree create --cwd /repo --branch feat/x --no-focus" \
  $'/wt/feat/x\tw2\tw2:p1' \
  '{"result":{"worktree":{"path":"/wt/feat/x"},"workspace":{"workspace_id":"w2"},"root_pane":{"pane_id":"w2:p1"}}}' \
  -- worktree-create /repo feat/x

operation agent-harness "herdr agent get w1:p1" "claude" \
  '{"result":{"agent":{"agent":"claude"}}}' -- agent-harness w1:p1

operation agent-session "herdr agent get w1:p1" "c04f" \
  '{"result":{"agent":{"agent_session":{"value":"c04f"}}}}' -- agent-session w1:p1

: >"$MOCK_LOG"
out=$(MUX_PANE=w2:p5 "$script" pane-current 2>&1)
check "pane-current with MUX_PANE: the pane, no herdr call" "w2:p5 " "$out $(cat "$MOCK_LOG")"

panes='{"result":{"panes":[{"pane_id":"w1:p1","cwd":"/repo-other"},{"pane_id":"w2:p1","cwd":"/x","foreground_cwd":"/repo/sub"}]}}'
operation "repo-pane finds a pane in the folder or below it" "herdr pane list" "w2:p1" "$panes" \
  -- repo-pane /repo

: >"$MOCK_LOG"
MOCK_OUT=$panes "$script" repo-pane /nothing >/dev/null 2>&1; code=$?
check "repo-pane with no pane in the folder: exit 1" 1 "$code"

operation pane-read "herdr agent read w1:p1 --source recent --lines 40" "line 1
line 2" $'line 1\nline 2' -- pane-read w1:p1 40

operation agent-start "herdr agent start feat --kind claude --pane w1:p1 -- --name a b --effort high" \
  "" '{}' -- agent-start w1:p1 feat claude -- --name "a b" --effort high

operation agent-wait "herdr agent wait w1:p1 --until idle --until done --timeout 600000" "" '{}' \
  -- agent-wait w1:p1

operation agent-prompt "herdr agent prompt w1:p1 line 1|line 2" "" '{}' \
  -- agent-prompt w1:p1 $'line 1\nline 2'

submit="herdr agent prompt w1:p1 fix it --wait --until working --until blocked --timeout 10000"
retry="herdr agent send-keys w1:p1 enter
herdr agent wait w1:p1 --until working --until blocked --timeout 5000"
stalled='{"error":{"code":"agent_prompt_stalled","message":"no working state"}}'

operation agent-submit "$submit" "" '{}' -- agent-submit w1:p1 "fix it"

MOCK_ERROR_agent_prompt=$stalled operation "agent-submit with a missed Enter sends Enter again" \
  "$submit
$retry" "" '{}' -- agent-submit w1:p1 "fix it"

: >"$MOCK_LOG"
err=$(MOCK_ERROR_agent_prompt=$stalled MOCK_ERROR_agent_wait='{"error":{"code":"timeout"}}' \
  "$script" agent-submit w1:p1 "fix it" 2>&1 >/dev/null); code=$?
check "agent-submit with two missed Enters: exit 1 and the message" \
  "1 mux/herdr: the agent in w1:p1 did not start a turn after a second Enter" "$code $err"
check "agent-submit with two missed Enters: herdr calls" "$submit
$retry" "$(cat "$MOCK_LOG")"

: >"$MOCK_LOG"
err=$(MOCK_ERROR_agent_prompt='{"error":{"code":"agent_blocked","message":"agent is blocked"}}' \
  "$script" agent-submit w1:p1 "fix it" 2>&1 >/dev/null); code=$?
check "agent-submit to a blocked agent: exit 1, the message, no second Enter" \
  "1 agent is blocked $submit" "$code $err $(cat "$MOCK_LOG")"

operation "agent-list replaces tabs and newlines in titles with spaces" "herdr agent list" \
  $'w1:p1\tidle\t/repo\ta b c d\nw1:p2\tworking\t/wt\t' \
  '{"result":{"agents":[
    {"pane_id":"w1:p1","agent_status":"idle","cwd":"/repo","terminal_title_stripped":"a\tb\nc\rd"},
    {"pane_id":"w1:p2","agent_status":"working","cwd":"/wt","terminal_title_stripped":null}]}}' \
  -- agent-list

: >"$MOCK_LOG"
err=$("$script" pane-teleport w1:p1 2>&1 >/dev/null); code=$?
check "an unknown operation: exit 1" 1 "$code"
check "an unknown operation: error" "mux/herdr: unknown operation: pane-teleport" "$err"
check "an unknown operation: no herdr call" "" "$(cat "$MOCK_LOG")"

err=$(MOCK_FAIL=1 "$script" pane-current 2>&1 >/dev/null); code=$?
check "a failed herdr call: exit 1" 1 "$code"
check "a failed herdr call: herdr stderr" "herdr: pane w1:p9 not found" "$err"

err=$(MOCK_ERROR='{"error":{"code":"pane_not_found","message":"pane nope not found"}}' \
  "$script" pane-current 2>&1 >/dev/null); code=$?
check "a herdr JSON error: exit 1 and the message" "1 pane nope not found" "$code $err"

err=$(MOCK_ERROR='{"error":{"code":"agent_pane_busy","message":"pane is not an available shell"}}' \
  "$script" agent-start w1:p1 feat claude -- 2>&1 >/dev/null); code=$?
check "agent-start in a busy pane: exit 5 and the message" "5 pane is not an available shell" \
  "$code $err"

err=$(MOCK_ERROR='{"error":{"code":"agent_not_ready"}}' \
  "$script" agent-start w1:p1 feat claude -- 2>&1 >/dev/null); code=$?
check "agent-start with an agent that is not ready: exit 6 and the code" "6 agent_not_ready" \
  "$code $err"

exit $fail
