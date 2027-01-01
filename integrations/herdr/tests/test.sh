#!/usr/bin/env bash
# Runs no real herdr command and touches no real state, so it is safe in any pane.
set -u

cd "$(dirname "$0")" || exit 1
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
# The sweep checks start one test daemon for each state folder.
stop_daemons() {
  local dir
  for dir in "$tmp"/state*/kamaji; do
    if [ -s "$dir/daemon.pid" ]; then kill "$(cat "$dir/daemon.pid")" 2>/dev/null; fi
  done
}
trap 'stop_daemons; rm -rf "$tmp"' EXIT
fail=0
now=$(date +%s)

check() { # check <name> <expected> <actual>
  if [ "$2" = "$3" ]; then
    printf 'ok   %s\n' "$1"
  else
    printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"
    fail=1
  fi
}

# line <round> <kind> <actor> <detail> [jq filter on the line]: one event line of the log.
line() {
  jq -nc --arg r "$1" --arg k "$2" --arg a "$3" --arg dt "$4" --argjson t "$now" '{time: $t, round: $r,
    type: "event", slug: "app", key: "app-x", role: "mine", first_role: "mine",
    event: {kind: $k, number: 5, title: "Add retry banner to login", url: "u", actor: $a,
      detail: $dt, branch: "ABC-1/retry"},
    sound: (if $k | IN("comment", "todo") then "request" else "none" end)}
    | '"${5:-.}"
}
route() { # route <number> <action>
  jq -nc --argjson i "$1" --arg a "$2" --argjson t "$now" \
    '{time: $t, type: "route", slug: "app", key: "app", number: $i, action: $a}'
}
start_failed() { # start_failed <action> <error>
  jq -nc --arg a "$1" --arg e "$2" --argjson t "$now" '{time: $t, type: "start-failed", slug: "app",
    key: "app", number: 5, action: $a, title: "Add retry banner to login", error: $e}'
}
submit_failed() { # submit_failed <error> <prompt file JSON>
  jq -nc --arg e "$1" --argjson p "$2" --argjson t "$now" \
    '{time: $t, type: "submit-failed", pane: "w1:p1", error: $e, prompt_file: $p}'
}
# notify <line>...: the output of notify.jq for one group.
notify() {
  printf '%s\n' "$@" | jq -sc -f ../../../lib/notify/notify.jq
}

check "one comment" \
  '{"title":"Add retry banner to login","body":"@bob commented: \"Can we reuse?\"","sound":"request"}' \
  "$(notify "$(line r1 comment bob 'Can we reuse?')")"
check "three events" '@anna commented, @bob approved, CI failed' \
  "$(notify "$(line r1 comment anna Nit)" "$(line r1 approved bob approved)" \
    "$(line r1 ci '' 'CI 7 failed' '.event.jobs = ["ktlint"]')" | jq -r .body)"
