#!/usr/bin/env bash
# Checks watchd.sh with a fake watchd and the shared notification rules.
set -u

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'kill "$pid" 2>/dev/null; rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

now=$(date +%s)
line() { # line <kind> <actor> <detail>: one event line of the log
  jq -nc --arg k "$1" --arg a "$2" --arg d "$3" --argjson t "$now" '{time: $t, round: "r1",
    type: "event", slug: "app", key: "app-x", role: "mine",
    event: {kind: $k, number: 5, title: "Add retry banner", url: "u", actor: $a, detail: $d,
      branch: "ABC-1/retry"}, sound: "request"}'
}
{
  echo '{"type":"sidebar","last_id":0,"watches":[],"worktrees":{},"forge_status":{}}'
  line comment bob 'Can we reuse?'
  line approved anna approved
  jq -nc --argjson t "$now" '{time: $t, round: "r2", type: "event", slug: "app", key: "app",
    role: "hub", event: {kind: "todo", number: 61, title: "Update foo", url: "u",
    actor: "anna", detail: "review_requested", branch: "ABC-2/foo"}, sound: "request",
    route: {action: "review", notify: true}}'
  jq -nc --argjson t "$now" '{time: $t, type: "route", slug: "app", key: "app", number: 61,
    action: "review"}'
  jq -nc --argjson t "$now" '{time: $t, type: "start-failed", slug: "app", key: "app",
    number: 61, action: "review", title: "Update foo", error: "An agent works on the branch"}'
  echo '{"type":"stopped","title":"Hub","error":"auth failed"}'
  echo '{"type":"submit-failed","pane":"b1","error":"no new session","prompt_file":"/s/1.md"}'
} | jq -c -s 'to_entries[] | if .value.type == "sidebar" then .value else .value + {id: .key} end' \
  >"$tmp/lines"
# Written while the pane had no connection: only `follow --after 7` gives it.
line comment carol 'Missed?' | jq -c '. + {id: 8}' >"$tmp/missed"

# Fake watchd: logs each call. The first `follow` prints the lines and ends, as the follow of a
# daemon that restarts. A later `follow --after 7` prints the missed line.
cat >"$tmp/watchd" <<'EOF'
#!/bin/sh
[ "$1" = follow ] || exit 2
echo "$*" >>"$MOCK_CALLS"
if [ ! -e "$MOCK_DONE" ]; then cat "$MOCK_LINES"; : >"$MOCK_DONE"; exit 0; fi
if [ "$*" = "follow --after 7" ]; then cat "$MOCK_MISSED"; fi
exec sleep 30
EOF
chmod +x "$tmp/watchd"

HOME=$tmp WATCHD=$tmp/watchd MOCK_LINES=$tmp/lines MOCK_MISSED=$tmp/missed MOCK_DONE=$tmp/done \
  MOCK_CALLS=$tmp/calls "$here/watchd.sh" >"$tmp/out" 2>&1 &
pid=$!
for _ in $(seq 50); do [ "$(grep -c $'\a' "$tmp/out")" -ge 7 ] && break; sleep 0.1; done

check "one OSC 9 notification for each event, start-failed, and submit-failed line, none for the route line, the missed line after the reconnect" \
  "$(printf '%s\n' \
    $'\e]9;Add retry banner: @bob commented: "Can we reuse?"\a' \
    $'\e]9;Add retry banner: @anna approved\a' \
    $'\e]9;Update foo: Review agent started\a' \
    $'\e]9;Update foo: Review agent did not start: An agent works on the branch\a' \
    $'\e]9;Hub: Watch stopped: auth failed\a' \
    $'\e]9;Prompt not submitted: no new session. The prompt: /s/1.md\a' \
    $'\e]9;Add retry banner: @carol commented: "Missed?"\a')" \
  "$(grep -o $'\e\\][^\a]*\a' "$tmp/out")"
check "after the daemon closes the socket, the pane follows after the last id" \
  "follow
follow --after 7" "$(cat "$tmp/calls")"

exit $fail
