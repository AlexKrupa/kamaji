#!/usr/bin/env bash
# Usage: agent.sh harness
#        agent.sh clear <title>
#        agent.sh effort <level>
#        agent.sh rename <title>
#        agent.sh start-args <title> [--model <model>] [--effort <level>]
#        agent.sh skill <name> [<args>...]
# Prints the Claude Code text of one agent action. Writes nothing.
# - harness: the harness name, as herdr reports it.
# - clear, effort, rename: the slash command, one line.
# - skill: the prompt that runs the skill with the arguments, one line.
# - start-args: the claude arguments, one on each line: --name, <title>, then the given flags and
#   values in the given order.
# Exit codes: 0 ok, 2 usage error, 3 the agent has no such action.
set -euo pipefail

usage() {
  echo "claude-code: usage: agent.sh harness | clear <title> | effort <level> | rename <title> |" \
    "start-args <title> [--model <model>] [--effort <level>] | skill <name> [<args>...]" >&2
  exit 2
}

(($#)) || usage
action=$1
shift
case $action in
  harness)
    (($# == 0)) || usage
    echo claude
    ;;
  clear | effort | rename)
    [[ $# -eq 1 && -n $1 ]] || usage
    printf '/%s %s\n' "$action" "$1"
    ;;
  start-args)
    [[ $# -ge 1 && -n $1 ]] || usage
    args=(--name "$1")
    shift
    while (($#)); do
      [[ ($1 == --model || $1 == --effort) && $# -ge 2 && -n $2 ]] || usage
      args+=("$1" "$2")
      shift 2
    done
    printf '%s\n' "${args[@]}"
    ;;
  skill)
    [[ $# -ge 1 && -n $1 ]] || usage
    echo "/$*"
    ;;
  *)
    echo "claude-code: no $action action" >&2
    exit 3
    ;;
esac
