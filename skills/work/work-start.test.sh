#!/usr/bin/env bash
# Checks work-start.sh with real git repos, the real shared bin/ scripts, and fake herdr, glab,
# git-spice, and watchd.
set -u

here=$(cd "$(dirname "$0")" && pwd)
script="$here/work-start.sh"
tmp=$(cd "$(mktemp -d)" && pwd -P) || exit 1
trap 'rm -rf "$tmp"' EXIT
fail=0

check() {
  if [ "$2" = "$3" ]; then printf 'ok   %s\n' "$1"
  else printf 'FAIL %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3"; fail=1; fi
}

# Fake herdr: answers the calls work-start.sh makes and logs each call. MOCK_START_FAIL is the
# error text of a failed `agent start`. The first MOCK_START_BUSY calls of `agent start` fail with
# agent_pane_busy. MOCK_WT_LIST is the output of `worktree list`. `agent get`
# gives the harness MOCK_HARNESS (default fake) and the session id MOCK_SESSION (default sid-1). An
# empty value gives null. MOCK_OPEN_WARNING is a stderr line of a `worktree open` that succeeds.
mkdir -p "$tmp/bin" "$tmp/wt-path"
cat >"$tmp/bin/herdr" <<'EOF'
#!/bin/sh
printf 'herdr %s\n' "$*" >>"$MOCK_LOG"
case "$1 $2" in
  "worktree create")
    echo '{"result":{"worktree":{"path":"'"$TMPDIR"'/wt-path"},' \
      '"workspace":{"workspace_id":"wT","label":"wt-label"},' \
      '"root_pane":{"pane_id":"wT:p1"}}}' ;;
  "worktree list")
    if [ -n "${MOCK_WT_LIST:-}" ]; then echo "$MOCK_WT_LIST"
    else echo '{"result":{"worktrees":[]}}'; fi ;;
  "worktree open")
    if [ -n "${MOCK_OPEN_WARNING:-}" ]; then echo "$MOCK_OPEN_WARNING" >&2; fi
    echo '{"result":{"workspace":{"workspace_id":"wO"},"root_pane":{"pane_id":"wO:p1"}}}' ;;
  "agent start")
    busy=$(cat "$MOCK_LOG.busy" 2>/dev/null || echo 0)
    if [ "$busy" -lt "${MOCK_START_BUSY:-0}" ]; then
      echo $((busy + 1)) >"$MOCK_LOG.busy"
      echo '{"error":{"code":"agent_pane_busy","message":"pane is not an available shell"}}' >&2
      exit 1
    fi
    if [ -n "${MOCK_START_FAIL:-}" ]; then echo "$MOCK_START_FAIL" >&2; exit 1; fi
    echo '{}' ;;
  "agent prompt")
    printf '%s' "$4" >"$MOCK_PROMPT"; echo '{}' ;;
  "pane current")
    if [ -n "${MOCK_NO_PANE:-}" ]; then echo "no pane" >&2; exit 1; fi
    echo '{"result":{"pane":{"pane_id":"wL:p1"}}}' ;;
  "agent get")
    if [ -n "${MOCK_SESSION_FAIL:-}" ] && [ -f "$MOCK_LOG.got" ]; then
      echo "agent sessions are not supported" >&2; exit 1
    fi
    : >"$MOCK_LOG.got"
    harness=${MOCK_HARNESS-fake} session=${MOCK_SESSION-sid-1}
    if [ -n "$harness" ]; then harness="\"$harness\""; else harness=null; fi
    if [ -n "$session" ]; then session="{\"value\":\"$session\"}"; else session=null; fi
    echo '{"result":{"agent":{"agent":'"$harness"',"agent_session":'"$session"'}}}' ;;
  *) echo "unexpected herdr call: $*" >&2; exit 2 ;;
esac
EOF
# Fake git-spice: logs each call. `branch create <name>` checks out a new branch on the current
# branch or on --target, as git-spice does. `log short` prints MOCK_SPICE_LOG. MOCK_SPICE_FAIL is
# the error text of a failed call.
cat >"$tmp/bin/git-spice" <<'EOF'
#!/bin/sh
printf 'git-spice %s\n' "$*" >>"$MOCK_LOG"
if [ -n "${MOCK_SPICE_FAIL:-}" ]; then echo "$MOCK_SPICE_FAIL" >&2; exit 1; fi
case "$1 $2" in
  "branch create")
    name=$3 target=
    while [ $# -gt 0 ]; do [ "$1" = --target ] && target=$2; shift; done
    git switch -q -c "$name" $target ;;
  "log short") printf '%s\n' "${MOCK_SPICE_LOG:-}" ;;
esac
EOF
# Fake glab, for the user and the MRs of a commit.
# MOCK_GLAB_COMMIT_MRS is the MR list of each commit (default: none).
cat >"$tmp/bin/glab" <<'EOF'
#!/bin/sh
printf 'glab %s\n' "$*" >>"$MOCK_LOG"
case "$1 $2" in
  "api projects/:id/repository/commits/"*/merge_requests) echo "${MOCK_GLAB_COMMIT_MRS:-[]}"; exit 0 ;;
esac
if [ "$1 $2" = "api user" ] && [ -n "${MOCK_GLAB_USER:-}" ]; then
  echo "{\"username\":\"$MOCK_GLAB_USER\"}"; exit 0
fi
echo "unexpected glab call: $*" >&2; exit 2
EOF
# Fake mediated start command of the fake integration in a nono sandbox: logs each call.
cat >"$tmp/bin/start-fake" <<'EOF'
#!/bin/sh
printf 'start-fake'  >>"$MOCK_LOG"
printf ' [%s]' "$@" >>"$MOCK_LOG"
echo >>"$MOCK_LOG"
EOF
# Fake watchd: the real program runs `pr fetch`, which needs no daemon. `submit-after-turn` writes
# its arguments and stdin to $MOCK_SUBMIT. MOCK_SUBMIT_FAIL is its error. MOCK_KINDS is the output of
# `config get kinds` (default: one kind), and MOCK_CONFIG_FAIL is its error. MOCK_PR is the output of
# `pr show` (default: no open PR).
REAL_WATCHD=${WATCHD:-$HOME/.local/bin/watchd}
export REAL_WATCHD
cat >"$tmp/bin/watchd" <<'EOF'
#!/bin/sh
[ "$1 $2" != "pr fetch" ] || exec "$REAL_WATCHD" "$@"
if [ "$1" = submit-after-turn ]; then
  if [ -n "${MOCK_SUBMIT_FAIL:-}" ]; then echo "watchd: $MOCK_SUBMIT_FAIL" >&2; exit 1; fi
  shift
  { printf '%s\n' "$@"; cat; } >"$MOCK_SUBMIT"
  exit 0
fi
if [ "$1 $2" = "pr show" ]; then
  printf 'pr show %s\n' "$3" >>"$MOCK_LOG"
  [ -n "${MOCK_PR:-}" ] || exit 2
  echo "$MOCK_PR"; exit 0
fi
if [ "$*" = "artifact --folders" ]; then printf 'specs\nplans\nreviews\n'; exit 0; fi
if [ "$*" = artifacts-root ]; then echo "$HOME/.ai/work"; exit 0; fi
if [ "$*" = "config get kinds" ]; then
  if [ -n "${MOCK_CONFIG_FAIL:-}" ]; then echo "watchd: $MOCK_CONFIG_FAIL" >&2; exit 1; fi
  printf '%s' "${MOCK_KINDS-fix design build}"; exit 0
fi
printf 'watchd %s\n' "$*" >>"$MOCK_LOG"
if [ "$*" = "config get bots.authors" ]; then printf 'renovate\ndependabot\n'; exit 0; fi
pwd -P >"$MOCK_LOG.folder"
EOF
chmod +x "$tmp/bin/herdr" "$tmp/bin/git-spice" "$tmp/bin/glab" \
  "$tmp/bin/start-fake" "$tmp/bin/watchd"
