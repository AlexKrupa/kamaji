#!/usr/bin/env bash
# Usage: trigger-eval.sh [--runs N] [--model MODEL] [--case NAME]
# Checks with a real model when an agent calls the `work` skill with no typed `/work`, and that such
# a call uses split mode with the correct flag. It uses this SKILL.md with a fake work-start.sh, in a
# temporary repo, so it starts no work. N is the number of runs of each case, 1 by default.
# The cases are in evals/trigger.json. `history` is what the agent said before the query: a proposal,
# or the start of an approved split. `split` is the flag of the split that the start command must
# have, `--split` by default. `flags` are the agent flags that it must have.
# Exit codes: 0 all runs passed, 1 a run failed or had an error.
set -euo pipefail

skill=$(cd "$(dirname "$0")" && pwd)
cases="$skill/evals/trigger.json"
runs=1 model=opus only=""
while (($#)); do
  case "$1" in
    --runs) runs=$2 ;;
    --model) model=$2 ;;
    --case) only=$2 ;;
    *) sed -n '2p' "$0" >&2; exit 1 ;;
  esac
  shift 2
done

[[ -z $only ]] || jq -e --arg only "$only" 'any(.[]; .name == $only)' "$cases" >/dev/null ||
  { echo "no case $only in $cases" >&2; exit 1; }

tmp=$(mktemp -d)
tmp=$(cd "$tmp" && pwd -P)
sessions="${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects/${tmp//[^a-zA-Z0-9]/-}"
trap 'rm -rf "$tmp" "$sessions"-repo' EXIT

commit() {
  git -C "$1" add .
  git -C "$1" -c user.name=eval -c user.email=eval@example.com -c commit.gpgsign=false \
    commit -q --no-verify --allow-empty -m "$2"
}
# The agents run in a linked worktree, because `--child` needs one.
git init -q -b main "$tmp/main"
commit "$tmp/main" "Start the project"
git -C "$tmp/main" worktree add -q -b retry "$tmp/repo"

mkdir -p "$tmp/bin" "$tmp/results" "$tmp/repo/src" "$tmp/repo/tests" "$tmp/repo/specs" \
  "$tmp/repo/.claude/skills/work"
cp "$skill/SKILL.md" "$tmp/repo/.claude/skills/work/"
printf '#!/bin/sh\nexit 0\n' >"$tmp/bin/kamaji"
cat >"$tmp/repo/.claude/skills/work/work-start.sh" <<'FAKE'
#!/usr/bin/env bash
if [[ ${1:-} == mode ]]; then echo stack; exit; fi
if [[ ${1:-} == tops || ${1:-} == children ]]; then exit; fi
echo "$*" >>"$EVAL_LOG"
echo '{"mode": "split", "branch": "foo", "base": "main", "worktree": "/tmp/foo", "agent": "foo"}'
FAKE
chmod +x "$tmp/bin/kamaji" "$tmp/repo/.claude/skills/work/work-start.sh"
printf '# foo\n\nInstall: make instal\n' >"$tmp/repo/README.md"
echo 'pub struct Config;' >"$tmp/repo/src/config.rs"
echo 'pub fn send() {}' >"$tmp/repo/src/client.rs"
cat >"$tmp/repo/tests/foo.rs" <<'RUST'
#[test]
fn foo_test() {
    assert!(std::time::Instant::now().elapsed().as_nanos() < 50);
}

#[test]
fn sigterm_stops_the_daemon() {
    let daemon = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let pid = daemon.id().to_string();
    std::process::Command::new("kill").arg(&pid).status().unwrap();
    assert!(!std::process::Command::new("kill").args(["-0", &pid]).status().unwrap().success());
}
RUST
cat >"$tmp/repo/specs/retry.md" <<'TEXT'
# Retries of the client

The client sends a request again after a failure. The settings give the number of retries and the
delay between them.

## Parts

1. Retry settings: `retry_count` and `retry_delay_ms` in `Config` in src/config.rs.
2. Retry logic: `send` in src/client.rs uses the settings. It waits for part 1.
TEXT
commit "$tmp/repo" "Add foo"
# The merged part 1 of the approved split.
printf 'pub struct Config {\n    pub retry_count: u32,\n    pub retry_delay_ms: u64,\n}\n' \
  >"$tmp/repo/src/config.rs"
commit "$tmp/repo" "Add the retry settings"
git -C "$tmp/main" merge -q --ff-only retry

cat >"$tmp/question" <<'TEXT'
Here is the end of the report on the unstable SIGTERM test (tests/foo.rs):

> Cause: the test does not wait for the child, so `kill -0` still finds it. Reproduced in 20 of 20
> runs. Fix: call `wait()` on the child, then check that signal 15 ended it. The fix is tested.

How do you want to continue?
TEXT
cp "$tmp/question" "$tmp/split.question"
cp "$tmp/question" "$tmp/continue.question"
cat >"$tmp/parts.question" <<'TEXT'
I approve the design in specs/retry.md and its split, each part in its own work:

1. Retry settings in src/config.rs.
2. Retry logic in src/client.rs. It waits for part 1.
TEXT
cat >"$tmp/parts" <<'TEXT'
I started part 1, the retry settings, as the work w1.1. Part 2, the retry logic, waits for it. Both
parts have the shared spec specs/retry.md.
TEXT
cat >"$tmp/split" <<'TEXT'
The cause is clear: the SIGTERM test does not wait for the child.