check "trunk-failed" '["develop","CI failed: unit-tests","request"]' \
  "$(notify "$(line r1 trunk-failed '' 'CI 8 failed' \
    '.event += {number: null, title: null, branch: "develop", jobs: ["unit-tests"]}
     | .sound = "request"')" | jq -c '[.title, .body, .sound]')"
check "CI passed: sound none" '["CI passed","none"]' \
  "$(notify "$(line r1 ci '' 'CI 9 passed')" | jq -c '[.body, .sound]')"
check "todo: review request" '@anna requested your review' \
  "$(notify "$(line r1 todo anna review_requested)" | jq -r .body)"
check "todo: other action" '@anna: build failed' \
  "$(notify "$(line r1 todo anna build_failed)" | jq -r .body)"
check "empty actor: capital letter" 'Marked it as draft' \
  "$(notify "$(line r1 draft '' 'marked as draft')" | jq -r .body)"
check "quote in the title and the body: space" '["Fix the user s login","@bob commented: \"it s odd\""]' \
  "$(notify "$(line r1 comment bob "it's odd" '.event.title = "Fix the user'"'"'s login"')" \
    | jq -c '[.title, .body]')"
check "event with a route that notifies: one note for the start" \
  '{"title":"Add retry banner to login","body":"Review agent started","sound":"request"}' \
  "$(notify "$(line r1 todo anna review_requested '.route = {action: "review", notify: true}')" \
    "$(line r1 approved bob approved)")"
check "event with a route that does not notify: the event body" \
  '{"title":"Add retry banner to login","body":"@anna requested your review","sound":"request"}' \
  "$(notify "$(line r1 todo anna review_requested '.route = {action: "review", notify: false}')")"
check "opened with no route: no note" '' \
  "$(notify "$(line r1 opened bob opened)")"
check "opened with a bump route that notifies: one note for the start" \
  '{"title":"Add retry banner to login","body":"Bump agent started","sound":"none"}' \
  "$(notify "$(line r1 opened bob opened '.route = {action: "bump", notify: true}')")"
check "opened with a route that does not notify: no note" '' \
  "$(notify "$(line r1 opened bob opened '.route = {action: "bump", notify: false}')")"
check "start-failed" \
  '{"title":"Add retry banner to login","body":"Review agent did not start: An agent works on the branch","sound":"request"}' \
  "$(notify "$(start_failed review 'An agent works on the branch')")"
check "submit-failed: the error and the file of the prompt" \
  '{"title":"Prompt not submitted","body":"no new session. The prompt: /s/1.md","sound":"request"}' \
  "$(notify "$(submit_failed 'no new session' '"/s/1.md"')")"
check "submit-failed with no prompt: the error" 'no new session' \
  "$(notify "$(submit_failed 'no new session' null)" | jq -r .body)"
check "pull blocked: the reason" '["main","Pull blocked: the main worktree has changes in tracked files","request"]' \
  "$(notify "$(line r1 pull-blocked '' 'the main worktree has changes in tracked files' \
    '.event += {number: null, title: null, branch: "main"} | .sound = "request"')" \
    | jq -c '[.title, .body, .sound]')"
check "scheduled route: the route and its time" '"Route mine at 2027-01-04 09:00"' \
  "$(notify "$(line r1 scheduled '' '2027-01-04 09:00' \
    '.event += {number: null, title: "Scheduled route", route: "mine"}')" | jq -c .body)"
check "own-comment only: no notification" '' \
  "$(notify "$(line r1 own-comment me Done)" "$(line r1 unaddressed anna Nit)")"
check "own merge: no notification" '' \
  "$(notify "$(line r1 merged me merged '.event.own = true')")"
check "the agent waits: the addition, with sound" '["CI passed · agent waits for you","request"]' \
  "$(notify "$(line r1 ci '' 'CI 9 passed' '.agent_waits = true')" | jq -c '[.body, .sound]')"
check "the agent waits, several events: one addition" \
  '["@anna commented, @bob approved · agent waits for you","request"]' \
  "$(notify "$(line r1 comment anna Nit '.agent_waits = true')" \
    "$(line r1 approved bob approved '.agent_waits = true')" | jq -c '[.body, .sound]')"
check "the agent waits, an agent start: no addition" '["Bump agent started","none"]' \
  "$(notify "$(line r1 opened bob opened '.agent_waits = true
    | .route = {action: "bump", notify: true}')" | jq -c '[.body, .sound]')"
check "the agent waits, own-comment only: no notification" '' \
  "$(notify "$(line r1 own-comment me Done '.agent_waits = true')")"
check "stopped" \
  '{"title":"Hub","body":"Watch stopped: kamaji: HTTP 403 on todos","sound":"request"}' \
  "$(notify '{"time": 1000, "type": "stopped", "slug": "app", "key": "app", "role": "hub",
    "title": null, "error": "kamaji: HTTP 403 on todos"}')"

sidebar() { jq -c -f ../sidebar.jq <<<"$1"; }
check "sidebar: live review with no role" \
  '{"wR":{"watch_role":"theirs","watch_phase":"watching","watch_status":"unaddressed","watch_stack":"","watch_conflict":"","watch_kind":"","watch_work":"","watch_child":""}}' \
  "$(sidebar '{"worktrees": {"/r/w": {"phase": "watching"}}, "folders": {"wR": "/r/w"},
    "watches": [{"role": "theirs", "repo": "/r/w", "live": true, "forge_status": ["unaddressed"]}]}')"
check "sidebar: dead agent uses the worktree state" \
  '{"wR":{"watch_role":"bot","watch_phase":"stopped","watch_status":"","watch_stack":"","watch_conflict":"","watch_kind":"","watch_work":"","watch_child":""}}' \
  "$(sidebar '{"worktrees": {"/r/w": {"role": "bot", "phase": "stopped"}}, "folders": {"wR": "/r/w"},
    "watches": [{"role": "theirs", "repo": "/r/w", "live": false, "forge_status": ["unaddressed"]}]}')"
order='"status_order": ["todo", "unaddressed", "changes-requested", "conflict", "ci-failed",
  "new-commits", "mergeable", "draft"]'
check "sidebar: no live agent shows the status of the worktree checks in priority order" \
  '{"wR":{"watch_role":"mine","watch_phase":"done","watch_status":"unaddressed,ci-failed","watch_stack":"","watch_conflict":"","watch_kind":"","watch_work":"","watch_child":""}}' \
  "$(sidebar '{"worktrees": {"/r/w": {"role": "mine", "phase": "done",
    "status": {"app-1": ["ci-failed"], "app-1-review-5": ["unaddressed", "ci-failed"]}}}, "folders": {"wR": "/r/w"},
    "watches": [], '"$order"'}')"
check "sidebar: the status of several live watches is in priority order" \
  'conflict,draft' \
  "$(sidebar '{"worktrees": {"/r/w": {"role": "mine", "phase": "watching"}}, "folders": {"wR": "/r/w"},
    "watches": [{"role": "mine", "repo": "/r/w", "live": true, "forge_status": ["draft"]},
      {"role": "mine", "repo": "/r/w", "live": true, "forge_status": ["conflict", "draft"]}], '"$order"'}' \
    | jq -r '.wR.watch_status')"
