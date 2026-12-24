#!/usr/bin/env bash
# Checks artifacts-root.sh with a real git repo and a fake watchd.
set -u

script="$(cd "$(dirname "$0")" && pwd)/artifacts-root.sh"
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

export HOME="$tmp/home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
unset WATCHD
mkdir -p "$HOME/.local/bin"
git init -q "$tmp/My Repo"
cd "$tmp/My Repo" || exit 1

check "no program: the default template with the repo slug" "$HOME/.ai/my-repo" "$("$script")"
check "no program: a given slug" "$HOME/.ai/other" "$("$script" other)"

# Fake watchd: prints $MOCK_ROOT for `config get artifacts.root`, else fails.
cat >"$HOME/.local/bin/watchd" <<'EOF'
#!/bin/sh
[ "$*" = "config get artifacts.root" ] && [ -n "${MOCK_ROOT:-}" ] || exit 1
printf '%s\n' "$MOCK_ROOT"
EOF
chmod +x "$HOME/.local/bin/watchd"

check "a failed program: the default template" "$HOME/.ai/my-repo" "$("$script" 2>&1)"
check "a template below the home folder" "$HOME/docs/my-repo/ai" \
  "$(MOCK_ROOT="~/docs/{repo}/ai" "$script")"
check "an absolute template with a given slug" "/work/other" \
  "$(MOCK_ROOT="/work/{repo}" "$script" other)"
check "a template with no variable" "/work/ai" "$(MOCK_ROOT=/work/ai "$script")"

exit $fail