# Fake integrations. The fake adapter prints --fake-name, the title, then the flags, one on each
# line, and refuses a flag that is not --model or --effort. Its skill line is "SKILL", then each
# argument in angle brackets. start-fake marks the sandbox start command of the folder. The plain
# integration has no sandbox start command. $tmp/integrations has only the fake integration,
# $tmp/two has both.
mkdir -p "$tmp/integrations/fake" "$tmp/two/plain"
cat >"$tmp/integrations/fake/agent.sh" <<'EOF'
#!/usr/bin/env bash
case $1 in
  harness) echo fake ;;
  start-args)
    title=$2; shift 2
    for arg in "$@"; do
      case $arg in
        --*) [[ $arg == --model || $arg == --effort ]] \
          || { echo "fake: no start flag $arg" >&2; exit 2; } ;;
      esac
    done
    printf '%s\n' --fake-name "$title" "$@" ;;
  skill) shift; printf 'SKILL'; printf ' <%s>' "$@"; echo ;;
  *) exit 3 ;;
esac
EOF
printf '#!/bin/sh\necho plain\n' >"$tmp/two/plain/agent.sh"
ln -s "$tmp/integrations/fake" "$tmp/two/fake"
: >"$tmp/integrations/fake/start-fake"
: >"$tmp/integrations/fake/start-fake.test.sh"
chmod +x "$tmp/integrations/fake/agent.sh" "$tmp/two/plain/agent.sh"
export PATH="$tmp/bin:$PATH" TMPDIR="$tmp" HERDR_ENV=1 \
  WATCHD="$tmp/bin/watchd" AGENT_INTEGRATIONS="$tmp/integrations"
unset NONO_CAP_FILE REX_SESSION
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL="$tmp/gitconfig"
git config --global user.name tester
git config --global user.email tester@example.com
git config --global init.defaultBranch main

# fresh_repo [trunk]: a new repo whose local trunk (main if not given) is one commit
# behind origin, with git-spice set up. Sets $d and $work. Makes the home $tmp/home$n.
n=0
fresh_repo() {
  local b=${1:-main}
  n=$((n + 1))
  d="$tmp/case$n"
  mkdir -p "$tmp/home$n"
  git init -q --bare -b "$b" "$d/remote.git"
  git init -q -b "$b" "$d/work"
  git -C "$d/work" commit -q --allow-empty -m one
  git -C "$d/work" remote add origin "$d/remote.git"
  git -C "$d/work" push -q -u origin "$b"
  git clone -q "$d/remote.git" "$d/other"
  git -C "$d/other" commit -q --allow-empty -m two
  git -C "$d/other" push -q origin "$b"
  git -C "$d/work" update-ref refs/spice/data HEAD
  work="$d/work"
  export MOCK_LOG="$d/calls.log" MOCK_PROMPT="$d/prompt.txt" MOCK_SUBMIT="$d/submit.txt"
  : >"$MOCK_LOG"
}

classify_line="Before the entry phase, read \`$(cd "$here/../.." && pwd -P)/references/workflow.md\` and run \`classify\`, then record the kind with \`watchd kind <kind>\`."

# run <stdin> <args...>: runs work-start.sh in ${cwd:-$work}. If $summary is set, it goes on
# fd 3. Sets $out, $err, $code.
run() {
  local input=$1; shift
  if [ -n "${summary+set}" ]; then
    out=$(cd "${cwd:-$work}" && printf '%s' "$input" \
      | "$script" "$@" 2>"$tmp/err" 3<<<"$summary") && code=0 || code=$?
  else
    out=$(cd "${cwd:-$work}" && printf '%s' "$input" | "$script" "$@" 2>"$tmp/err") \
      && code=0 || code=$?
  fi
  err=$(cat "$tmp/err")
}

has_branch() {
  git -C "$work" show-ref --verify --quiet "refs/heads/$1" && echo yes || echo no
}

# push_branch <branch>: pushes one more commit on <branch> to origin from the other clone.
push_branch() {
  git -C "$d/other" switch -q "$1" 2>/dev/null || git -C "$d/other" switch -q -c "$1"
  git -C "$d/other" commit -q --allow-empty -m "$1"
  git -C "$d/other" push -q origin "$1"
}

remote_tip() { git -C "$d/remote.git" rev-parse "refs/heads/$1"; }

# side_calls: the logged calls without the read-only agent lookup of this pane.
side_calls() {
  grep -v -e '^herdr pane current --current$' -e '^herdr agent get wL:p1$' "$MOCK_LOG"
}


# Mode.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
run '' mode
check "mode: main worktree is new" new "$out"
cwd="$d/linked" run '' mode
check "mode: linked worktree is stack" stack "$out"
mkdir -p "$d/no-repo"
cwd="$d/no-repo" run '' mode
check "mode: outside a git repo is here" here "$out"

# New mode, default base: main after a fast-forward.
fresh_repo
run 'ABC-0 fix the typo' ABC-0 'Fix README typo!' --placeholder ABC-0
check "new: exit 0" 0 "$code"
check "new: branch name from the slug" "ABC-0/fix-readme-typo" "$(jq -r .branch <<<"$out")"
check "new: main is fast-forwarded to origin/main" \
  "$(git -C "$work" rev-parse origin/main)" "$(git -C "$work" rev-parse main)"
check "new: the branch starts at main" \
  "$(git -C "$work" rev-parse main)" "$(git -C "$work" rev-parse ABC-0/fix-readme-typo)"
check "new: mode, base, tracked" "new main true" \
  "$(jq -r '"\(.mode) \(.base) \(.tracked)"' <<<"$out")"
check "new: git-spice tracks the branch on main" \
  "git-spice -C $work branch track ABC-0/fix-readme-typo --base main" \
  "$(grep '^git-spice' "$MOCK_LOG")"
check "new: worktree opened from the main worktree" \
  "herdr worktree create --cwd $work --branch ABC-0/fix-readme-typo --no-focus" \
  "$(grep '^herdr worktree create' "$MOCK_LOG")"
check "new: agent started with the slug text as session name for a placeholder ticket" \
  "herdr agent start abc-0-fix-readme-typo-wt-p1 --kind fake --pane wT:p1 -- --fake-name \
Fix README typo!" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "new: prompt from stdin" $'ABC-0 fix the typo\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
check "new: prompt pasted with no typed line before it" \
  "herdr agent start abc-0-fix-readme-typo-wt-p1 --kind fake --pane wT:p1 -- --fake-name Fix README typo!
herdr agent prompt wT:p1 ABC-0 fix the typo
$classify_line --wait --until working --until blocked --timeout 10000" "$(grep -B1 -A1 '^herdr agent prompt' "$MOCK_LOG")"
check "new: output has pane, worktree, and agent" "wT:p1 $tmp/wt-path abc-0-fix-readme-typo-wt-p1" \
  "$(jq -r '"\(.pane_id) \(.worktree) \(.agent)"' <<<"$out")"
check "new: main worktree stays on main" main "$(git -C "$work" branch --show-current)"
check "new: sets the role mine in the new worktree" "watchd work
watchd role mine $tmp/wt-path" \
  "$(grep '^watchd' "$MOCK_LOG") $(cat "$MOCK_LOG.folder")"

# New mode, default base: a trunk that is not main.
fresh_repo dev/x
run 'ABC-0 fix it' ABC-0 'Fix it'
check "trunk dev/x: exit 0" 0 "$code"
check "trunk dev/x: fast-forward to origin/dev/x" \
  "$(git -C "$work" rev-parse origin/dev/x)" "$(git -C "$work" rev-parse dev/x)"
check "trunk dev/x: base and tracked" "dev/x true" \
  "$(jq -r '"\(.base) \(.tracked)"' <<<"$out")"
check "trunk dev/x: git-spice base" \
  "git-spice -C $work branch track ABC-0/fix-it --base dev/x" "$(grep '^git-spice' "$MOCK_LOG")"

