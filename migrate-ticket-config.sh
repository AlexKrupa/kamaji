#!/usr/bin/env bash
# One-off move of the ticket config to the project file of watchd. Run it one time on each computer.
# Safe to run again.
#
# For each repo of the managed set of the daemon (`repos.json` in its state folder):
# - The git config key `watchd.ticketUrl` of the repo becomes `url` under `[ticket]` in
#   `.watchd.toml` of the main checkout, with `{key}` changed to `{id}`. The other keys of the file
#   stay. The script removes the git key and prints `changed: <repo>`.
# - A bare repo has no project file. The script keeps its git key and prints `bare: <repo>: <url>`.
#   Move that url by hand.
# - Each line of `CLAUDE.md` or `AGENTS.md` in the main checkout that names a placeholder id gives
#   `placeholder: <file>: <line>`. Move that id by hand to `placeholder` under `[ticket]`.
#
# A repo with `watchd.stateHome` has its own managed set. Move its git key by hand.
#
# Usage: migrate-ticket-config.sh
set -euo pipefail

repos=${XDG_STATE_HOME:-$HOME/.local/state}/watchd/repos.json
[[ -f $repos ]] || exit 0

# set_ticket_url <file> <url>: the url goes on the line after `[ticket]`, in place of an old url.
set_ticket_url() {
  local file=$1 url=$2 line
  url=${url//\\/\\\\}
  line="url = \"${url//\"/\\\"}\""
  touch "$file"
  awk -v line="$line" '
    /^\[/ {
      in_ticket = $0 ~ /^\[ticket\][[:space:]]*(#.*)?$/
      print
      if (in_ticket && !done) { print line; done = 1 }
      next
    }
    in_ticket && /^[[:space:]]*url[[:space:]]*=/ { next }
    { print }
    END {
      if (!done) {
        if (NR > 0) print ""
        print "[ticket]"
        print line
      }
    }' "$file" >"$file.tmp"
  mv "$file.tmp" "$file"
}

placeholders=()
while IFS= read -r repo; do
  [[ -d $repo ]] || continue
  common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || continue
  main=$(dirname "$common")
  url=$(git -C "$repo" config --local --get watchd.ticketUrl || true)
  if [[ -n $url && $(git -C "$common" config --bool core.bare) == true ]]; then
    echo "bare: $repo: $url"
  elif [[ -n $url ]]; then
    set_ticket_url "$main/.watchd.toml" "${url//\{key\}/\{id\}}"
    git -C "$repo" config --local --unset-all watchd.ticketUrl
    echo "changed: $repo"
  fi
  for file in "$main/CLAUDE.md" "$main/AGENTS.md"; do
    [[ -f $file ]] || continue
    while IFS= read -r line; do
      placeholders+=("placeholder: $file: $line")
    done < <(grep -i 'placeholder' "$file" | grep -E '\b[A-Z][A-Z0-9]*-[0-9]+\b' || true)
  done
done < <(jq -r '.repos[]' "$repos")
if ((${#placeholders[@]})); then printf '%s\n' "${placeholders[@]}"; fi
