# shellcheck shell=bash
# Sourced. Finds the integration of a multiplexer pane, or the only integration. Writes nothing.
# - harness <pane>: prints the harness of the agent in <pane>. If the pane has no agent, prints an
#   error and returns 1.
# - agent_adapter <harness>: prints the path of the <integrations>/*/agent.sh whose `harness` output
#   is <harness>. <integrations> is $AGENT_INTEGRATIONS, else integrations/ of the kamaji folder.
#   If no adapter matches, prints an error and returns 1.
# - agent_default_harness: prints the harness of the only <integrations>/*/agent.sh. With 0 or 2 or
#   more adapters, prints an error that asks for --harness and returns 1.
# Errors go to stderr, with the name of the caller script.

agent_lib_error() {
  local caller=${0##*/}
  echo "${caller%.sh}: $1" >&2
}

harness() {
  local name
  name=$("$(dirname "${BASH_SOURCE[0]}")/mux.sh" agent-harness "$1") || return 1
  if [[ -n $name ]]; then
    printf '%s\n' "$name"
  else
    agent_lib_error "no agent in pane $1"
    return 1
  fi
}

agent_integrations() {
  local core
  core=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
  printf '%s\n' "${AGENT_INTEGRATIONS:-$core/integrations}"
}

agent_adapter() {
  local integrations adapter
  integrations=$(agent_integrations)
  for adapter in "$integrations"/*/agent.sh; do
    if [[ -x $adapter && $("$adapter" harness) == "$1" ]]; then
      printf '%s\n' "$adapter"
      return 0
    fi
  done
  agent_lib_error "no integration for harness '$1'"
  return 1
}

agent_default_harness() {
  local integrations adapter adapters=()
  integrations=$(agent_integrations)
  for adapter in "$integrations"/*/agent.sh; do
    if [[ -x $adapter ]]; then adapters+=("$adapter"); fi
  done
  if ((${#adapters[@]} == 1)); then
    "${adapters[0]}" harness
  else
    agent_lib_error "${#adapters[@]} integrations in $integrations: give the harness with --harness"
    return 1
  fi
}