# New mode with no ticket id: the slug text is the only positional argument.
fresh_repo
run 'fix the typo' 'Fix README typo'
check "no ticket: exit 0" 0 "$code"
check "no ticket: branch name is the slug" "fix-readme-typo" "$(jq -r .branch <<<"$out")"
check "no ticket: the slug text is the session name" \
  "herdr agent start fix-readme-typo-wt-p1 --kind fake --pane wT:p1 -- --fake-name Fix README typo" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"

# The ticket URL comes from the config of watchd, not from a flag.
fresh_repo
run 'fix it' ABC-7 'Fix it' --ticket-url 'https://t/browse/{key}'
check "--ticket-url: usage error" "1 work-start: unknown option: --ticket-url" "$code $err"

# Agent flags, symbols in the slug text, a multi-line prompt with shell characters.
fresh_repo
run $'ABC-7\n\nFix `x` in "$HOME" dir' ABC-7 'Add: --base support (v2)' \
  -- --model opus --effort high
check "flags: slug drops symbols" "ABC-7/add-base-support-v2" "$(jq -r .branch <<<"$out")"
check "flags: session name with the ticket and agent flags passed" \
  "herdr agent start abc-7-add-base-support-v2-wt-p1 --kind fake --pane wT:p1 -- --fake-name \
[ABC-7] Add: --base support (v2) --model opus --effort high" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "flags: prompt arrives with no changes" $'ABC-7\n\nFix `x` in "$HOME" dir\n'"$classify_line" \
  "$(cat "$MOCK_PROMPT")"

# In a nono sandbox, start-fake starts the agent, and --effort is the only agent flag.
fresh_repo
NONO_CAP_FILE="$tmp/cap" run p ABC-7 'Add it' -- --effort high
check "sandbox flags: exit 0" 0 "$code"
check "sandbox flags: start-fake gets name, pane, title, effort" \
  "start-fake [abc-7-add-it-wt-p1] [wT:p1] [[ABC-7] Add it] [high]" \
  "$(grep -e '^start-fake' -e '^herdr agent start' "$MOCK_LOG")"
check "sandbox flags: prompt sent" $'p\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
NONO_CAP_FILE="$tmp/cap" run p ABC-7 'Add it'
check "sandbox no flags: start-fake gets no effort" \
  "start-fake [abc-7-add-it-wt-p1] [wT:p1] [[ABC-7] Add it]" \
  "$(grep '^start-fake' "$MOCK_LOG")"
fresh_repo
NONO_CAP_FILE="$tmp/cap" run p ABC-7 'Add it' -- --model opus --effort high
check "sandbox model: exit 1" 1 "$code"
check "sandbox model: error names the flags" \
  "work-start: in a nono sandbox, the only agent flag is --effort <level>, not: --model opus \
--effort high" "$err"
check "sandbox model: no branch" no "$(has_branch ABC-7/add-it)"

# Long slug text.
fresh_repo
run p ABC-8 'Implement the new payment provider integration for checkout'
check "long: slug cut at a word end" "ABC-8/implement-the-new-payment-provider" \
  "$(jq -r .branch <<<"$out")"
check "long: agent name cut at a word end, with the pane id" "abc-8-implement-the-new-wt-p1" \
  "$(jq -r .agent <<<"$out")"

# Bad input.
fresh_repo
run p ABC-9 '!!!'
check "no slug: exit 1" 1 "$code"
run '' ABC-9 'typo'
check "no prompt: exit 1" 1 "$code"
check "bad input: no herdr call" "" "$(side_calls)"

# Branch exists.
fresh_repo
run p ABC-0 'typo'
run p ABC-0 'typo'
check "exists: exit 1" 1 "$code"
check "exists: message names the branch" "work-start: branch exists: ABC-0/typo" "$err"

# No git-spice setup.
fresh_repo
git -C "$work" update-ref -d refs/spice/data
run p ABC-0 'typo'
check "no git-spice: exit 0" 0 "$code"
check "no git-spice: git-spice is set up, then tracks the branch" \
  "git-spice -C $work repo init --trunk main --remote origin --no-prompt
git-spice -C $work branch track ABC-0/typo --base main" \
  "$(grep '^git-spice' "$MOCK_LOG")"

# main diverged from origin/main.
fresh_repo
git -C "$work" commit -q --allow-empty -m local
before=$(git -C "$work" rev-parse main)
run p ABC-0 'typo'
check "diverged: exit 1" 1 "$code"
check "diverged: main unchanged" "$before" "$(git -C "$work" rev-parse main)"
check "diverged: no branch" no "$(has_branch ABC-0/typo)"
check "diverged: no herdr call" "" "$(side_calls)"

# Untracked file in the main worktree.
fresh_repo
echo notes >"$work/notes.txt"
run p ABC-0 'typo'
check "untracked file: exit 0" 0 "$code"
check "untracked file: main is fast-forwarded" \
  "$(git -C "$work" rev-parse origin/main)" "$(git -C "$work" rev-parse main)"

# Remote base: no fast-forward, no tracking.
fresh_repo
before=$(git -C "$work" rev-parse main)
run p ABC-0 'typo' --base origin/main
check "remote base: exit 0" 0 "$code"
check "remote base: not tracked" "origin/main false" \
  "$(jq -r '"\(.base) \(.tracked)"' <<<"$out")"
check "remote base: no git-spice call" "" "$(grep '^git-spice' "$MOCK_LOG")"
check "remote base: main not moved" "$before" "$(git -C "$work" rev-parse main)"
check "remote base: branch starts at origin/main" \
  "$(git -C "$work" rev-parse origin/main)" "$(git -C "$work" rev-parse ABC-0/typo)"

# Local base: not permitted in new mode.
fresh_repo
git -C "$work" branch ABC-0/first
run p ABC-0 'second' --base ABC-0/first
check "local base: exit 1" 1 "$code"
check "local base: no branch" no "$(has_branch ABC-0/second)"

# Base does not exist.
fresh_repo
run p ABC-0 'typo' --base origin/nope
check "no base: exit 1" 1 "$code"
check "no base: no branch" no "$(has_branch ABC-0/typo)"

# git-spice track fails.
fresh_repo
MOCK_SPICE_FAIL=1 run p ABC-0 'typo'
check "track fails: exit 1" 1 "$code"
check "track fails: branch stays" yes "$(has_branch ABC-0/typo)"
check "track fails: message names the step" \
  "work-start: git-spice branch track failed (branch ABC-0/typo stays)" "$err"

# Agent not ready.
fresh_repo
MOCK_START_FAIL='{"error":{"code":"agent_not_ready"}}' run p ABC-0 'typo'
check "not ready: exit 4" 4 "$code"
check "not ready: message has the pane id" \
  "work-start: agent not ready in pane wT:p1 (branch ABC-0/typo stays)" "$err"
check "not ready: no prompt" "" "$(grep '^herdr agent prompt' "$MOCK_LOG")"

# The new pane is not at its shell prompt yet.
fresh_repo
MOCK_START_BUSY=2 run p ABC-0 'typo'
check "pane busy: exit 0 after retries" 0 "$code"
check "pane busy: three start calls" 3 "$(grep -c '^herdr agent start' "$MOCK_LOG")"
check "pane busy: prompt" $'p\n'"$classify_line" "$(cat "$MOCK_PROMPT")"

# Other start failure.
fresh_repo
MOCK_START_FAIL='boom' run p ABC-0 'typo'
check "start fails: exit 1" 1 "$code"

# Stack mode: a stacked branch in the same worktree, then `watchd submit-after-turn`.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
summary=s cwd="$d/linked" run $'ABC-2\n\nFix `x` in "$HOME"' ABC-2 'Second part'
check "stack: exit 0" 0 "$code"
check "stack: mode, branch, base" "stack ABC-2/second-part ABC-1/old" \
  "$(jq -r '"\(.mode) \(.branch) \(.base)"' <<<"$out")"
