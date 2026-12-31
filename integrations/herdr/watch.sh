#!/usr/bin/env bash
# The notifications, the sidebar values, and the worktree order of the daemon `kamaji`. This file
# only reads the lines of `kamaji follow` and makes the herdr calls. The decisions are in
# sidebar.jq, order.jq, and the notify.jq that the Rex watch pane also uses.
#
# Usage: watch.sh sweep     one pass: the lines after the last id, then exit
#        watch.sh watch     follow the daemon, and connect again when it closes the socket
#        watch.sh ensure    start a detached follower unless one runs
#        watch.sh startup   forget the written tokens, then ensure
#
# `kamaji follow` sends the sidebar state first: the watches with their live state, the status
# values of each agent, the state of each worktree by path, and the works outside git. Then one line
# for each new event log line and each sidebar change. Each event log line has an id.
# State of the plugin, in ${XDG_STATE_HOME:-~/.local/state}/herdr-kamaji/:
#   reader         the id of the last event log line read
#   tokens.json    the tokens written to each workspace
#   follower       touched when the follower starts: a newer watch.sh makes it start again

set -u

root=${HERDR_PLUGIN_ROOT:-$(cd "$(dirname "$0")" && pwd)}
state_home=${XDG_STATE_HOME:-$HOME/.local/state}
state_dir=$state_home/herdr-kamaji
notify_dir=$root/../../lib/notify
kamaji=${KAMAJI:-$HOME/.local/bin/kamaji}

mkdir -p "$state_dir"

last_id() {
  local id
  id=$(cat "$state_dir/reader" 2>/dev/null)
  [[ $id =~ ^[0-9]+$ ]] && echo "$id"
}

# in: the new log lines. out: the groups in log order. A group is one stopped line, one start-failed
# line, one submit-failed line, or the events of one PR in one forge round. The route lines are in no
# group.
GROUPS_PROGRAM='
  to_entries
  | [.[] | select(.value.type | IN("stopped", "start-failed", "submit-failed")) | {index: .key, lines: [.value]}]
    + ([.[] | select(.value.type == "event")]
      | group_by([.value.round, .value.event.number])
      | map({index: .[0].key, lines: map(.value)}))
  | sort_by(.index) | .[].lines'

notify() { # notify <log line>...
  local group note
  printf '%s\n' "$@" | jq -sc "$GROUPS_PROGRAM" | while IFS= read -r group; do
    note=$(jq -c -f "$notify_dir/notify.jq" <<<"$group") || continue
    [ -n "$note" ] || continue
    herdr notification show "$(jq -r .title <<<"$note")" --body "$(jq -r .body <<<"$note")" \
      --sound "$(jq -r .sound <<<"$note")" >/dev/null 2>&1
  done
}

# An empty value clears the token. A follower before `watch_role` wrote `watch_kind`.
NO_TOKENS='{"watch_role": "", "watch_phase": "", "watch_status": "", "watch_stack": "",
  "watch_conflict": "", "watch_kind": "", "watch_work": "", "watch_child": ""}'

meta() { # meta <workspace id> <tokens json>
  local id=$1 arg args=()
  while IFS= read -r arg; do
    args+=("$arg")
  done < <(jq -r 'to_entries[]
    | if .value != "" then "--token", "\(.key)=\(.value)" else "--clear-token", .key end' <<<"$2")
  herdr workspace report-metadata "$id" --source watch "${args[@]}" >/dev/null 2>&1
}

# The herdr CLI has no command for workspace.move_block.
move_block() { # move_block <params json>
  jq -nc --argjson params "$1" '{id: "watch:order", method: "workspace.move_block", params: $params}' \
    | nc -U -w 2 "${HERDR_SOCKET_PATH:-$HOME/.config/herdr/herdr.sock}" >/dev/null 2>&1
}

FOLDERS_PROGRAM='
  .result.snapshot as $s
  | [$s.workspaces[] | . as $w
      | {key: .workspace_id, value: (.worktree.checkout_path // (
          [$s.layouts[]? | select(.tab_id == $w.active_tab_id)][0].focused_pane_id as $pane
          | [$s.panes[]? | select(.pane_id == $pane)][0].cwd))}]
  | map(select(.value)) | from_entries'

# The linked worktrees with an open repo row: order.jq sorts only these.
GROUP_KEYS_PROGRAM='
  .result.snapshot.workspaces
  | [.[] | select(.worktree.is_linked_worktree == false) | .worktree.repo_key] as $repos
  | map(select(.worktree.is_linked_worktree and (.worktree.repo_key | IN($repos[])))
    | {key: .workspace_id, value: .worktree.repo_key})
  | from_entries'

