# shellcheck shell=bash
# The paths and the helpers of `sample` and its step files. Each step runs in a new bash with this
# file. A role is `hub`, `branch`, `stack`, `review`, or `own`: one check target of the test daemon.

sample_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export SAMPLE_ROOT=${SAMPLE_ROOT:-$HOME/.local/share/kamaji-sample}
export SAMPLE_STATE=${SAMPLE_STATE:-$HOME/.local/state/kamaji-sample}
# The daemon hashes the physical path of a worktree, with no symlinks.
mkdir -p "$SAMPLE_ROOT" "$SAMPLE_STATE"
SAMPLE_ROOT=$(cd "$SAMPLE_ROOT" && pwd -P)
SAMPLE_STATE=$(cd "$SAMPLE_STATE" && pwd -P)
repo=$SAMPLE_ROOT/repo
origin=$SAMPLE_ROOT/origin.git
kamaji=$SAMPLE_ROOT/bin/kamaji
forge=$SAMPLE_STATE/forge
review_number=7

# The global git configuration can sign commits with a key that asks for a password, and can start
# an fsmonitor daemon that fails when a step deletes its repo.
export GIT_CONFIG_COUNT=4
export GIT_CONFIG_KEY_0=commit.gpgsign GIT_CONFIG_VALUE_0=false
export GIT_CONFIG_KEY_1=user.name GIT_CONFIG_VALUE_1=Sample
export GIT_CONFIG_KEY_2=user.email GIT_CONFIG_VALUE_2=sample@example.com
export GIT_CONFIG_KEY_3=core.fsmonitor GIT_CONFIG_VALUE_3=false

hash12() { printf %s "$1" | shasum | cut -c1-12; }

worktree_of() { # worktree_of <role>: the hub and the own PRs use the main worktree
  case $1 in
    hub | own) echo "$repo" ;;
    branch | stack | review) echo "$SAMPLE_ROOT/repo-$1" ;;
    *) echo "unknown role: $1" >&2; return 1 ;;
  esac
}

# The keys of src/key.rs. The slug of the folder `repo` is `repo`.
key_of() { # key_of <role>
  local slug=repo
  case $1 in
    hub) echo "$slug" ;;
    own) echo "$slug-own" ;;
    branch | stack) echo "$slug-$(hash12 "$SAMPLE_ROOT/repo-$1")" ;;
    review) echo "$slug-$(hash12 "$SAMPLE_ROOT/repo-review")-review-$review_number" ;;
    *) echo "unknown role: $1" >&2; return 1 ;;
  esac
}

# The files of the fake forge (src/forge/fake.rs).
event() { # event <role> <json>: an event for the next check of the role
  local key
  key=$(key_of "$1") && jq -c . <<<"$2" >>"$forge/$key.jsonl"
}

# The daemon drops a state file that has no `version` of the current format (src/persist.rs). The
# daemon writes the current format to the `format` file at its start.
forge_state() { # forge_state <role> <json>: the forge state, with the status values of the sidebar
  local key version
  key=$(key_of "$1") && version=$(cat "$SAMPLE_STATE/kamaji/format") \
    && jq --argjson version "$version" '. + {version: $version}' <<<"$2" >"$forge/$key.state"
}

check_fail() { # check_fail <role> <count> <text>: the next <count> checks fail with the text
  local key
  key=$(key_of "$1") || return 1
  seq "$2" | sed 's/.*/1/' >"$forge/$key.exit"
  printf '%s\n' "$3" >"$forge/$key.err"
}

job() { # job <id> <json>...: one job status for each status read, the last one stays
  local id=$1
  shift
  printf '%s\n' "$@" | jq -c . >"$forge/job-$id.json"
}

retry() { # retry <id> <json>: the new job of a retry
  jq -c . <<<"$2" >"$forge/retry-$1.json"
}

# The daemon runs git-spice only when the ref refs/spice/data changes.
spice() { # spice <worktree> <jsonl>: the output of the fake git-spice in all worktrees of the repo
  local common object
  common=$(git -C "$1" rev-parse --path-format=absolute --git-common-dir) || return 1
  common=$(cd "$common" && pwd -P) || return 1
  printf '%s\n' "$2" >"$SAMPLE_STATE/spice/spice-$(hash12 "$common").jsonl"
  object=$(printf '%s\n%s\n' "$1" "$2" | git -C "$repo" hash-object -w --stdin) || return 1
  git -C "$repo" update-ref refs/spice/data "$object"
}

change() { # change <number>: the `change` field of git-spice for a PR of the origin
  printf '"change": {"id": "!%s", "url": "https://gitlab.example.com/%s/-/merge_requests/%s"}' "$1" "${origin%.git}" "$1"
}

commit() { # commit <folder> <file> <text>: writes the text to the file and commits it
  printf '%s\n' "$3" >"$1/$2" && git -C "$1" add "$2" && git -C "$1" commit -q -m "$3"
}

origin_commit() { # origin_commit <branch> <file> <text>: a commit of another person in origin
  local clone=$SAMPLE_ROOT/clone
  rm -rf "$clone"
  git clone -q "$origin" "$clone" || return 1
  git -C "$clone" switch -q "$1" 2>/dev/null || git -C "$clone" switch -q -c "$1" || return 1
  commit "$clone" "$2" "$3" && git -C "$clone" push -q origin "$1" || return 1
  rm -rf "$clone"
}