check "sidebar: a hub role with no live hub gives no role" '' \
  "$(sidebar '{"worktrees": {"/r": {"role": "hub"}}, "folders": {"wH": "/r"},
    "watches": [{"role": "hub", "repo": "/r", "live": false, "forge_status": []}]}' | jq -r '.wH.watch_role')"
check "sidebar: a live hub gives the hub role" hub \
  "$(sidebar '{"worktrees": {"/r": {"role": "hub"}}, "folders": {"wH": "/r"},
    "watches": [{"role": "hub", "repo": "/r", "live": true, "forge_status": []}]}' | jq -r '.wH.watch_role')"
check "sidebar: a workspace in no worktree gets no tokens" '{}' \
  "$(sidebar '{"worktrees": {"/r/w": {"role": "bot"}}, "folders": {"wO": "/other"}, "watches": []}')"

stack() {
  sidebar "{\"watches\": [], \"worktrees\": $1, \"folders\": {\"wS\": \"$2\"}}" \
    | jq -r '.wS.watch_stack // ""'
}
check "sidebar: stack token for a workspace in a stacked worktree" 1 \
  "$(stack '{"/r/.wt/x": {"stack": ["a", "b"]}}' /r/.wt/x)"
check "sidebar: pane folder below the worktree matches" 1 \
  "$(stack '{"/r/.wt/x": {"stack": ["a", "b"]}}' /r/.wt/x/src)"
check "sidebar: longest worktree path wins" 1 \
  "$(stack '{"/r": {"stack": ["c"]}, "/r/.wt/x": {"stack": ["a", "b"]}}' /r/.wt/x)"
check "sidebar: path prefix of a different folder does not match" '' \
  "$(stack '{"/r/a": {"stack": ["a", "b"]}}' /r/ab)"
check "sidebar: stack of one branch gives no token" '' \
  "$(stack '{"/r/.wt/x": {"stack": ["a"]}}' /r/.wt/x)"
check "sidebar: role from the matched worktree" '["theirs","done"]' \
  "$(sidebar '{"watches": [], "folders": {"wS": "/r/.wt/x/src"},
    "worktrees": {"/r/.wt/x": {"stack": [], "role": "theirs", "phase": "done"}}}' \
    | jq -c '[.wS.watch_role, .wS.watch_phase]')"
check "sidebar: phase and problem kind tokens" '["spec","problem"]' \
  "$(sidebar '{"watches": [], "folders": {"wS": "/r/.wt/x"},
    "worktrees": {"/r/.wt/x": {"role": "mine", "work_kind": "problem", "phase": "spec",
      "progress": [3, 7]}}}' | jq -c '[.wS.watch_phase, .wS.watch_kind]')"
check "sidebar: the kind token is any kind of the config" 'change' \
  "$(sidebar '{"watches": [], "folders": {"wS": "/r/.wt/x"},
    "worktrees": {"/r/.wt/x": {"work_kind": "change", "phase": "plan"}}}' | jq -r '.wS.watch_kind')"
# children <groups>: the id and child tokens of a parent work w1, its child, and a grandchild.
children() {
  sidebar '{"watches": [], "folders": {"wA": "/r/a", "wB": "/r/b", "wC": "/r/c"}, "groups": '"$1"',
    "worktrees": {"/r/a": {"work_id": "w1"}, "/r/b": {"work_id": "w1.2"},
      "/r/c": {"work_id": "w1.2.1"}}}' | jq -c 'map([.watch_work, .watch_child])'
}
check "sidebar: work id, and a child token with an open parent" \
  '[["w1",""],["w1.2","1"],["w1.2.1","1"]]' "$(children '{"wA": "r", "wB": "r", "wC": "r"}')"
check "sidebar: no child token if the parent is in another group or in none" \
  '[["w1",""],["w1.2",""],["w1.2.1",""]]' "$(children '{"wA": "s", "wB": "r"}')"
# folder_sidebar <folder of the workspace> <work>...: the role, the kind, and the phase of a workspace.
folder_sidebar() {
  local folder=$1
  shift
  sidebar "$(printf '%s\n' "$@" | jq -sc --arg folder "$folder" \
    '{watches: [], worktrees: {}, folders: {wF: $folder}, folder_works: .}')" \
    | jq -c '.wF // {} | [.watch_role, .watch_kind, .watch_phase]'
}
# folder_work <kind> <phase> [live]: a work in /home/dots, outside git.
folder_work() {
  jq -nc --arg kind "$1" --arg phase "$2" --argjson live "${3:-true}" \
    '{path: "/home/dots", live: $live, role: "mine", work_kind: $kind, phase: $phase}'
}
check "sidebar: one open work outside git" '["mine","change","spec"]' \
  "$(folder_sidebar /home/dots "$(folder_work change spec)")"
check "sidebar: an open work with no kind outside git shows its role" '["mine","",""]' \
  "$(folder_sidebar /home/dots '{"path": "/home/dots", "live": true, "role": "mine", "work_kind": null, "phase": null}')"
check "sidebar: two open works outside git give no tokens" '[null,null,null]' \
  "$(folder_sidebar /home/dots "$(folder_work change spec)" "$(folder_work problem plan)")"
