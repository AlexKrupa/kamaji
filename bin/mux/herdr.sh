#!/bin/bash
# Usage: herdr.sh <operation> [arguments]
# The herdr backend of bin/mux.sh, with the same operations, output and exit codes.
# Exit codes: 0 ok, 1 error (stderr has the herdr error message), 5 the pane is busy, 6 the agent is
# not ready
set -uo pipefail

die() { echo "mux/herdr: $1" >&2; exit 1; }

# herdr prints an error as JSON on stderr: {"error": {"code", "message"}}. The callers get only the
# message and the exit code of the operation.
# No temp file: the nono policy of start-claude passes no PATH, so only bash builtins and herdr work.
run() {
  local errors code message
  { errors=$(herdr "$@" 2>&1 >&3 3>&-); } 3>&1 && return 0
  code=$(jq -r '.error.code? // empty' <<<"$errors" 2>/dev/null)
  message=$(jq -r '.error.message? // empty' <<<"$errors" 2>/dev/null)
  [[ -n $message ]] || message=${code:-$errors}
  echo "$message" >&2
  case $code in
    agent_pane_busy) exit 5 ;;
    agent_not_ready) exit 6 ;;
    agent_prompt_stalled) exit 7 ;;
    *) exit 1 ;;
  esac
}

query() {
  local filter=$1 json
  shift
  json=$(run "$@") || exit $?
  jq -r "$filter" <<<"$json" || exit 1
}

call() { run "$@" >/dev/null; }

tsv='map(. // "" | tostring | gsub("[\t\r\n]"; " ")) | join("\t")'

operation=${1:-}
shift
case $operation in
  pane-current)
    if [[ -n ${MUX_PANE:-} ]]; then printf '%s\n' "$MUX_PANE"; exit 0; fi
    query '.result.pane.pane_id' pane current --current
    ;;
  repo-pane)
    panes=$(run pane list) || exit $?
    pane=$(jq -r --arg folder "$1" 'first(.result.panes[]
      | select([.cwd, .foreground_cwd] | map(strings)
        | any(. == $folder or startswith($folder + "/")))
      | .pane_id) // empty' <<<"$panes") || exit 1
    [[ -n $pane ]] || exit 1
    printf '%s\n' "$pane"
    ;;
  pane-cwd) query '.result.pane | .foreground_cwd // .cwd' pane get "$1" ;;
  tab-split) exec "${BASH_SOURCE[0]%/*}/herdr-tab-split.sh" "$@" ;;
  pane-run) call pane run "$1" "$2" ;;
  pane-send)
    # Not `pane run`: it sends the text as a bracketed paste, and a TUI can treat a paste apart
    # from typed keys.
    call pane send-text "$1" "$2"
    call pane send-keys "$1" enter
    ;;
  pane-read) run agent read "$1" --source recent --lines "$2" ;;
  pane-zoom)
    case $2 in
      on | off) call pane zoom "$1" "--$2" ;;
      *) die "pane-zoom needs on or off, not '$2'" ;;
    esac
    ;;
  workspace-first-pane) query '.result.panes[0].pane_id' pane list --workspace "$1" ;;
  workspace-label) query '.result.workspace.label' workspace get "$1" ;;
  workspace-rename) call workspace rename "$1" "$2" ;;
  workspace-close) call workspace close "$1" ;;
  worktree-list)
    query ".result.worktrees[] | select(.is_prunable | not)
      | [.branch, .path, .open_workspace_id] | $tsv" worktree list --cwd "$1"
    ;;
  worktree-open)
    query "[.result.workspace.workspace_id, .result.root_pane.pane_id] | $tsv" \
      worktree open --cwd "$1" --path "$2" --no-focus
    ;;
  worktree-create)
    fields="[.result.worktree.path, .result.workspace.workspace_id, .result.root_pane.pane_id]"
    query "$fields | $tsv" worktree create --cwd "$1" --branch "$2" --no-focus
    ;;
  agent-harness) query '.result.agent.agent // empty' agent get "$1" ;;
  agent-session) query '.result.agent.agent_session.value // empty' agent get "$1" ;;
  agent-start)
    pane=$1 name=$2 harness=$3
    shift 3
    [[ ${1:-} == -- ]] || die "usage: agent-start <pane> <name> <harness> -- <agent arguments>"
    shift
    call agent start "$name" --kind "$harness" --pane "$pane" -- "$@"
    ;;
  agent-wait) call agent wait "$1" --until idle --until "done" --timeout 600000 ;;
  # No --wait: a prompt that makes no working state gives agent_prompt_stalled.
  agent-prompt) call agent prompt "$1" "$2" ;;
  agent-submit)
    # herdr sends Enter 300 ms after the text and does not check it. On a busy machine, the agent
    # can miss that Enter, and the text stays in its input box.
    code=0
    error=$( (call agent prompt "$1" "$2" --wait --until working --until blocked --timeout 10000) \
      2>&1) || code=$?
    if ((code != 7)); then
      [[ -z $error ]] || printf '%s\n' "$error" >&2
      exit "$code"
    fi
    call agent send-keys "$1" enter
    (call agent wait "$1" --until working --until blocked --timeout 5000) 2>/dev/null \
      || die "the agent in $1 did not start a turn after a second Enter"
    ;;
  agent-list)
    query ".result.agents[] | [.pane_id, .agent_status, .cwd, .terminal_title_stripped] | $tsv" \
      agent list
    ;;
  notify) call notification show "$1" --body "$2" --sound request ;;
  *) die "unknown operation: $operation" ;;
esac