open_branch() { # the branch `feature` in the worktree of the role branch, with PR 5
  git -C "$repo" worktree add -q -b feature "$SAMPLE_ROOT/repo-branch"
  commit "$SAMPLE_ROOT/repo-branch" feature.txt "Add feature"
  spice "$SAMPLE_ROOT/repo-branch" '{"name": "main", "ups": [{"name": "feature"}]}
{"name": "feature", "current": true, "down": {"name": "main"}, '"$(change 5)"'}'
  (cd "$SAMPLE_ROOT/repo-branch" && "$kamaji" role mine)
}

wait_until() { # wait_until <what> <command>...: runs the command until it succeeds, 15 seconds
  local what=$1
  shift
  for _ in $(seq 75); do
    if "$@"; then return 0; fi
    sleep 0.2
  done
  echo "timeout: $what" >&2
  return 1
}

watch_gone() { # watch_gone <role>: the test daemon has no watch of the role
  (cd "$repo" && "$kamaji" debug state) \
    | jq -e --arg key "$(key_of "$1")" '.watches | has($key) | not' >/dev/null
}

settle() { # waits until the daemon takes all event files of the fake forge
  local left file
  for _ in $(seq 30); do
    left=$(for file in "$forge"/*.jsonl; do
      if [ -s "$file" ]; then basename "$file" .jsonl; fi
    done)
    [ -n "$left" ] || return 0
    sleep 0.5
  done
  echo "events not taken: $(tr '\n' ' ' <<<"$left" | sed 's/ $//')" >&2
  return 1
}

# The agent loop runs in the root pane of the workspace. With SAMPLE_NO_MUX=1, or in the
# main worktree, which has the pane of `sample ui`, it runs in the background. The files
# $SAMPLE_STATE/agents/<role>.<name> keep the multiplexer workspace, the pane, and the loop PID.
agents=$SAMPLE_STATE/agents
mux=$sample_dir/../bin/mux.sh

agent_open() { # agent_open <role>: opens the workspace in the multiplexer
  local branch opened workspace pane
  if [ "${SAMPLE_NO_MUX:-}" = 1 ] || [ "$(worktree_of "$1")" = "$repo" ] \
    || [ -s "$agents/$1.pane" ]; then
    return 0
  fi
  branch=$(git -C "$(worktree_of "$1")" symbolic-ref --short HEAD) || return 1
  opened=$("$sample_dir/../skills/work/worktree.sh" "$branch" --repo "$repo") || return 1
  workspace=$(jq -r .workspace_id <<<"$opened")
  pane=$(jq -r .root_pane_id <<<"$opened")
  # A workspace that was open gives no root pane.
  if [ -z "$pane" ]; then
    pane=$("$mux" workspace-first-pane "$workspace") || return 1
  fi
  [ -n "$pane" ] || { echo "no pane in the workspace $workspace" >&2; return 1; }
  echo "$workspace" >"$agents/$1.workspace"
  echo "$pane" >"$agents/$1.pane"
}

agent_run() { # agent_run <role> [<watch argument>...]: starts the loop, waits for its watch
  local role=$1 key
  shift
  key=$(key_of "$role") || return 1
  rm -f "$agents/$role.pid"
  if [ -s "$agents/$role.pane" ]; then
    "$mux" pane-run "$(cat "$agents/$role.pane")" "$(printf '%q ' env SAMPLE_ROOT="$SAMPLE_ROOT" \
      SAMPLE_STATE="$SAMPLE_STATE" "$sample_dir/agent-loop" "$(worktree_of "$role")" \
      "$agents/$role.pid" "$@")"
  else
    nohup "$sample_dir/agent-loop" "$(worktree_of "$role")" "$agents/$role.pid" "$@" \
      >>"$agents/$role.log" 2>&1 </dev/null &
  fi
  wait_until "the watch $key of the loop of $role" agent_live "$role"
}

agent_live() { # agent_live <role>: the watch of the role has the session of its loop
  local pid key
  pid=$(cat "$agents/$1.pid" 2>/dev/null) && key=$(key_of "$1") || return 1
  [ "$(cd "$repo" && "$kamaji" debug state \
    | jq -r --arg key "$key" '.watches[$key].session // empty')" = "$pid" ]
}

agent_stop() { # agent_stop <role>: ends the agent session, the workspace stays
  local pid
  pid=$(cat "$agents/$1.pid" 2>/dev/null) || return 0
  pkill -P "$pid" 2>/dev/null || true
  kill "$pid" 2>/dev/null || true
  rm -f "$agents/$1.pid"
}

agent_close() { # agent_close <role>: ends the agent session and closes the workspace
  agent_stop "$1"
  # The workspace can be gone: you closed it, or the multiplexer started again.
  if [ -s "$agents/$1.workspace" ]; then
    "$mux" workspace-close "$(cat "$agents/$1.workspace")" >/dev/null 2>&1 || true
  fi
  rm -f "$agents/$1.workspace" "$agents/$1.pane"
}

agent() { # agent open|start|stop|close <role>
  mkdir -p "$agents"
  case $1 in
    open) agent_open "$2" ;;
    start)
      agent_open "$2" || return 1
      case $2 in
        review) agent_run "$2" --review --pr "$review_number" ;;
        *) agent_run "$2" ;;
      esac
      ;;
    stop) agent_stop "$2" ;;
    close) agent_close "$2" ;;
    *) echo "unknown agent action: $1" >&2; return 1 ;;
  esac
}

close_agents() { # ends all agent sessions and closes their workspaces
  local file
  for file in "$agents"/*.pid "$agents"/*.workspace; do
    [ -e "$file" ] || continue
    agent_close "$(basename "${file%.*}")"
  done
}