check "stack: git-spice creates the branch" \
  "git-spice branch create ABC-2/second-part --no-commit" "$(grep '^git-spice' "$MOCK_LOG")"
check "stack: worktree now on the new branch" ABC-2/second-part \
  "$(git -C "$d/linked" branch --show-current)"
check "stack: submit-after-turn gets pane, --clear old branch, rename, prompt, handoff" \
  "wL:p1
--clear
ABC-1/old
rename [ABC-2] Second part
ABC-2

Fix \`x\` in \"\$HOME\"
$classify_line

---
Handoff from the previous session in this worktree:
- Branch \`ABC-2/second-part\` is stacked on \`ABC-1/old\` (git-spice). Compare against \
\`ABC-1/old\`, not trunk.
- Previous session: \"ABC-1/old\", id sid-1

Summary of the previous session:
s" "$(cat "$MOCK_SUBMIT" 2>/dev/null)"
check "stack: no worktree create" "" "$(grep '^herdr worktree create' "$MOCK_LOG")"
check "stack: main worktree stays on main" main "$(git -C "$work" branch --show-current)"
check "stack: sets the role mine" "watchd work
watchd role mine" "$(grep '^watchd' "$MOCK_LOG")"

fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SUBMIT_FAIL='no agent in pane wL:p1' summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack, submit fails: exit 1" 1 "$code"
check "stack, submit fails: the errors" "watchd: no agent in pane wL:p1
work-start: the prompt is not submitted (branch ABC-2/second-part stays)" "$err"

# Stack tops above the current branch.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SPICE_LOG='{"name":"ABC-1/old","current":true}' cwd="$d/linked" run '' tops
check "tops: no branch above: no output" "0 " "$code $out"
MOCK_SPICE_LOG='{"name":"main","ups":[{"name":"ABC-1/old"}]}
{"name":"ABC-1/old","current":true,"ups":[{"name":"ABC-1/a"}]}
{"name":"ABC-1/a","ups":[{"name":"ABC-1/b"},{"name":"ABC-1/c"}]}
{"name":"ABC-1/b"}
{"name":"ABC-1/c","ups":[{"name":"ABC-1/d"}]}
{"name":"ABC-1/d"}' cwd="$d/linked" run '' tops
check "tops: each top of the upstack" $'ABC-1/b\nABC-1/d' "$out"
check "tops: no change request lookup" \
  "git-spice log short --json --no-cr-status --no-cr-comments" "$(tail -n1 "$MOCK_LOG")"

# Stack mode on a top branch of the stack.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
git -C "$work" branch -q ABC-1/top ABC-1/old
summary=s cwd="$d/linked" run p ABC-2 'Second part' --onto ABC-1/top
check "stack --onto: exit 0" 0 "$code"
check "stack --onto: base" ABC-1/top "$(jq -r .base <<<"$out")"
check "stack --onto: git-spice creates the branch on the target" \
  "git-spice branch create ABC-2/second-part --no-commit --target ABC-1/top" \
  "$(grep '^git-spice' "$MOCK_LOG")"
check "stack --onto: handoff names the base, --clear names the old branch" \
  $'wL:p1\n--clear\nABC-1/old' "$(cat "$MOCK_SUBMIT" | head -n3)"
check "stack --onto: stack line" \
  "- Branch \`ABC-2/second-part\` is stacked on \`ABC-1/top\` (git-spice). Compare against \
\`ABC-1/top\`, not trunk." "$(sed -n 10p "$MOCK_SUBMIT")"

# Stack mode: session, PR from the caller, related files, summary.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
ai="$tmp/home$n/.ai/work"
mkdir -p "$ai/specs" "$ai/plans" "$ai/reviews"
touch "$ai/specs/2026-09-30-ABC-1-foo-design.md" "$ai/plans/2026-09-30-ABC-1-foo.md" \
  "$ai/plans/2026-09-30-ABC-12-other.md" "$ai/reviews/2026-09-29-bar.md"
HOME="$tmp/home$n" summary=$'Done: foo.\nOpen: bar.' cwd="$d/linked" run p ABC-2 'Second part' \
  --pr https://gl/x/-/merge_requests/7
check "stack handoff: exit 0" 0 "$code"
check "stack handoff: content" "p
$classify_line

---
Handoff from the previous session in this worktree:
- Branch \`ABC-2/second-part\` is stacked on \`ABC-1/old\` (git-spice). Compare against \
\`ABC-1/old\`, not trunk.
- Previous session: \"ABC-1/old\", id sid-1
- PR of \`ABC-1/old\`: https://gl/x/-/merge_requests/7
- Related files:
  - $ai/specs/2026-09-30-ABC-1-foo-design.md
  - $ai/plans/2026-09-30-ABC-1-foo.md

Summary of the previous session:
Done: foo.
Open: bar." "$(cat "$MOCK_SUBMIT" | tail -n +5)"
check "stack handoff: no PR lookup with --pr" "" "$(grep '^pr show' "$MOCK_LOG")"

# Stack mode: PR from watchd, no related files.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_PR='{"iid":7,"web_url":"https://gl/x/-/merge_requests/7"}' HOME="$tmp/home$n" \
  summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack PR: exit 0" 0 "$code"
check "stack PR: PR line, no related files" \
  $'- PR of `ABC-1/old`: https://gl/x/-/merge_requests/7\n\nSummary of the previous session:\ns' \
  "$(cat "$MOCK_SUBMIT" | tail -n4)"
check "stack PR: the PR is of the old branch" "pr show ABC-1/old" "$(grep '^pr show' "$MOCK_LOG")"

# Stack mode: no PR, placeholder ticket.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-0/old
ai="$tmp/home$n/.ai/work"
mkdir -p "$ai/plans"
touch "$ai/plans/2026-09-30-ABC-0-foo.md"
HOME="$tmp/home$n" summary=s cwd="$d/linked" run p ABC-0 'Second part' \
  --placeholder ABC-0
check "stack placeholder: exit 0" 0 "$code"
check "stack placeholder: rename with the slug text only" "rename Second part" \
  "$(cat "$MOCK_SUBMIT" | sed -n 4p)"
check "stack placeholder: no PR line, no related files" \
  $'- Previous session: "ABC-0/old", id sid-1\n\nSummary of the previous session:\ns' \
  "$(cat "$MOCK_SUBMIT" | tail -n4)"

# Stack mode: no ticket id on the old and the new branch.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b old-part
HOME="$tmp/home$n" summary=s cwd="$d/linked" run p 'Second part'
check "stack no ticket: exit 0" 0 "$code"
check "stack no ticket: branch name is the slug" "second-part" "$(jq -r .branch <<<"$out")"
check "stack no ticket: rename with the slug text only" "rename Second part" \
  "$(cat "$MOCK_SUBMIT" | sed -n 4p)"
check "stack no ticket: no PR line, no related files" \
  $'- Previous session: "old-part", id sid-1\n\nSummary of the previous session:\ns' \
  "$(cat "$MOCK_SUBMIT" | tail -n4)"

# Stack mode with no summary on fd 3.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p ABC-2 'Second part'
check "stack no summary: exit 1" 1 "$code"
check "stack no summary: message" "work-start: the handoff needs the summary on fd 3" "$err"
check "stack no summary: no branch" no "$(has_branch ABC-2/second-part)"

# Stack-mode options in new mode.
fresh_repo
run p ABC-0 'typo' --continue
check "--continue: exit 1" 1 "$code"
check "--continue: message" "work-start: unknown option: --continue" "$err"
run p ABC-0 'typo' --onto main
check "new --onto: exit 1" 1 "$code"
check "new stack options: no herdr call" "" "$(side_calls)"

# Split: new mode from a linked worktree with changes, with a handoff from this session.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
echo draft >"$d/linked/draft.txt"
summary=$'FooTest is flaky on main.' cwd="$d/linked" run p ABC-0 'Fix flaky FooTest' --split \
  --placeholder ABC-0 -- --effort low
check "split: exit 0" 0 "$code"
check "split: mode, base, tracked" "new main true" \
  "$(jq -r '"\(.mode) \(.base) \(.tracked)"' <<<"$out")"
check "split: the branch starts at main" \
  "$(git -C "$work" rev-parse main)" "$(git -C "$work" rev-parse ABC-0/fix-flaky-footest)"
check "split: worktree opened from the main worktree" \
  "herdr worktree create --cwd $work --branch ABC-0/fix-flaky-footest --no-focus" \
  "$(grep '^herdr worktree create' "$MOCK_LOG")"
check "split: prompt with the handoff" "p
$classify_line

---
Handoff from a session in another worktree:
- Previous session: \"ABC-1/old\", id sid-1

Summary of the previous session:
FooTest is flaky on main." "$(cat "$MOCK_PROMPT")"
check "split: linked worktree stays on its branch" ABC-1/old \
  "$(git -C "$d/linked" branch --show-current)"
check "split: no submit-after-turn" "" "$(cat "$MOCK_SUBMIT" 2>/dev/null)"

# Stack mode where the session lookup fails with a message, as in Rex.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SESSION_FAIL=1 summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack session lookup fails: exit 0" 0 "$code"
check "stack session lookup fails: no stderr" "" "$err"
check "stack session lookup fails: handoff has the summary and no id" \
  $'- Previous session: "ABC-1/old"\n\nSummary of the previous session:\ns' \
  "$(cat "$MOCK_SUBMIT" | tail -n4)"

# Split with no session id: the handoff has the summary and no id.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SESSION= summary=s cwd="$d/linked" run p ABC-0 'Fix flaky FooTest' --split
check "split no session id: exit 0" 0 "$code"
check "split no session id: prompt" "p
$classify_line

---
Handoff from a session in another worktree:
- Previous session: \"ABC-1/old\"

Summary of the previous session:
s" "$(cat "$MOCK_PROMPT")"

# Split with no summary on fd 3.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p ABC-0 'Fix flaky FooTest' --split
check "split no summary: exit 1" 1 "$code"
check "split no summary: message" "work-start: the handoff needs the summary on fd 3" "$err"
check "split no summary: no branch" no "$(has_branch ABC-0/fix-flaky-footest)"

# Split with stack-mode or existing-mode options.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p ABC-0 'typo' --split --onto ABC-1/old
check "split --onto: exit 1" 1 "$code"
cwd="$d/linked" summary=s run p ABC-0 'typo' --split --pr https://gl/x
check "split --pr: exit 1" 1 "$code"
cwd="$d/linked" run p ABC-0 --split --branch ABC-1/old
check "split --branch: exit 1" 1 "$code"
check "split bad options: no herdr call" "" "$(side_calls)"

# Stack mode with changes in the worktree.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
echo draft >"$d/linked/draft.txt"
summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack dirty: exit 1" 1 "$code"
check "stack dirty: message" "work-start: the worktree has changes: the old work is not done" "$err"
check "stack dirty: no branch" no "$(has_branch ABC-2/second-part)"
check "stack dirty: no submit-after-turn" "" "$(cat "$MOCK_SUBMIT" 2>/dev/null)"

# Stack mode with --base or agent flags.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
summary=s cwd="$d/linked" run p ABC-2 'Second part' --base origin/main
check "stack --base: exit 1" 1 "$code"
summary=s cwd="$d/linked" run p ABC-2 'Second part' -- --model opus
check "stack flags: exit 1" 1 "$code"
check "stack bad options: no branch" no "$(has_branch ABC-2/second-part)"

# Stack mode on a branch that git-spice does not track.
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SPICE_FAIL='FTL git-spice: branch not tracked: ABC-1/old' \
  summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack untracked: exit 1" 1 "$code"
check "stack untracked: message has the git-spice error" \
  "work-start: git-spice branch create failed: FTL git-spice: branch not tracked: ABC-1/old" "$err"

# Existing branch only on origin: a local branch at the remote tip, in a new workspace.
fresh_repo
push_branch ABC-5/review-me
before=$(git -C "$work" rev-parse main)
run $'ABC-5\n\nReview it' ABC-5 'Review me' --branch ABC-5/review-me
check "existing: exit 0" 0 "$code"
check "existing: mode, branch, base, tracked" "existing ABC-5/review-me null true" \
  "$(jq -r '"\(.mode) \(.branch) \(.base) \(.tracked)"' <<<"$out")"
check "existing: local branch at the remote tip" \
  "$(remote_tip ABC-5/review-me)" "$(git -C "$work" rev-parse ABC-5/review-me)"
check "existing: worktree opened for the branch" \
  "herdr worktree create --cwd $work --branch ABC-5/review-me --no-focus" \
  "$(grep '^herdr worktree create' "$MOCK_LOG")"
check "existing: agent started in the root pane, with the ticket title as session name" \
  "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name [ABC-5] Review me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "existing: prompt from stdin" $'ABC-5\n\nReview it\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
check "existing: output has pane, worktree, and workspace" "wT:p1 $tmp/wt-path wT" \
  "$(jq -r '"\(.pane_id) \(.worktree) \(.workspace_id)"' <<<"$out")"
check "existing: git-spice tracks the branch on main before the worktree opens" \
  "git-spice -C $work branch track ABC-5/review-me --base main
herdr worktree create --cwd $work --branch ABC-5/review-me --no-focus" \
  "$(grep -E '^(git-spice|herdr worktree create)' "$MOCK_LOG")"
check "existing: main not moved" "$before" "$(git -C "$work" rev-parse main)"
check "existing: main worktree stays on main" main "$(git -C "$work" branch --show-current)"
check "existing: sets the role mine in the worktree" "watchd work
watchd role mine $tmp/wt-path" \
  "$(grep '^watchd' "$MOCK_LOG") $(cat "$MOCK_LOG.folder")"

fresh_repo
push_branch ABC-5/review-me
run p ABC-5 'Review me' --branch ABC-5/review-me --no-track
check "existing no track: exit 0" 0 "$code"
check "existing no track: no git-spice call, not tracked" " false" \
  "$(grep '^git-spice' "$MOCK_LOG") $(jq -r .tracked <<<"$out")"

fresh_repo
push_branch ABC-5/review-me
run p 'Draft: Review me' --branch ABC-5/review-me --no-track
check "existing no ticket id: exit 0" 0 "$code"
check "existing no ticket id: the title is the session name" \
  "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name Review me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"

# A PR title with the ticket id or the draft marker in front: the session name has the id once.
for pr_title in '[ABC-5] Review me' 'Draft: [ABC-5] Review me' 'ABC-5: Review me' \
  'ABC-5 Review me' 'Draft: ABC-5 Review me'; do
  fresh_repo
  push_branch ABC-5/review-me
  run p ABC-5 "$pr_title" --branch ABC-5/review-me
  check "existing PR title '$pr_title': ticket id once in the session name" \
    "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name [ABC-5] Review me" \
    "$(grep '^herdr agent start' "$MOCK_LOG")"
done

fresh_repo
run p ABC-0 'typo' --no-track
check "new no track: exit 1" 1 "$code"

fresh_repo
push_branch ABC-5/review-me
MOCK_SPICE_FAIL=1 run p ABC-5 'Review me' --branch ABC-5/review-me
check "existing track fails: exit 1" 1 "$code"
check "existing track fails: message names the step" \
  "work-start: git-spice branch track failed (branch ABC-5/review-me stays)" "$err"
check "existing track fails: no herdr call" "" "$(side_calls | grep '^herdr')"

# Existing local branch behind origin.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" fetch -q origin
git -C "$work" branch -q --no-track ABC-5/review-me origin/ABC-5/review-me
push_branch ABC-5/review-me
run p ABC-5 --branch ABC-5/review-me
check "existing behind: exit 0" 0 "$code"
check "existing behind: fast-forwarded to the remote tip" \
  "$(remote_tip ABC-5/review-me)" "$(git -C "$work" rev-parse ABC-5/review-me)"

# Existing local branch diverged from origin.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" fetch -q origin
git -C "$work" switch -q -c ABC-5/review-me origin/ABC-5/review-me
git -C "$work" commit -q --allow-empty -m local
git -C "$work" switch -q main
push_branch ABC-5/review-me
before=$(git -C "$work" rev-parse ABC-5/review-me)
run p ABC-5 --branch ABC-5/review-me
check "existing diverged: exit 1" 1 "$code"
check "existing diverged: message" "work-start: cannot update ABC-5/review-me: watchd: local \
ABC-5/review-me and origin/ABC-5/review-me diverged, reconcile them and re-run" "$err"
check "existing diverged: branch not moved" "$before" "$(git -C "$work" rev-parse ABC-5/review-me)"
check "existing diverged: no herdr call" "" "$(side_calls | grep '^herdr')"

# A bot reuses the branch name of a merged MR: the local branch is the head of that MR, and origin
# has a new branch from trunk. Sets $old_head and $merged, the MR list of the old head.
reused_branch() {
  fresh_repo
  push_branch renovate/foo
  git -C "$work" fetch -q origin
  git -C "$work" branch -q --no-track renovate/foo origin/renovate/foo
  old_head=$(git -C "$work" rev-parse renovate/foo)
  git -C "$d/other" switch -q -C renovate/foo main
  git -C "$d/other" commit -q --allow-empty -m 'new bump'
  git -C "$d/other" push -q --force-with-lease origin renovate/foo
  merged=$(printf '[{"iid":4,"state":"merged","source_branch":"renovate/foo","sha":"%s"}]' "$old_head")
}

reused_branch
MOCK_GLAB_COMMIT_MRS=$merged run p 'Bump foo' --branch renovate/foo --no-track --role bot
check "existing merged head: exit 0" 0 "$code"
check "existing merged head: local branch at the remote tip" \
  "$(remote_tip renovate/foo)" "$(git -C "$work" rev-parse renovate/foo)"
check "existing merged head: one glab call for the MRs of the local tip" \
  "glab api projects/:id/repository/commits/$old_head/merge_requests" "$(grep '^glab' "$MOCK_LOG")"

reused_branch
git -C "$work" worktree add -q "$d/old" renovate/foo
MOCK_GLAB_COMMIT_MRS=$merged run p 'Bump foo' --branch renovate/foo --no-track --role bot
check "existing merged head in a clean worktree: exit 0" 0 "$code"
check "existing merged head in a clean worktree: worktree at the remote tip" \
  "$(remote_tip renovate/foo)" "$(git -C "$d/old" rev-parse HEAD)"

reused_branch
git -C "$work" worktree add -q "$d/old" renovate/foo
touch "$d/old/draft.txt"
MOCK_GLAB_COMMIT_MRS=$merged run p 'Bump foo' --branch renovate/foo --no-track --role bot
check "existing merged head with local changes: exit 1" 1 "$code"
check "existing merged head with local changes: the diverged error" "work-start: cannot update \
renovate/foo: watchd: local renovate/foo and origin/renovate/foo diverged, reconcile them \
and re-run" "$err"
check "existing merged head with local changes: branch not moved" \
  "$old_head" "$(git -C "$work" rev-parse renovate/foo)"

reused_branch
git -C "$work" switch -q renovate/foo
git -C "$work" commit -q --allow-empty -m local
git -C "$work" switch -q main
before=$(git -C "$work" rev-parse renovate/foo)
MOCK_GLAB_COMMIT_MRS=$merged run p 'Bump foo' --branch renovate/foo --no-track --role bot
check "existing diverged local commit: exit 1" 1 "$code"
check "existing diverged local commit: the diverged error" "work-start: cannot update \
renovate/foo: watchd: local renovate/foo and origin/renovate/foo diverged, reconcile them \
and re-run" "$err"
check "existing diverged local commit: branch not moved" \
  "$before" "$(git -C "$work" rev-parse renovate/foo)"
check "existing diverged local commit: no herdr call" "" "$(side_calls | grep '^herdr')"

# Existing local branch diverged from origin, with --reset-local.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" fetch -q origin
git -C "$work" switch -q -c ABC-5/review-me origin/ABC-5/review-me
git -C "$work" commit -q --allow-empty -m local
git -C "$work" switch -q main
push_branch ABC-5/review-me
run p ABC-5 --branch ABC-5/review-me --reset-local
check "existing reset: exit 0" 0 "$code"
check "existing reset: local branch at the remote tip" \
  "$(remote_tip ABC-5/review-me)" "$(git -C "$work" rev-parse ABC-5/review-me)"

# Diverged local branch in a clean worktree, with --reset-local.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" fetch -q origin
git -C "$work" worktree add -q "$d/old" -b ABC-5/review-me origin/ABC-5/review-me
git -C "$d/old" commit -q --allow-empty -m local
push_branch ABC-5/review-me
run p ABC-5 --branch ABC-5/review-me --reset-local
check "existing reset worktree: exit 0" 0 "$code"
check "existing reset worktree: worktree at the remote tip" \
  "$(remote_tip ABC-5/review-me)" "$(git -C "$d/old" rev-parse HEAD)"

# Diverged local branch in a worktree with local changes, with --reset-local.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" fetch -q origin
git -C "$work" worktree add -q "$d/old" -b ABC-5/review-me origin/ABC-5/review-me
git -C "$d/old" commit -q --allow-empty -m local
push_branch ABC-5/review-me
before=$(git -C "$work" rev-parse ABC-5/review-me)
touch "$d/old/draft.txt"
run p ABC-5 --branch ABC-5/review-me --reset-local
check "existing reset dirty: exit 1" 1 "$code"
check "existing reset dirty: message" \
  "work-start: cannot reset ABC-5/review-me: $d/old has local changes" "$err"
check "existing reset dirty: branch not moved" \
  "$before" "$(git -C "$work" rev-parse ABC-5/review-me)"
check "existing reset dirty: no herdr call" "" "$(side_calls)"

# Existing branch only in the local repo: no fetch.
fresh_repo
git -C "$work" branch -q ABC-5/local-only
run p ABC-5 --branch ABC-5/local-only
check "existing local only: exit 0" 0 "$code"
check "existing local only: branch not moved" \
  "$(git -C "$work" rev-parse main)" "$(git -C "$work" rev-parse ABC-5/local-only)"

# Existing branch not found.
fresh_repo
run p ABC-5 --branch ABC-5/nope
check "existing not found: exit 1" 1 "$code"
check "existing not found: message" \
  "work-start: branch not found in the local repo or on origin: ABC-5/nope" "$err"
check "existing not found: no herdr call" "" "$(side_calls)"

# Existing branch open in a herdr workspace already.
fresh_repo
push_branch ABC-5/review-me
MOCK_WT_LIST='{"result":{"worktrees":[{"branch":"ABC-5/review-me","path":"/wt/old",
"is_prunable":false,"open_workspace_id":"wX"}]}}' run p ABC-5 --branch ABC-5/review-me
check "busy branch: exit 5" 5 "$code"
check "existing open: message names the workspace" \
  "work-start: ABC-5/review-me is open in workspace wX already" "$err"
check "existing open: no agent start" "" "$(grep '^herdr agent start' "$MOCK_LOG")"

# Existing branch with a worktree and no open workspace.
fresh_repo
push_branch ABC-5/review-me
MOCK_WT_LIST='{"result":{"worktrees":[{"branch":"ABC-5/review-me","path":"/wt/old",
"is_prunable":false}]}}' run p --branch ABC-5/review-me
check "existing closed: exit 0" 0 "$code"
check "existing closed: worktree opened" "herdr worktree open --cwd $work --path /wt/old --no-focus" \
  "$(grep '^herdr worktree open' "$MOCK_LOG")"
check "existing closed: agent started in the root pane, with the branch as session name" \
  "herdr agent start abc-5-review-me-wo-p1 --kind fake --pane wO:p1 -- --fake-name ABC-5/review-me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "existing closed: output has the worktree" "/wt/old wO" \
  "$(jq -r '"\(.worktree) \(.workspace_id)"' <<<"$out")"

# Existing branch with no open workspace, and a herdr warning on stderr.
fresh_repo
push_branch ABC-5/review-me
MOCK_OPEN_WARNING="warning: config is old" MOCK_WT_LIST='{"result":{"worktrees":[
{"branch":"ABC-5/review-me","path":"/wt/old","is_prunable":false}]}}' run p --branch ABC-5/review-me
check "existing closed with a herdr warning: exit 0" 0 "$code"
check "existing closed with a herdr warning: agent started in the root pane" \
  "herdr agent start abc-5-review-me-wo-p1 --kind fake --pane wO:p1 -- --fake-name ABC-5/review-me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"

# Existing branch from a linked worktree: a new workspace, the linked worktree stays.
fresh_repo
push_branch ABC-5/review-me
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p --branch ABC-5/review-me -- --effort low
check "existing from linked: exit 0" 0 "$code"
check "existing from linked: mode" existing "$(jq -r .mode <<<"$out")"
check "existing from linked: worktree opened from the main worktree" \
  "herdr worktree create --cwd $work --branch ABC-5/review-me --no-focus" \
  "$(grep '^herdr worktree create' "$MOCK_LOG")"
check "existing from linked: agent flags passed" \
  "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name ABC-5/review-me \
--effort low" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "existing from linked: linked worktree stays on its branch" ABC-1/old \
  "$(git -C "$d/linked" branch --show-current)"

# Existing branch with --base.
fresh_repo
push_branch ABC-5/review-me
run p ABC-5 --branch ABC-5/review-me --base origin/main
check "existing with --base: exit 1" 1 "$code"
check "existing bad options: no herdr call" "" "$(side_calls)"


# Agent lookup in the pane of this script. Each failure stops the script before the branch.
fresh_repo
MOCK_HARNESS=none run p ABC-0 'typo'
check "unknown harness: exit 1" 1 "$code"
check "unknown harness: message" "work-start: no integration for harness 'none'" "$err"
check "unknown harness: no branch" no "$(has_branch ABC-0/typo)"
fresh_repo
MOCK_HARNESS= run p ABC-0 'typo'
check "no agent: exit 1" 1 "$code"
check "no agent: message" "work-start: no agent in pane wL:p1" "$err"
check "no agent: no branch" no "$(has_branch ABC-0/typo)"
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_SESSION= summary=s cwd="$d/linked" run p ABC-2 'Second part'
check "stack no session id: exit 0" 0 "$code"
check "stack no session id: handoff has the summary and no id" \
  $'- Previous session: "ABC-1/old"\n\nSummary of the previous session:\ns' \
  "$(cat "$MOCK_SUBMIT" | tail -n4)"
fresh_repo
MOCK_HARNESS=plain NONO_CAP_FILE="$tmp/cap" AGENT_INTEGRATIONS="$tmp/two" run p ABC-0 'typo'
check "no sandbox start command: exit 1" 1 "$code"
check "no sandbox start command: message" \
  "work-start: no sandbox start command in $tmp/two/plain" "$err"
check "no sandbox start command: no branch" no "$(has_branch ABC-0/typo)"
fresh_repo
run p ABC-0 'typo' -- --dangerous
check "bad agent flag: exit 1" 1 "$code"
check "bad agent flag: adapter message" "work-start: fake: no start flag --dangerous" "$err"
check "bad agent flag: no branch" no "$(has_branch ABC-0/typo)"

# --harness: a caller outside an agent pane gives the harness. No lookup of the pane of this script.
fresh_repo
push_branch ABC-5/review-me
MOCK_HARNESS= run p ABC-5 'Review me' --branch ABC-5/review-me --no-track --harness fake
check "given harness: exit 0" 0 "$code"
check "given harness: agent of that harness started" \
  "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name [ABC-5] Review me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "given harness: no pane lookup" "" \
  "$(grep -e '^herdr pane current' -e '^herdr agent get' "$MOCK_LOG")"
fresh_repo
MOCK_HARNESS=plain run p ABC-5 --branch ABC-5/review-me --harness none
check "given unknown harness: exit 1" 1 "$code"
check "given unknown harness: message" "work-start: no integration for harness 'none'" "$err"
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p ABC-0 'typo' --harness fake
check "given harness in stack mode: exit 1" 1 "$code"
check "given harness in stack mode: no branch" no "$(has_branch ABC-0/typo)"
check "given harness in stack mode: message" "work-start: --harness and --skill need the new mode with no --split" "$err"
run p ABC-0 'typo' --split --harness fake
check "given harness in split mode: exit 1" 1 "$code"
check "given harness in split mode: message" "work-start: --harness and --skill need the new mode with no --split" "$err"
check "given harness in split mode: no branch" no "$(has_branch ABC-0/typo)"

# Existing mode with no --harness: the harness of the only integration. No lookup of the pane.
fresh_repo
push_branch ABC-5/review-me
MOCK_HARNESS= run p ABC-5 'Review me' --branch ABC-5/review-me --no-track
check "existing with no harness and one adapter: that harness" \
  "herdr agent start abc-5-review-me-wt-p1 --kind fake --pane wT:p1 -- --fake-name [ABC-5] Review me" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"
check "existing with no harness and one adapter: no pane lookup" "" \
  "$(grep -e '^herdr pane current' -e '^herdr agent get' "$MOCK_LOG")"
fresh_repo
push_branch ABC-5/review-me
AGENT_INTEGRATIONS="$tmp/two" run p ABC-5 'Review me' --branch ABC-5/review-me --no-track
check "existing with no harness and two adapters: exit 1" 1 "$code"
check "existing with no harness and two adapters: message asks for --harness" \
  "work-start: 2 integrations in $tmp/two: give the harness with --harness" "$err"
check "existing with no harness and two adapters: no herdr call" "" "$(side_calls)"

# --skill: the adapter gives the first prompt, and stdin gives none.
fresh_repo
push_branch ABC-5/review-me
run 'not a prompt' 'Review me' --branch ABC-5/review-me --no-track --skill review-pr https://g/mr/5
check "existing with --skill: exit 0" 0 "$code"
check "existing with --skill: the prompt is the adapter skill line and the classify line" \
  $'SKILL <review-pr> <https://g/mr/5>\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
check "existing with --skill and no PR: sets the role mine" "watchd work
watchd role mine" \
  "$(grep '^watchd' "$MOCK_LOG")"
fresh_repo
push_branch ABC-5/review-me
run 'not a prompt' 'Review me' --branch ABC-5/review-me --no-track \
  --skill review-pr 'https://x/1 focus on the API'
check "existing with --skill and spaces in the args: exit 0" 0 "$code"
check "existing with --skill and spaces in the args: the adapter gets one argument" \
  $'SKILL <review-pr> <https://x/1 focus on the API>\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
cwd="$d/linked" run p ABC-0 'typo' --skill review-pr https://g/mr/5
check "given skill in stack mode: exit 1" 1 "$code"
check "given skill in stack mode: message" "work-start: --harness and --skill need the new mode with no --split" "$err"
run p ABC-0 'typo' --split --skill review-pr https://g/mr/5
check "given skill in split mode: exit 1" 1 "$code"
check "given skill in split mode: message" "work-start: --harness and --skill need the new mode with no --split" "$err"

fresh_repo
MOCK_NO_PANE=1 run 'not a prompt' ABC-0 'route flaky mr 12' --placeholder ABC-0 \
  --skill review-pr https://g/mr/12
check "new mode accepts --skill with no pane: exit 0" 0 "$code"
check "new mode accepts --skill with no pane: branch" "ABC-0/route-flaky-mr-12" \
  "$(jq -r .branch <<<"$out")"
check "new mode accepts --skill with no pane: the prompt is the adapter skill line and the classify line" \
  $'SKILL <review-pr> <https://g/mr/12>\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
MOCK_NO_PANE=1 run p ABC-0 'route flaky mr 12' --placeholder ABC-0
check "new mode uses the default harness with no pane: exit 0" 0 "$code"
check "new mode uses the default harness with no pane: branch" "ABC-0/route-flaky-mr-12" \
  "$(jq -r .branch <<<"$out")"
check "new mode uses the default harness with no pane: agent of that harness started" \
  "herdr agent start abc-0-route-flaky-mr-12-wt-p1 --kind fake --pane wT:p1 -- --fake-name route flaky mr 12" \
  "$(grep '^herdr agent start' "$MOCK_LOG")"

# --role: sets the worktree role, also with --skill.
fresh_repo
push_branch ABC-5/bump-it
run '' 'Bump it' --branch ABC-5/bump-it --no-track --role bot --skill bump https://g/mr/5
check "role bot: exit 0" 0 "$code"
check "role bot: sets the role, no kind" "watchd work
watchd role bot" \
  "$(grep '^watchd' "$MOCK_LOG")"
check "role bot: the prompt has the classify line, no watch line" \
  $'SKILL <bump> <https://g/mr/5>\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/review-me
run '' 'Review me' --branch ABC-5/review-me --no-track --role theirs --skill review-pr https://g/mr/5
check "role theirs: exit 0" 0 "$code"
check "role theirs: sets the role, no kind" $'watchd work\nwatchd role theirs' \
  "$(grep '^watchd' "$MOCK_LOG")"
check "role theirs: no PR lookup" "" "$(grep '^glab' "$MOCK_LOG")"
check "role theirs: the prompt has no classify line and no watch line" \
  'SKILL <review-pr> <https://g/mr/5>' "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/debug-it
run '' 'Debug it' --branch ABC-5/debug-it --no-track --role mine --skill debug https://g/mr/5
check "role mine with skill: exit 0" 0 "$code"
check "role mine with skill: sets the role, no kind" "watchd work
watchd role mine" "$(grep '^watchd' "$MOCK_LOG")"
check "role mine with skill: the classify line, no watch line" \
  $'SKILL <debug> <https://g/mr/5>\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/bump-stdin
run '/bump https://g/mr/5' 'Bump stdin' --branch ABC-5/bump-stdin --no-track --role bot
check "role bot, stdin: exit 0" 0 "$code"
check "role bot, stdin: the prompt has the classify line, no watch line" \
  $'/bump https://g/mr/5\n'"$classify_line" "$(cat "$MOCK_PROMPT")"

pr_of() { printf '{"iid":5,"author":"%s"}' "$1"; }
fresh_repo
push_branch ABC-5/own
MOCK_PR=$(pr_of tester) MOCK_GLAB_USER=Tester run 'task' 'Own' --branch ABC-5/own --no-track
check "PR of the user: exit 0" 0 "$code"
check "PR of the user: sets the role mine, case-insensitive" "watchd work
watchd role mine" \
  "$(grep '^watchd' "$MOCK_LOG")"
check "PR of the user: looks up the PR of the branch" \
  "pr show ABC-5/own" "$(grep '^pr show' "$MOCK_LOG")"
check "PR of the user: the classify line, no watch line" $'task\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/bump
MOCK_PR=$(pr_of Renovate-Bot) MOCK_GLAB_USER=tester run 'task' 'Bump' --branch ABC-5/bump \
  --no-track
check "PR of a bot: exit 0" 0 "$code"
check "PR of a bot: sets the role bot, no kind" "watchd role bot" \
  "$(grep '^watchd [rk]' "$MOCK_LOG")"
check "PR of a bot: the prompt has the classify line, no watch line" \
  $'task\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/review
MOCK_PR=$(pr_of anna) MOCK_GLAB_USER=tester run '' 'Review' --branch ABC-5/review \
  --no-track --skill review-pr https://g/mr/5
check "PR of another person: exit 0" 0 "$code"
check "PR of another person: sets the role theirs, no kind" \
  'watchd role theirs' "$(grep '^watchd [rk]' "$MOCK_LOG")"
check "PR of another person: the prompt has no watch line" \
  'SKILL <review-pr> <https://g/mr/5>' "$(cat "$MOCK_PROMPT")"
fresh_repo
push_branch ABC-5/no-user
MOCK_PR=$(pr_of anna) run 'task' 'No user' --branch ABC-5/no-user --no-track
check "PR with no glab user: sets the role mine" "watchd work
watchd role mine" "$(grep '^watchd' "$MOCK_LOG")"
fresh_repo
push_branch ABC-5/no-pr
MOCK_GLAB_USER=tester run 'task' 'No PR' --branch ABC-5/no-pr --no-track
check "no PR: no user lookup" "" "$(grep '^glab api' "$MOCK_LOG")"

# --ticket-title: `watchd work` gets the title in each mode.
fresh_repo
run 'task' ABC-7 'Add login' --ticket-title 'Add login form'
check "new with a ticket title: watchd work has the title" \
  "watchd work --title Add login form" "$(grep '^watchd work' "$MOCK_LOG")"
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
: >"$MOCK_LOG"
summary=s cwd="$d/linked" run p ABC-8 'Next part' --ticket-title 'Next part'
check "stack with a ticket title: watchd work has the title" \
  "watchd work --title Next part" "$(grep '^watchd work' "$MOCK_LOG")"
: >"$MOCK_LOG"
summary=s cwd="$d/linked" run p ABC-9 'Other part' --split --ticket-title 'Other part'
check "split with a ticket title: watchd work has the title" \
  "watchd work --title Other part" "$(grep '^watchd work' "$MOCK_LOG")"
: >"$MOCK_LOG"
push_branch ABC-5/titled
MOCK_GLAB_USER=tester run 'task' ABC-5 'Titled' --branch ABC-5/titled --no-track --ticket-title 'Titled'
check "existing with a ticket title: watchd work has the title" \
  "watchd work --title Titled" "$(grep '^watchd work' "$MOCK_LOG")"

fresh_repo
run 'task' 'Fix typo'
check "no role: sets the role mine" "watchd work
watchd role mine" "$(grep '^watchd' "$MOCK_LOG")"
check "no role: the prompt is stdin and the classify line" $'task\n'"$classify_line" "$(cat "$MOCK_PROMPT")"
fresh_repo
MOCK_KINDS='' run 'task' 'Fix typo'
check "no kinds in the config: exit 0" 0 "$code"
check "no kinds in the config: the prompt is only stdin" task "$(cat "$MOCK_PROMPT")"
fresh_repo
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_KINDS='' summary=s cwd="$d/linked" run 'task' ABC-2 'Next part'
check "no kinds in the config, stack mode: no line about a workflow" 0 \
  "$(grep -c 'entry phase' "$MOCK_SUBMIT")"
fresh_repo
MOCK_CONFIG_FAIL='bad key' run 'task' ABC-2 'Fix typo'
check "invalid config: exit 1 with its error" "1 work-start: watchd: bad key" "$code $err"
check "invalid config: no branch" no "$(has_branch ABC-2/fix-typo)"
git -C "$work" worktree add -q "$d/linked" -b ABC-1/old
MOCK_CONFIG_FAIL='bad key' summary=s cwd="$d/linked" run 'task' ABC-2 'Next part'
check "invalid config, stack mode: exit 1" 1 "$code"
check "invalid config, stack mode: no branch" no "$(has_branch ABC-2/next-part)"
fresh_repo
run 'task' 'Fix typo two' --role foo
check "role foo: exit 1" 1 "$code"
check "role foo: message" "work-start: --role needs mine, theirs, or bot" "$err"
run 'task' 'Fix typo three' --role ''
check "empty role: exit 1" 1 "$code"

exit $fail
