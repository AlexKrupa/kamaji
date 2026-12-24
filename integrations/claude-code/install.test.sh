#!/usr/bin/env bash
set -u

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

# The fake claude answers `plugin list --json` from $FIXTURE and logs the other calls. An install
# copies the source folder over the install path, except with FAKE_STALE set. With FAKE_FAIL set,
# an install fails.
mkdir -p "$tmp/bin"
cat >"$tmp/bin/claude" <<'FAKE'
#!/usr/bin/env bash
if [ "$1 $2 $3" = "plugin list --json" ]; then cat "$FIXTURE"; exit 0; fi
echo "$*" >>"$FAKE_LOG"
if [ "$1 $2" = "plugin install" ]; then
  [ -z "${FAKE_FAIL-}" ] || exit 1
  [ -n "${FAKE_STALE-}" ] || { rm -rf "$COPY" && cp -R "$SOURCE" "$COPY"; }
  jq -n --arg path "$COPY" '[{id: "watchd@agents", scope: "user", installPath: $path}]' >"$FIXTURE"
fi
FAKE
chmod +x "$tmp/bin/claude"

export CLAUDE_CONFIG_DIR="$tmp/config" FIXTURE="$tmp/fixture.json" FAKE_LOG="$tmp/calls.log"
export SOURCE="$here" COPY="$tmp/cache/watchd"
export PATH="$tmp/bin:$PATH"
skills="$CLAUDE_CONFIG_DIR/skills"
mkdir -p "$tmp/cache"
echo '[]' >"$FIXTURE"

run() {
  : >"$FAKE_LOG"
  out=$("$here/install.sh" 2>&1); code=$?
}

plugin_line() { grep '^plugins/' <<<"$out" | tr -s ' '; }

run
check "first run: exit 0" 0 "$code"
check "first run: adds the marketplace and installs the plugin" \
  "plugin marketplace add $root/integrations --scope user
plugin install watchd@agents --scope user" "$(cat "$FAKE_LOG")"
check "first run: NEW plugin" "plugins/watchd@agents NEW" "$(plugin_line)"
check "first run: links a skill" "$root/skills/watchd/" "$(readlink "$skills/watchd")"
check "first run: links a workflow skill with no group folder" "$root/skills/workflow/refine/" \
  "$(readlink "$skills/refine")"
check "first run: no link of the group folder" no \
  "$([ -L "$skills/workflow" ] && echo yes || echo no)"

run
check "second run: exit 0" 0 "$code"
check "second run: no new or changed entry" "" "$(grep -E ' (NEW|relinked|removed) ' <<<"$out")"
check "second run: no install" "" "$(grep '^plugin \(un\)\?install' "$FAKE_LOG")"

ln -sfn "$root/skills/refine/" "$skills/refine"
ln -s "$root/skills/missing/" "$skills/missing"
ln -s "$tmp/other/" "$skills/other"
rm "$skills/work" && mkdir "$skills/work"
run
check "a link to an old place in the folder: relinked" "$root/skills/workflow/refine/" \
  "$(readlink "$skills/refine")"
check "a link into the folder with no source: removed" no \
  "$([ -L "$skills/missing" ] && echo yes || echo no)"
check "a link to another place: stays" "$tmp/other/" "$(readlink "$skills/other")"
check "a skill folder of the user with the same name: local" "skills/work local" \
  "$(grep '^skills/work ' <<<"$out" | tr -s ' ' | sed 's/ $//')"

echo '{"hooks":{"old":[]}}' >"$COPY/hooks/hooks.json"
run
check "a copy that differs from the source: exit 0" 0 "$code"
check "a copy that differs from the source: one reinstall" \
  $'plugin uninstall watchd@agents --scope user\nplugin install watchd@agents --scope user' \
  "$(grep '^plugin \(un\)\?install' "$FAKE_LOG")"

echo '{"hooks":{"old":[]}}' >"$COPY/hooks/hooks.json"
FAKE_STALE=1 run
check "a reinstall that does not fix the copy: exit 1" 1 "$code"
check "a reinstall that does not fix the copy: STALE line" "plugins/watchd@agents STALE -> $COPY" \
  "$(plugin_line)"

echo '[]' >"$FIXTURE"
FAKE_FAIL=1 run
check "a failed install: exit 1" 1 "$code"
check "a failed install: FAILED line" "plugins/watchd@agents FAILED" \
  "$(plugin_line | sed 's/ $//')"

exit $fail
