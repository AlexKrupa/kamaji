#!/usr/bin/env bash
set -u

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

# Fake cargo: the program that it builds has the path of its manifest folder as its text.
mkdir -p "$tmp/bin" "$tmp/home"
cat >"$tmp/bin/cargo" <<'CARGO'
#!/bin/bash
folder=$(dirname "${@: -1}")
mkdir -p "$folder/target/release"
echo "$folder" >"$folder/target/release/kamaji"
CARGO
chmod +x "$tmp/bin/cargo"
export PATH="$tmp/bin:$PATH" HOME="$tmp/home"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null

# run <folder>: runs its build.sh, sets $code, $err, and $installed.
run() {
  (cd / && "$1/build.sh") 2>"$tmp/err" && code=0 || code=$?
  err=$(cat "$tmp/err")
  installed=$(cat "$HOME/.local/bin/kamaji" 2>/dev/null)
}

plain="$tmp/plain" clone="$tmp/clone" linked="$tmp/linked"
mkdir "$plain"
cp "$here/build.sh" "$plain/"
git init -q -b main "$clone"
cp "$here/build.sh" "$clone/"
git -C "$clone" add build.sh
git -C "$clone" -c user.name=test -c user.email=test@example.com commit -qm "Add build.sh"
git -C "$clone" worktree add -q -b feature "$linked"

run "$plain"
check "outside git: installs" "0 $plain" "$code $installed"

run "$clone"
check "main clone: installs" "0 $clone" "$code $installed"

run "$linked"
check "linked worktree: exit 1, keeps the installed program" "1 $clone" "$code $installed"
check "linked worktree: error text" \
  "build.sh: $linked is a linked worktree. Run sample/sample start to try it, or run build.sh in the main clone." \
  "$err"

exit $fail