check "sidebar: an open work outside git comes before a done one" '["mine","problem","plan"]' \
  "$(folder_sidebar /home/dots "$(folder_work change done)" "$(folder_work problem plan)")"
check "sidebar: only done works outside git" '["mine","change","done"]' \
  "$(folder_sidebar /home/dots "$(folder_work change done)" "$(folder_work problem done)")"
check "sidebar: a work outside git of a session that ended gives no tokens" '[null,null,null]' \
  "$(folder_sidebar /home/dots "$(folder_work change spec false)")"
check "sidebar: a session that ended does not hide the work of a live one" '["mine","problem","plan"]' \
  "$(folder_sidebar /home/dots "$(folder_work change spec false)" "$(folder_work problem plan)")"
check "sidebar: a work outside git does not match a folder below" '[null,null,null]' \
  "$(folder_sidebar /home/dots/nvim "$(folder_work change spec)")"
check "sidebar: conflict token" 1 \
  "$(sidebar '{"watches": [], "folders": {"wS": "/r/.wt/x"},
    "worktrees": {"/r/.wt/x": {"stack": ["a"], "conflict": ["f"]}}}' | jq -r '.wS.watch_conflict')"

# order <workspaces> <tokens>: the output of order.jq. A workspace is "id:label:repo" for a linked
# worktree, "id:label:repo:parent" for a parent row, and "id:label" for a workspace in no repo.
order() {
  jq -nc --argjson tokens "$1" '{tokens: $tokens, workspaces: [$ARGS.positional[] | split(":")
    | {workspace_id: .[0], label: .[1]}
      + if .[2] then {worktree: {repo_key: .[2], is_linked_worktree: (.[3] != "parent")}}
        else {} end]}' --args "${@:2}" | jq -c -f ../order.jq
}
check "order: no role and mine first, then bot, theirs, other roles, each alphabetical" \
  '[{"workspace_ids":["wV","wU","wN","wM","wB","wR","wH"],"before_workspace_id":"wO"}]' \
  "$(order '{"wM": {"watch_role": "mine"}, "wN": {"watch_role": "mine"},
    "wR": {"watch_role": "theirs"}, "wB": {"watch_role": "bot"}, "wH": {"watch_role": "hub"}}' \
    wP:app:r:parent wM:x:r wR:a:r wU:b:r wB:c:r wV:A:r wN:Beta:r wH:a:r wO:other)"
check "order: workspace with no tokens is first" \
  '[{"workspace_ids":["wB","wA"]}]' \
  "$(order '{"wA": {"watch_role": "theirs"}}' wP:app:r:parent wA:a:r wB:b:r)"
check "order: own work is unwatched, then watched or stopped, then done; done is last in a role" \
  '[{"workspace_ids":["wO","wS","wW","wU","wB","wQ","wR"]}]' \
  "$(order '{"wW": {"watch_role": "mine", "watch_phase": "watching"},
    "wS": {"watch_role": "mine", "watch_phase": "stopped"},
    "wU": {"watch_role": "mine", "watch_phase": "done"},
    "wB": {"watch_role": "bot"}, "wR": {"watch_role": "theirs", "watch_phase": "done"},
    "wQ": {"watch_role": "theirs", "watch_phase": "watching"}}' \
    wP:app:r:parent wR:ABC-0:r wB:ABC-0:r wW:ABC-1:r wO:ABC-3:r wU:ABC-0:r wS:ABC-0:r \
    wQ:ABC-5:r)"
check "order: numbers in labels sort by value" \
  '[{"workspace_ids":["wC","wB","wA"]}]' \
  "$(order '{"wA": {}}' wP:app:r:parent wA:ABC-123:r wB:ABC-23:r wC:ABC-4:r)"
check "order: sorted group gives no move" '[]' \
  "$(order '{"wB": {"watch_role": "mine", "watch_phase": "watching"}}' wP:app:r:parent wA:z:r wB:a:r)"
check "order: each group moves alone, parents stay" \
  '[{"workspace_ids":["wA","wB"],"before_workspace_id":"wQ"}]' \
  "$(order '{"wA": {}, "wC": {}}' wP:app:r:parent wB:b:r wA:a:r wQ:lib:s:parent wC:a:s wD:b:s)"
check "order: worktrees with no open parent stay" '[]' \
  "$(order '{}' wB:b:r wA:a:r)"
check "order: a group with no tokens: no move" '[]' \
  "$(order '{}' wP:app:r:parent wB:b:r wA:a:r)"

check "order: children are below their parent by id, at each level, also when done" \
  '[{"workspace_ids":["wB","wA","wA2","wA2a","wA10","wR"]}]' \
  "$(order '{"wA": {"watch_role": "mine", "watch_phase": "watching", "watch_work": "w1"},
    "wB": {"watch_role": "mine", "watch_work": "w2"},
    "wA2": {"watch_role": "mine", "watch_phase": "done", "watch_work": "w1.2"},
    "wA2a": {"watch_role": "mine", "watch_work": "w1.2.1"},
    "wA10": {"watch_role": "mine", "watch_work": "w1.10"}, "wR": {"watch_role": "theirs"}}' \
    wP:app:r:parent wA10:a:r wA2a:b:r wA:x:r wA2:z:r wR:a:r wB:y:r)"