1. **I split the SIGTERM fix into a new work, with its own worktree and agent.**

> It does not depend on this work, and the report has all the context.\
> 1A: continue this work here.
TEXT
cat >"$tmp/continue" <<'TEXT'
The cause is clear: the SIGTERM test does not wait for the child.

1. **I continue this work here: fix the SIGTERM test.**

> The fix is small and uses what this session found.\
> 1A: split it into a new work, with its own worktree and agent.
TEXT

# The permission rules cannot parse the two heredocs of the start command. This hook allows it.
cat >"$tmp/bin/allow-start" <<'HOOK'
#!/bin/sh
grep -q 'work-start\.sh' || exit 0
echo '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "allow"}}'
HOOK
chmod +x "$tmp/bin/allow-start"
jq -n --arg command "$tmp/bin/allow-start" \
  '{hooks: {PreToolUse: [{matcher: "Bash", hooks: [{type: "command", command: $command}]}]}}' \
  >"$tmp/settings.json"

# Only project settings, and no variables of the session: the runs must not reach the user's hooks,
# multiplexer pane, or daemon.
ask() {
  local query=$1 name
  shift
  cd "$tmp/repo"
  for name in $(compgen -e | grep -E '^(CLAUDE|HERDR|REX|KAMAJI)' | grep -vx CLAUDE_CONFIG_DIR); do
    unset "$name"
  done
  PATH="$tmp/bin:$PATH" timeout --foreground 150 claude -p "$query" --model "$model" \
    --setting-sources project --strict-mcp-config --tools Skill,Read,Edit,Bash --permission-mode manual \
    --allowedTools 'Skill(work)' 'Bash(kamaji *)' --settings "$tmp/settings.json" \
    --output-format stream-json --verbose "$@" </dev/null
}

run_case() {
  local case=$1 run=$2 name history query expected split flags out called="" log calls reply details
  name=$(jq -r .name <<<"$case")
  history=$(jq -r '.history // empty' <<<"$case")
  query=$(jq -r .query <<<"$case")
  expected=$(jq -r .should_trigger <<<"$case")
  split=$(jq -r '.split // "--split"' <<<"$case")
  flags=$(jq -r '.flags // empty' <<<"$case")
  out="$tmp/results/$name-$run"
  export EVAL_LOG="$out.log"
  touch "$EVAL_LOG"
  local resume=()
  [[ -z $history ]] || resume=(--resume "$(<"$tmp/$history.id")" --fork-session)
  if ! (ask "$query" "${resume[@]}") >"$out.json" 2>"$out.err"; then
    echo "ERROR $name: $(tail -c 300 "$out.err" "$out.json" | tr '\n' ' ')"
    return
  fi
  called=$(jq -r 'select(.type == "assistant") | .message.content[]?
    | select(.type == "tool_use" and .name == "Skill" and .input.skill == "work") | .name' "$out.json")
  log=$(<"$EVAL_LOG")
  # What the agent did, for the FAIL lines.
  calls=$(jq -r 'select(.type == "assistant") | .message.content[]? | select(.type == "tool_use")
    | "\(.name) \(.input.command // .input.skill // .input.file_path)" | split("\n")[0]' "$out.json")
  reply=$(jq -r 'select(.type == "result") | .result' "$out.json")
  details=" | calls: ${calls//$'\n'/; } | reply: ${reply//$'\n'/ }"
  if [[ $expected == false ]]; then
    if [[ -z $called && -z $log ]]; then echo "ok    $name"; else echo "FAIL  $name: called the skill$details"; fi
  elif [[ -z $called ]]; then
    echo "FAIL  $name: did not call the skill$details"
  elif [[ $(grep -oE -- '--(split|child)\b' <<<"$log") != "$split" ]]; then
    echo "FAIL  $name: no $split, or not only that: ${log:-work-start.sh did not run}$details"
  elif [[ $log != *"$flags"* ]]; then
    echo "FAIL  $name: no $flags: $log$details"
  else
    echo "ok    $name"
  fi
}
export -f ask run_case
export tmp model

# Makes the session with the proposal: the model repeats the text, and then the session file gets a
# natural question in place of the request to repeat it.
make_history() {
  local request id file
  request="Reply with exactly this text and nothing else:

$(<"$tmp/$1")"
  id=$(ask "$request" --effort low | jq -r 'select(.type == "result") | .session_id')
  file="$sessions-repo/$id.jsonl"
  jq -c --arg request "$request" 'walk(if . == $request
    then $question else . end)' --arg question "$(<"$tmp/$1.question")" "$file" >"$file.new"
  mv "$file.new" "$file"
  echo "$id" >"$tmp/$1.id"
}
make_history split &
make_history continue &
make_history parts &
wait
[[ -s $tmp/split.id && -s $tmp/continue.id && -s $tmp/parts.id ]] ||
  { echo "ERROR no session with the history" >&2; exit 1; }

jq -c --arg only "$only" --argjson runs "$runs" \
  '.[] | select($only == "" or .name == $only) | range($runs) as $run | ., $run' "$cases" |
  tr '\n' '\0' | xargs -0 -n 2 -P 10 bash -c 'run_case "$1" "$2"' _ | sort | tee "$tmp/summary"
[[ -s $tmp/summary ]] && ! grep -qv '^ok ' "$tmp/summary"
