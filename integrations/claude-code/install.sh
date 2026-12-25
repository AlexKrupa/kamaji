#!/usr/bin/env bash
# Usage: integrations/claude-code/install.sh
# Links the skills of the kamaji folder, skills/*/, into ~/.claude/skills/.
# Adds the marketplace integrations/ and installs its kamaji plugin. Prints the status of each entry
# (see README.md, section "Install"). If claude is not on PATH, prints a skip line and does nothing.
# Exit codes: 0 ok or skipped, 1 error or a failed plugin install.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

if ! command -v claude >/dev/null; then
  echo "kamaji: claude not on PATH, skipped"
  exit 0
fi

source "$here/install-lib.sh"

link_skills "$root"

marketplace="$(jq -r .name "$root/integrations/.claude-plugin/marketplace.json")"
add_marketplace "$marketplace" "$root/integrations"
install_plugin "kamaji@$marketplace" "$(cd "$here" && pwd -P)"

print_entries
exit "$failed"