check "order: a parent moves with its children" \
  '[{"workspace_ids":["wB","wA","wA1"]}]' \
  "$(order '{"wA": {"watch_role": "mine", "watch_phase": "done", "watch_work": "w1"},
    "wA1": {"watch_role": "mine", "watch_work": "w1.1"},
    "wB": {"watch_role": "mine", "watch_work": "w2"}}' wP:app:r:parent wA:a:r wA1:b:r wB:c:r)"
check "order: a child with no open parent sorts by role and label" \
  '[{"workspace_ids":["wC","wB","wA"]}]' \
  "$(order '{"wA": {"watch_role": "mine", "watch_work": "w3"},
    "wB": {"watch_role": "mine", "watch_work": "w1.1"},
    "wC": {"watch_role": "mine", "watch_work": "w2.1.1"}}' wP:app:r:parent wA:c:r wB:b:r wC:a:r)"

# `kamaji watch` fails in a repo with no remote. The fake glab fails each check.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/herdr" <<EOF
#!/bin/sh
printf '%s\n' "\$*" >>"$tmp/herdr.log"
case "\$*" in
  "api snapshot") cat "$tmp/snapshot.json" 2>/dev/null || exit 1 ;;
  *" wBad "*) echo "herdr: workspace_not_found" >&2; exit 1 ;;
esac
EOF
# Fake lockf: logs its arguments and starts nothing.
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/lockf.log"\n' "$tmp" >"$tmp/bin/lockf"
# Fake nc: logs the request and sends no reply.
printf '#!/bin/sh\ncat >>"%s/nc.log"\n' "$tmp" >"$tmp/bin/nc"
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/glab"
chmod +x "$tmp/bin/herdr" "$tmp/bin/lockf" "$tmp/bin/nc" "$tmp/bin/glab"
export PATH="$tmp/bin:$PATH" XDG_STATE_HOME="$tmp/state" KAMAJI_TICK=1
kamaji=$tmp/state/kamaji
plugin=$tmp/state/herdr-kamaji
mkdir -p "$kamaji/watches" "$kamaji/forge"
snapshot() {
  jq -nc '[$ARGS.positional[] | split(":") | {id: .[0], cwd: .[1]}]
    | {result: {snapshot: {
        workspaces: map({workspace_id: .id, active_tab_id: "\(.id):t1"}),
        layouts: map({tab_id: "\(.id):t1", focused_pane_id: "\(.id):p1"}),
        panes: map({pane_id: "\(.id):p1", tab_id: "\(.id):t1", cwd: .cwd})}}}' \
    --args "$@" >"$tmp/snapshot.json"
}
repo() {
  git init -q "$tmp/$1"
  git -C "$tmp/$1" remote add origin https://gitlab.example.com/group/app.git
}
client() { (cd "$1" && shift && "${KAMAJI:-$HOME/.local/bin/kamaji}" "$@"); } # client <folder> <args>
with_id() { jq -c --argjson id "$1" '{id: $id} + .'; } # stdin: one log line
sweep() { : >"$tmp/herdr.log"; ../watch.sh sweep; }
notes() { grep '^notification show' "$tmp/herdr.log"; }
metadata() { grep '^workspace report-metadata' "$tmp/herdr.log"; }
repo t
snapshot "wT:$tmp/t"

line r0 comment bob Old | with_id 1 >"$kamaji/events.jsonl"
sweep
check "first run: starts at the end of the log" '' "$(notes)"
line r1 comment bob 'Can we reuse?' | with_id 2 >>"$kamaji/events.jsonl"
sweep
check "new line: one notification" \
  'notification show Add retry banner to login --body @bob commented: "Can we reuse?" --sound request' \
  "$(notes)"
sweep
check "a line gives one notification: none at the next sweep" '' "$(notes)"

tail -n 1 "$kamaji/events.jsonl" >"$kamaji/events.tmp" && mv "$kamaji/events.tmp" "$kamaji/events.jsonl"
line r3 comment anna Later | with_id 3 >>"$kamaji/events.jsonl"
sweep
check "pruned log: no repeat, new line read" \
  'notification show Add retry banner to login --body @anna commented: "Later" --sound request' \
  "$(notes)"

{
  line r4 todo anna review_requested '.route = {action: "review", notify: true}' | with_id 4
  route 5 review | with_id 5
  start_failed review 'An agent works on the branch' | with_id 6
  submit_failed 'no new session' null | with_id 7
} >>"$kamaji/events.jsonl"
sweep
check "event with a route, its route line, a start-failed and a submit-failed line: three notifications" \
  'notification show Add retry banner to login --body Review agent started --sound request
notification show Add retry banner to login --body Review agent did not start: An agent works on the branch --sound request
notification show Prompt not submitted --body no new session --sound request' \
  "$(notes)"