# Writes the tokens that changed since the last write, for the workspaces that herdr has. A follower
# of another daemon writes the other workspaces, so this one writes only the workspaces of its
# daemon and of its own cache. A pass with the input of the last settled pass does nothing.
sidebar() { # sidebar <sidebar line>
  local snapshot ids folders groups id desired changes value moves params input written=''
  snapshot=$(herdr api snapshot 2>/dev/null)
  # With the tokens and the rules, because they can change while a follower runs.
  input=$snapshot$1$(<"$state_dir/tokens.json")$(<"$root/sidebar.jq")$(<"$root/order.jq")
  [[ $input != "$settled_input" ]] || return 0
  ids=$(jq -c '[.result.snapshot.workspaces[].workspace_id]' <<<"$snapshot" 2>/dev/null)
  [ -n "$ids" ] || return 0
  folders=$(jq -c "$FOLDERS_PROGRAM" <<<"$snapshot" 2>/dev/null) || folders='{}'
  groups=$(jq -c "$GROUP_KEYS_PROGRAM" <<<"$snapshot" 2>/dev/null) || groups='{}'
  desired=$(jq -c --argjson folders "$folders" --argjson groups "$groups" '{worktrees, folder_works, status_order,
      folders: $folders, groups: $groups,
      watches: [.forge_status as $status | .watches[] | . + {forge_status: ($status[.key] // [])}]}' <<<"$1" \
    | jq -c -f "$root/sidebar.jq") || return 0
  changes=$(jq -r --argjson ids "$ids" --argjson none "$NO_TOKENS" \
    --slurpfile cache "$state_dir/tokens.json" '
    . as $desired | $cache[0] as $cache
    | $ids[]
    | select($desired[.] or $cache[.])
    | ($none + ($desired[.] // {})) as $value
    | select($value != $cache[.])
    | "\(.)\t\($value | tojson)"' <<<"$desired")
  while IFS=$'\t' read -r id value; do
    [ -n "$id" ] || continue
    if meta "$id" "$value"; then
      written+=$(jq -nc --arg id "$id" --argjson value "$value" '{($id): $value}')$'\n'
    fi
  done <<<"$changes"
  printf '%s' "$written" | jq -sc --argjson ids "$ids" --slurpfile cache "$state_dir/tokens.json" \
    '($cache[0] | with_entries(select(.key | IN($ids[])))) + (add // {})' \
    >"$state_dir/tokens.tmp" && mv "$state_dir/tokens.tmp" "$state_dir/tokens.json"
  moves=$(jq -c --argjson tokens "$desired" \
    '{workspaces: .result.snapshot.workspaces, tokens: $tokens}' <<<"$snapshot" \
    | jq -c -f "$root/order.jq" | jq -c '.[]')
  while IFS= read -r params; do
    [ -n "$params" ] || continue
    move_block "$params"
  done <<<"$moves"
  if [ -z "$changes$moves" ]; then settled_input=$input; fi
}

# The first run starts at the end of the log, at the id of the first sidebar line. The id is saved
# before the notifications: a crash can lose a notification, but never sends one two times.
handle() { # handle <line>...
  local line events=() sidebar_line='' id
  for line in "$@"; do
    case $(jq -r .type <<<"$line" 2>/dev/null) in
      sidebar) sidebar_line=$line ;;
      '') ;;
      *) events+=("$line") ;;
    esac
  done
  [ -s "$state_dir/tokens.json" ] || echo '{}' >"$state_dir/tokens.json"
  if [ -z "$(last_id)" ] && [ -n "$sidebar_line" ]; then
    jq -r '.last_id // 0' <<<"$sidebar_line" >"$state_dir/reader"
  fi
  if ((${#events[@]})); then
    id=$(printf '%s\n' "${events[@]}" | jq -s 'map(.id // 0) | max')
    if ((id > $(last_id || echo 0))); then echo "$id" >"$state_dir/reader"; fi
    notify "${events[@]}"
  fi
  if [ -n "$sidebar_line" ]; then
    last_sidebar=$sidebar_line
    sidebar_at=$SECONDS
    sidebar "$sidebar_line"
  fi
}

# The daemon sends no line for a new workspace or a `cd`: `pass` writes the last line again.
last_sidebar=''
sidebar_at=0
# The input of the last pass that had no token to write and no block to move.
settled_input=''

# With --once, the pass ends at the first pause after the first line, else when the daemon closes
# the socket or watch.sh changes. Not a coproc: bash unsets the coproc variables when the process
# exits, and `kamaji follow` exits at once while the daemon restarts.
pass() { # pass [--once]
  local batch=() line got=0 status id fd pid args=(follow)
  if id=$(last_id); then args+=(--after "$id"); fi
  exec {fd}< <(exec "$kamaji" "${args[@]}" 2>/dev/null)
  pid=$!
  while :; do
    IFS= read -r -t 0.5 line <&"$fd"
    status=$?
    if ((status == 0)); then
      batch+=("$line")
      got=1
      continue
    fi
    if ((${#batch[@]})); then handle "${batch[@]}"; batch=(); fi
    if [ -n "$last_sidebar" ] && ((SECONDS - sidebar_at >= 10)); then
      sidebar_at=$SECONDS
      sidebar "$last_sidebar"
    fi
    if ((status <= 128)); then break; fi
    if [ "${1:-}" = --once ]; then
      if ((got)); then break; fi
    elif [ "$root/watch.sh" -nt "$state_dir/follower" ]; then
      break
    fi
  done
  exec {fd}<&-
  kill "$pid" 2>/dev/null
  wait "$pid" 2>/dev/null
}

sweep() {
  pass --once
}

# Bash keeps the functions that it read at the start, so a new watch.sh needs a new process. The
# exec keeps the pid, and with it the lock of lockf.
watch() {
  touch "$state_dir/follower"
  while :; do
    pass
    if [ "$root/watch.sh" -nt "$state_dir/follower" ]; then exec "$root/watch.sh" watch; fi
    sleep 1
  done
}

# The follower holds the lock while it lives, so a second `ensure` fails at once.
ensure() {
  nohup lockf -s -k -t 0 "$state_dir/watch.lock" "$root/watch.sh" watch >/dev/null 2>&1 &
}

case ${1:-} in
  sweep) sweep ;;
  watch) watch ;;
  ensure) ensure ;;
  # A new herdr server has no tokens. A follower from before it keeps its cache, so the next
  # sweep must write all values again.
  startup) echo '{}' >"$state_dir/tokens.json"; ensure ;;
  *) printf 'usage: %s sweep|watch|ensure|startup\n' "${0##*/}" >&2; exit 2 ;;
esac
