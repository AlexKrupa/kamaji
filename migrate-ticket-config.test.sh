#!/usr/bin/env bash
# Checks migrate-ticket-config.sh with temporary repos and a temporary state folder.
set -u

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

export XDG_STATE_HOME=$tmp/state GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
mkdir -p "$XDG_STATE_HOME/watchd"
for name in new routes ticket instructions; do git init -q "$tmp/$name"; done
git init -q --bare "$tmp/bare.git"
mkdir "$tmp/plain"
jq -n --arg tmp "$tmp" '{version: 5,
  repos: ["new", "routes", "ticket", "instructions", "gone", "bare.git", "plain"]
  | map("\($tmp)/\(.)")}' >"$XDG_STATE_HOME/watchd/repos.json"
for name in new routes ticket bare.git; do
  git -C "$tmp/$name" config --local watchd.ticketUrl 'https://t/{key}'
done
printf '[routes.review]\nskill = "rev"\n' >"$tmp/routes/.watchd.toml"
printf '[ticket]\nplaceholder = "ABC-0"\nurl = "https://old/{id}"\n\n[routes.bump]\nnotify = false\n' \
  >"$tmp/ticket/.watchd.toml"
printf '# App\n\nPlaceholder ticket id: ABC-0\n' >"$tmp/instructions/CLAUDE.md"

out=$("$here/migrate-ticket-config.sh" 2>&1)
code=$?

check "exit 0" 0 "$code"
check "output: the changed repos and the bare repo, then the instruction files with a placeholder id" \
  "changed: $tmp/new
changed: $tmp/routes
changed: $tmp/ticket
bare: $tmp/bare.git: https://t/{key}
placeholder: $tmp/instructions/CLAUDE.md: Placeholder ticket id: ABC-0" "$out"
check "no file: a new file with the ticket table" \
  '[ticket]
url = "https://t/{id}"' "$(cat "$tmp/new/.watchd.toml")"
check "a file with other tables: they stay, the ticket table follows" \
  '[routes.review]
skill = "rev"

[ticket]
url = "https://t/{id}"' "$(cat "$tmp/routes/.watchd.toml")"
check "a file with a ticket table: the url replaces the old url, the other keys stay" \
  '[ticket]
url = "https://t/{id}"
placeholder = "ABC-0"

[routes.bump]
notify = false' "$(cat "$tmp/ticket/.watchd.toml")"
check "the git key is gone" "" \
  "$(for name in new routes ticket; do git -C "$tmp/$name" config --get watchd.ticketUrl; done)"
check "a repo with no git key gets no file" no \
  "$([ -e "$tmp/instructions/.watchd.toml" ] && echo yes || echo no)"
check "a bare repo keeps its git key and gets no file" "https://t/{key} no" \
  "$(git -C "$tmp/bare.git" config --get watchd.ticketUrl) $([ -e "$tmp/.watchd.toml" ] && echo yes || echo no)"

again=$("$here/migrate-ticket-config.sh" 2>&1)
check "a second run changes nothing" \
  "bare: $tmp/bare.git: https://t/{key}
placeholder: $tmp/instructions/CLAUDE.md: Placeholder ticket id: ABC-0" "$again"

rm "$XDG_STATE_HOME/watchd/repos.json"
check "no managed repos: no output" "" "$("$here/migrate-ticket-config.sh" 2>&1)"

exit $fail