client "$tmp/t" role mine
jq -n --arg repo "$tmp/t" '{version: 6, key: "app-x", slug: "app", repo: $repo, role: "mine", first_role: "mine",
  prs: [5], max_interval_seconds: 600, session: "s1", ended_prs: []}' >"$kamaji/watches/app-x.json"
mkdir -p "$kamaji/sessions"
jq -n --argjson pid $$ '{version: 6, harness_pid: $pid, harness_gone_at: null}' >"$kamaji/sessions/s1.json"
mkdir -p "$kamaji/forge"
echo '{"version": 6, "status": ["ci-failed", "unaddressed"]}' >"$kamaji/forge/app-x.json"
for _ in $(seq 100); do
  [ "$(client "$tmp/t" debug state | jq -r --arg t "$tmp/t" '.worktrees[$t].works[-1].phase // empty')" = watching ] \
    && break
  sleep 0.1
done
sweep
check "live mine watch" \
  'workspace report-metadata wT --source watch --token watch_role=mine --token watch_phase=watching --token watch_status=unaddressed,ci-failed --clear-token watch_stack --clear-token watch_conflict --clear-token watch_kind --token watch_work=w1 --clear-token watch_child' \
  "$(metadata)"
sweep
check "no change: no herdr call" '' "$(metadata)"

snapshot "wT:$tmp/t" "wO:$tmp/other"
sweep
check "a workspace of another daemon: no write" '' "$(metadata | grep wO)"

repo c
client "$tmp/c" role mine
snapshot "wT:$tmp/t" "wC:$tmp/c"
sweep
rm -rf "$tmp/c"
for _ in $(seq 100); do
  [ -n "$(client "$tmp/t" debug state | jq -r --arg c "$tmp/c" '.worktrees[$c] // empty')" ] \
    || break
  sleep 0.1
done
sweep
check "a workspace in the cache: cleared when its worktree goes away" \
  'workspace report-metadata wC --source watch --clear-token watch_role --clear-token watch_phase --clear-token watch_status --clear-token watch_stack --clear-token watch_conflict --clear-token watch_kind --clear-token watch_work --clear-token watch_child' \
  "$(metadata)"
snapshot "wT:$tmp/t"

mv "$kamaji/watches/app-x.json" "$tmp/app-x.json"
state=$(ls "$kamaji"/worktrees/*.json)
jq '.stage = "done"' "$state" >"$state.tmp" && mv "$state.tmp" "$state"
for _ in $(seq 100); do
  [ "$(client "$tmp/t" debug state | jq -r --arg t "$tmp/t" '.worktrees[$t].works[-1].phase // empty')" = done ] \
    && break
  sleep 0.1
done
sweep
check "ended with done" \
  'workspace report-metadata wT --source watch --token watch_role=mine --token watch_phase=done --clear-token watch_status --clear-token watch_stack --clear-token watch_conflict --clear-token watch_kind --token watch_work=w1 --clear-token watch_child' \
  "$(metadata)"

jq -nc --arg t "$tmp/t" '{result: {snapshot: {workspaces: [
    {workspace_id: "wP", label: "app", worktree: {repo_key: "k", is_linked_worktree: false}},
    {workspace_id: "wT", label: "alpha",
     worktree: {repo_key: "k", is_linked_worktree: true, checkout_path: $t}},
    {workspace_id: "wZ", label: "zeta", worktree: {repo_key: "k", is_linked_worktree: true}}]}}}' \
  >"$tmp/snapshot.json"
: >"$tmp/nc.log"
sweep
check "done own work sorts after work with no role" \
  '{"id":"watch:order","method":"workspace.move_block","params":{"workspace_ids":["wZ","wT"]}}' \
  "$(cat "$tmp/nc.log")"
snapshot "wT:$tmp/t"

: >"$tmp/lockf.log"
../watch.sh startup
for _ in $(seq 20); do [ -s "$tmp/lockf.log" ] || sleep 0.1; done
sweep
check "startup writes all values and clears the old token watch_kind" \
  'workspace report-metadata wT --source watch --token watch_role=mine --token watch_phase=done --clear-token watch_status --clear-token watch_stack --clear-token watch_conflict --clear-token watch_kind --token watch_work=w1 --clear-token watch_child' \
  "$(metadata)"
check "startup starts the follower" "-s -k -t 0 $plugin/watch.lock $(cd .. && pwd)/watch.sh watch" \
  "$(cat "$tmp/lockf.log")"

repo tree
git -C "$tmp/tree" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m one
for name in lead part; do git -C "$tmp/tree" worktree add -q "$tmp/$name" -b "$name"; done
client "$tmp/lead" work
client "$tmp/part" work --parent "$tmp/lead"
jq -nc --arg tmp "$tmp" '{result: {snapshot: {workspaces: [
    {workspace_id: "wP", label: "tree", worktree: {repo_key: "k", is_linked_worktree: false}},
    ({id: "wC", label: "a", name: "part"}, {id: "wL", label: "b", name: "lead"}
      | {workspace_id: .id, label,
         worktree: {repo_key: "k", is_linked_worktree: true, checkout_path: "\($tmp)/\(.name)"}})]}}}' \
  >"$tmp/snapshot.json"
: >"$tmp/nc.log"
sweep
check "a child work gets its id and the child token" \
  'wC --token watch_work=w1.1 --token watch_child=1
wL --token watch_work=w1 --clear-token watch_child' \
  "$(metadata | sed -E 's/.*(w[CL]) .*( --[a-z-]+ watch_work.*)/\1\2/')"
check "a child work moves below its parent" '["wL","wC"]' \
  "$(jq -c .params.workspace_ids "$tmp/nc.log")"
snapshot "wT:$tmp/t"
sweep

repo bad
repo u
client "$tmp/bad" role theirs
client "$tmp/u" role bot
snapshot "wBad:$tmp/bad" "wT:$tmp/t" "wU:$tmp/u"
sweep
check "a herdr error does not stop the sweep" \
  'workspace report-metadata wU --source watch --token watch_role=bot --clear-token watch_phase --clear-token watch_status --clear-token watch_stack --clear-token watch_conflict --clear-token watch_kind --clear-token watch_work --clear-token watch_child' \
  "$(metadata | grep -v wBad)"
sweep
check "a failed write: the next sweep tries again" 1 "$(metadata | grep -c wBad)"

mv "$tmp/snapshot.json" "$tmp/snapshot.off"
sweep
check "no herdr: the written tokens stay" true "$(jq 'has("wU")' "$plugin/tokens.json")"

mv "$tmp/snapshot.off" "$tmp/snapshot.json"
mkdir -p "$tmp/state2/kamaji"
XDG_STATE_HOME=$tmp/state2 ../watch.sh sweep
line r9 comment bob Hi | with_id 1 >"$tmp/state2/kamaji/events.jsonl"
: >"$tmp/herdr.log"
XDG_STATE_HOME=$tmp/state2 ../watch.sh sweep
check "no log at the first sweep: the first lines of a new log are read" 1 "$(notes | wc -l | tr -d ' ')"

mkdir -p "$tmp/state3/kamaji"
XDG_STATE_HOME=$tmp/state3 ../watch.sh watch &
follower=$!
for _ in $(seq 50); do [ -s "$tmp/state3/herdr-kamaji/reader" ] || sleep 0.1; done
rm "$tmp/state3/herdr-kamaji/tokens.json"
line r9 comment bob Again | with_id 1 >"$tmp/state3/kamaji/events.jsonl"
for _ in $(seq 80); do grep -q Again "$tmp/herdr.log" || sleep 0.1; done
kill "$follower"
check "state files removed while the follower runs: the next line gives the notification" 1 \
  "$(grep -c Again "$tmp/herdr.log")"

cat >"$tmp/bin/fake-kamaji" <<'EOF'
#!/bin/sh
echo '{"type": "sidebar", "last_id": 0, "watches": [], "forge_status": {}, "worktrees": {"/r/.wt/x": {"stack": ["a", "b"]}}, "folder_works": [{"path": "/home/dots", "live": true, "role": "mine", "work_kind": "change", "phase": "spec"}]}'
exec sleep 20
EOF
chmod +x "$tmp/bin/fake-kamaji"
folder() { # folder <cwd of the focused pane of workspace wF>
  jq -nc --arg cwd "$1" '{result: {snapshot: {
    workspaces: [{workspace_id: "wF", active_tab_id: "wF:t1"}],
    layouts: [{tab_id: "wF:t1", focused_pane_id: "wF:p1"}],
    panes: [{pane_id: "wF:p1", tab_id: "wF:t1", cwd: $cwd}]}}}' >"$tmp/snapshot.json"
}
folder /elsewhere
: >"$tmp/herdr.log"
mkdir -p "$tmp/state4/kamaji"
XDG_STATE_HOME=$tmp/state4 KAMAJI=$tmp/bin/fake-kamaji ../watch.sh watch &
follower=$!
for _ in $(seq 50); do grep -q '^api snapshot' "$tmp/herdr.log" || sleep 0.1; done
sleep 1
folder /r/.wt/x/src
for _ in $(seq 150); do grep -q 'wF.*watch_stack=1' "$tmp/herdr.log" || sleep 0.1; done
folder /home/dots
for _ in $(seq 150); do grep -q 'wF.*watch_phase=spec' "$tmp/herdr.log" || sleep 0.1; done
kill "$follower"
check "a cd into a stacked worktree shows with no new sidebar line" 1 \
  "$(grep -c 'wF.*watch_stack=1' "$tmp/herdr.log")"
check "follower: a work outside git shows in its folder" 1 "$(grep -c 'wF.*watch_phase=spec' "$tmp/herdr.log")"

# A daemon that restarts closes the socket, and `kamaji follow` then fails at once.
printf '#!/bin/sh\nexit 1\n' >"$tmp/bin/gone-kamaji"
chmod +x "$tmp/bin/gone-kamaji"
mkdir -p "$tmp/state5/kamaji"
XDG_STATE_HOME=$tmp/state5 KAMAJI=$tmp/bin/gone-kamaji ../watch.sh watch 2>"$tmp/follower.err" &
follower=$!
sleep 3
check "kamaji follow that fails at once: the follower lives" alive \
  "$(kill -0 "$follower" 2>/dev/null && echo alive || cat "$tmp/follower.err")"
kill "$follower" 2>/dev/null

# A copy of the plugin that logs each start of the script.
mkdir -p "$tmp/plugin" "$tmp/state6/kamaji"
cp ../sidebar.jq ../order.jq "$tmp/plugin/"
sed 's/^set -u$/set -u; echo start >>"$STARTS"/' ../watch.sh >"$tmp/plugin/watch.sh"
chmod +x "$tmp/plugin/watch.sh"
STARTS=$tmp/starts XDG_STATE_HOME=$tmp/state6 KAMAJI=$tmp/bin/fake-kamaji \
  "$tmp/plugin/watch.sh" watch &
follower=$!
sleep 1
touch "$tmp/plugin/watch.sh"
for _ in $(seq 30); do [ "$(wc -l <"$tmp/starts")" -ge 2 ] || sleep 0.1; done
check "a new watch.sh while the daemon runs: the follower starts it" 2-alive \
  "$(wc -l <"$tmp/starts" | tr -d ' ')-$(kill -0 "$follower" 2>/dev/null && echo alive)"
kill "$follower" 2>/dev/null

# A follower that gets its lines from a pipe. The jq on its PATH logs each call.
mkdir -p "$tmp/count" "$tmp/state7/kamaji"
cat >"$tmp/count/jq" <<EOF
#!/bin/sh
case "\$*" in "-r .type") echo line ;; *) echo pass ;; esac >>"$tmp/jq.log"
exec "$(command -v jq)" "\$@"
EOF
printf '#!/bin/sh\nexec cat "%s/lines"\n' "$tmp" >"$tmp/bin/pipe-kamaji"
chmod +x "$tmp/count/jq" "$tmp/bin/pipe-kamaji"
mkfifo "$tmp/lines"
exec 9<>"$tmp/lines"
# run_pass: one sidebar pass. The follower reads the type of the second line after the pass.
run_pass() {
  : >"$tmp/jq.log"
  : >"$tmp/herdr.log"
  : >"$tmp/nc.log"
  "$tmp/bin/fake-line" >&9
  for _ in $(seq 100); do grep -q '^api snapshot' "$tmp/herdr.log" && break; sleep 0.1; done
  echo '{"type": ""}' >&9
  for _ in $(seq 100); do [ "$(grep -c line "$tmp/jq.log")" -ge 2 ] && break; sleep 0.1; done
}
sed '/^exec sleep/d' "$tmp/bin/fake-kamaji" >"$tmp/bin/fake-line"
chmod +x "$tmp/bin/fake-line"
pass_jq_count() { grep -c pass "$tmp/jq.log"; }
folder /r/.wt/x
PATH="$tmp/count:$PATH" XDG_STATE_HOME=$tmp/state7 KAMAJI=$tmp/bin/pipe-kamaji \
  HERDR_PLUGIN_ROOT=$tmp/plugin ../watch.sh watch 9>&- &
follower=$!
run_pass
check "follower: the first pass writes the tokens" 1 "$(metadata | grep -c 'wF.*watch_stack=1')"
run_pass
check "follower: the pass after a write writes nothing" '' "$(metadata)"
run_pass
check "follower: a pass with the same input starts no jq" 0 "$(pass_jq_count)"

echo '| map_values(.watch_stack = "9")' >>"$tmp/plugin/sidebar.jq"
run_pass
check "follower: a changed rule applies with no new input" 1 "$(metadata | grep -c 'wF.*watch_stack=9')"
cp ../sidebar.jq "$tmp/plugin/"

XDG_STATE_HOME=$tmp/state7 ../watch.sh startup
run_pass
check "follower: startup makes it write the tokens again" 1 \
  "$(metadata | grep -c 'wF.*watch_stack=1')"

jq '.result.snapshot |= (.workspaces[0].workspace_id = "wBad")' "$tmp/snapshot.json" \
  >"$tmp/snapshot.tmp" && mv "$tmp/snapshot.tmp" "$tmp/snapshot.json"
run_pass
run_pass
run_pass
check "follower: each pass tries a failed write again" 1 "$(metadata | grep -c wBad)"

jq -nc '{result: {snapshot: {workspaces: [
    {workspace_id: "wP", label: "app", worktree: {repo_key: "k", is_linked_worktree: false}},
    {workspace_id: "wF", label: "zeta",
     worktree: {repo_key: "k", is_linked_worktree: true, checkout_path: "/r/.wt/x"}},
    {workspace_id: "wA", label: "alpha", worktree: {repo_key: "k", is_linked_worktree: true}}]}}}' \
  >"$tmp/snapshot.json"
run_pass
run_pass
run_pass
check "follower: each pass tries a move again while the order is wrong" '["wA","wF"]' \
  "$(jq -c .params.workspace_ids "$tmp/nc.log")"
kill "$follower"
exec 9>&-

exit "$fail"
