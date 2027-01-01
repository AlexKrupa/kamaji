#!/usr/bin/env bash
# Usage: work-start.sh mode
#        work-start.sh tops
#        work-start.sh children
#        work-start.sh [<ticket-id>] <slug-text> [--base REF] [--placeholder ID]
#          [--split | --child] [--role ROLE] [--ticket-title TITLE] [-- <agent flags>...]
#        work-start.sh [<ticket-id>] <slug-text> [--placeholder ID] [--harness HARNESS]
#          [--skill SKILL ARGS] [--role ROLE] [--ticket-title TITLE] [--whole-slug]
#          [-- <agent flags>...]
#        work-start.sh [<ticket-id>] <slug-text> [--onto BRANCH] [--placeholder ID] [--pr URL]
#          [--role ROLE] [--ticket-title TITLE]
#        work-start.sh [<ticket-id>] [<title>] --branch NAME [--reset-local] [--no-track]
#          [--harness HARNESS] [--skill SKILL ARGS] [--role ROLE] [--ticket-title TITLE]
#          [-- <agent flags>...]
# Starts work on a ticket, or work with no ticket. Reads the first prompt on stdin.
# `kamaji branch-name` gives the name of a new branch from the ticket id, if any, and the slug.
# The slug is cut at 40 characters, except with --whole-slug: the end of a route title makes it unique.
# Session name: "[<ticket-id>] <slug-text>", only "<slug-text>" for the placeholder ID or no ticket
# id. One positional argument is the slug text.
# In existing mode: "[<ticket-id>] <title>", "<title>" with no ticket id (one positional argument
# is the title), or NAME with no title. A leading "Draft: " and ticket id ("[<ticket-id>] ",
# "<ticket-id>: ", "<ticket-id> ") of the title go.
# In new and stack mode, the agent in the multiplexer pane of this script gives the harness of the
# new agent. In new mode with no --split or --child, --harness HARNESS gives it, and with no
# multiplexer pane the harness of the only integration gives it.
# In existing mode, --harness HARNESS gives it, else the harness of the only integration. Existing
# mode has no pane lookup. bin/agent-lib.sh finds the integration of that harness, and its adapter
# gives the agent arguments. In existing mode and in new mode with no --split or --child, --skill
# SKILL ARGS gives the first prompt in place of stdin: the adapter line that runs the skill SKILL
# with ARGS, one argument.
# "mode" prints the mode of the current folder: new, stack, or here (outside a git repo). /work does
# the work of mode "here" in its own session, with no call of this script.
# Mode "new" (main worktree): creates the branch from trunk (origin/HEAD) after a fast-forward, or
# from the remote ref REF. Tracks it on trunk with git-spice. Opens it as a new workspace, starts an
# agent there, and submits the prompt. --split and --child select this mode in a linked worktree too.
# Then the prompt gets a handoff: the current branch, the session id of the agent in the pane (left
# out if the multiplexer gives none), with --child that the new work is a child, and the summary on
# fd 3.
# --split starts an independent work. --child starts a child of the active work of the current
# worktree, and is an error in the main worktree.
# "tops" prints the top branches of the git-spice stack above the current branch, one on each
# line. No output: no branch is above the current branch.
# "children" prints the id and the title of each open child work of the works of the current
# worktree, one on each line. No output also if kamaji does not run or does not know the worktree.
# Mode "stack" (linked worktree): creates the branch with git-spice on top of the current branch, or
# on top of BRANCH. Adds a handoff to the prompt: the stack base, the session id of the agent in
# the pane (left out if the multiplexer gives none), the PR of the current branch (URL, else from
# `kamaji pr show`), the files with the ticket id of the old work (`kamaji ticket`) in the folders
# that `kamaji artifact --folders` prints, and the summary on fd 3.
# Then calls `kamaji submit-after-turn`: after the turn, kamaji clears this agent session, renames
# it, and submits the prompt.
# Mode "existing" (--branch, from any worktree): fast-forwards the local branch NAME to origin, or
# creates it from origin. Then the same as "new" mode. --no-track skips the git-spice tracking, for
# the branch of another person. A worktree of NAME is used again. A workspace that is open already
# stops the script, except after an unfinished start. --reset-local first moves a local NAME to the
# origin tip, also in a worktree with no local changes. The local commits go. With no --reset-local,
# a local NAME that diverged from origin moves to the origin tip only if it is the head of a merged
# PR of NAME and its worktree has no local changes: a bot can reuse the branch name of a merged PR.
# In each mode, `kamaji work` starts a new work in the worktree of the branch, before `kamaji role`.
# It gets the ticket id with `--ticket`, except the placeholder ID. --ticket-title TITLE gives it
# the title of the ticket, with `--title`. The session name is its title, with `--name`. With
# --child it also gets the current worktree with `--parent`.
# --role ROLE (mine, theirs, or bot) is the role of the worktree, set with `kamaji role`. With no
# --role, existing mode gets the role from `kamaji pr role`, which reads the author of the open PR of
# the branch. No PR or an error of the lookup gives mine. Other modes default to mine. For mine and
# bot, the first prompt gets a line after its first text: read references/workflow.md and classify
# the work before the entry phase. Theirs work has no kind. If `kamaji config get kinds` prints
# nothing, there is no such line.
# New and existing mode mark the branch in the git config until the prompt is submitted. A start on a
# marked branch continues the failed one: it uses the branch, the worktree, and the workspace that
# exist. If the pane has an agent, it only submits the prompt. A nono sandbox cannot write the git
# config, so a start there has no mark.
# In a nono sandbox, new and existing mode start the agent with the start-* command of the
# integration, and the only agent flag is --effort.
# Prints JSON: mode, branch, base, tracked, worktree, pane_id, and in new and existing mode
# workspace_id, agent.
# Exit codes: 0 ok, 1 error, 4 agent not ready, 5 the branch is open in a workspace already, and its
# start finished or its agent works. The stderr text of an error after the branch exists ends with
# "(branch <branch> stays)".
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd -P)
kamaji_root=$(cd -P "$(dirname "$0")/../.." && pwd)
bin=$kamaji_root/bin
# shellcheck source=../../bin/git-lib.sh
source "$bin/git-lib.sh"
# shellcheck source=../../bin/agent-lib.sh
source "$bin/agent-lib.sh"
watch_client=${KAMAJI:-$HOME/.local/bin/kamaji}
spice_ref=refs/spice/data

die() { echo "work-start: $1" >&2; exit 1; }
fail() { echo "work-start: $1 (branch $branch stays)" >&2; exit 1; }

# The mark of an unfinished start: "created", or "registered" after `register_work`. Empty: no mark.
# Git deletes this config key with the branch.
start_mark() { git config --local --get "branch.$branch.kamaji-unfinished-start" || true; }
# A failed write must not stop the start: a nono sandbox cannot write the git config.
mark_start() {
  git config --local "branch.$branch.kamaji-unfinished-start" "$1" 2>/dev/null || true
}
unmark_start() {
  git config --local --unset "branch.$branch.kamaji-unfinished-start" 2>/dev/null || true
}

# "new" in the main worktree, "stack" in a linked worktree, "here" outside a git repo.
mode_of() {
  git rev-parse --git-dir >/dev/null 2>&1 || { echo here; return; }
  local git_dir common_dir
  git_dir=$(cd "$(git rev-parse --git-dir)" && pwd -P)
  common_dir=$(cd "$(git rev-parse --git-common-dir)" && pwd -P)
  if [[ $git_dir == "$common_dir" ]]; then echo new; else echo stack; fi
}

# short_slug <text> <max length>: the slug of the text. Longer than the max length: cut at a word
# end.
short_slug() {
  local s max=$2
  s=$(slugify "$1")
  if ((${#s} > max)); then
    if [[ ${s:max:1} == - ]]; then
      s=${s:0:max}
    else
      s=${s:0:max}
      [[ $s != *-* ]] || s=${s%-*}
    fi
  fi
  printf '%s' "$s"
}

# The work and the role are only for the herdr sidebar, the band, and the watch: an error does not
# stop the work.
register_work() {
  local work_args=(--name "$title")
  [[ -z $ticket || $ticket == "$placeholder" ]] || work_args+=(--ticket "$ticket")
  [[ -z $ticket_title ]] || work_args+=(--title "$ticket_title")
  [[ -z $child ]] || work_args+=(--parent "$(git rev-parse --show-toplevel)")
  (cd "$1" && "$watch_client" work "${work_args[@]}") >/dev/null 2>&1 || true
  (cd "$1" && "$watch_client" role "$role") >/dev/null 2>&1 || true
}

# `kamaji works` does not list each ended or replaced parent, so its id comes from the state.
open_children() {
  local own
  own=$("$watch_client" debug state 2>/dev/null \
    | jq -r --arg path "$(git rev-parse --show-toplevel)" \
      '[.worktrees[$path].works[]?.work_id // empty] | join(" ")') || return 0
  "$watch_client" works 2>/dev/null | awk -F '\t' -v own="$own" '
    BEGIN { count = split(own, ids, " "); for (i = 1; i <= count; i++) is_own[ids[i]] = 1 }
    { parent = $1; sub(/\.?[^.]*$/, "", parent) }
    parent in is_own && $2 !~ /^(done|closed|removed)$/ { print $1, $3 }' || true
}

add_role_lines() {
  if [[ $role != theirs && -n $kinds ]]; then
    prompt+=$'\n'"Before the entry phase, read \`$kamaji_root/references/workflow.md\` and run \`classify\`, then record the kind with \`kamaji kind <kind>\`."
  fi
}

if [[ ${1:-} == mode && $# -eq 1 ]]; then mode_of; exit 0; fi
git rev-parse --git-dir >/dev/null 2>&1 || die "not in a git repo: $PWD"
if [[ ${1:-} == children && $# -eq 1 ]]; then open_children; exit 0; fi
if [[ ${1:-} == tops && $# -eq 1 ]]; then
  current=$(git branch --show-current)
  log=$(git-spice log short --json --no-cr-status --no-cr-comments) \
    || die "git-spice log short failed"
  jq -rs --arg cur "$current" '
    (map({key: .name, value: [.ups[]?.name]}) | from_entries) as $ups
    | def tops: if ($ups[.] // []) == [] then . else $ups[.][] | tops end;
    ($ups[$cur] // [])[] | tops' <<<"$log"
  exit 0
fi

ticket="" text="" base="" existing="" onto="" pr="" placeholder="" split="" child=""
reset_local="" no_track="" whole_slug="" harness="" skill="" skill_args="" role="" ticket_title=""
agent_args=()
while (($#)); do
  case "$1" in
    --base) [[ $# -ge 2 ]] || die "--base needs a ref"; base=$2; shift 2 ;;
    --branch) [[ $# -ge 2 ]] || die "--branch needs a name"; existing=$2; shift 2 ;;
    --onto) [[ $# -ge 2 ]] || die "--onto needs a branch"; onto=$2; shift 2 ;;
    --pr) [[ $# -ge 2 ]] || die "--pr needs a URL"; pr=$2; shift 2 ;;
    --placeholder) [[ $# -ge 2 ]] || die "--placeholder needs an id"; placeholder=$2; shift 2 ;;
    --split) split=1; shift ;;
    --child) child=1; shift ;;
    --reset-local) reset_local=1; shift ;;
    --no-track) no_track=1; shift ;;
    --whole-slug) whole_slug=1; shift ;;
    --harness) [[ $# -ge 2 ]] || die "--harness needs a harness"; harness=$2; shift 2 ;;
    --skill)
      [[ $# -ge 3 ]] || die "--skill needs a skill and args"
      skill=$2; skill_args=$3; shift 3 ;;
    --role)
      [[ $# -ge 2 && -n $2 ]] || die "--role needs mine, theirs, or bot"
      role=$2; shift 2 ;;
    --ticket-title) [[ $# -ge 2 ]] || die "--ticket-title needs a title"; ticket_title=$2; shift 2 ;;
    --) shift; agent_args=("$@"); break ;;
    -*) die "unknown option: $1" ;;
    *)
      if [[ -z $ticket ]]; then ticket=$1
      elif [[ -z $text ]]; then text=$1
      else die "unexpected argument: $1"; fi
      shift ;;
  esac
done

[[ -z $role || $role == mine || $role == theirs || $role == bot ]] || die "--role needs mine, theirs, or bot"
[[ -z $split || -z $child ]] || die "use --split or --child, not both"
if [[ -n $child ]]; then
  [[ $(mode_of) == stack ]] \
    || die "--child needs a linked worktree: use --split in the main worktree"
  # A child starts as a split does: in new mode, with a handoff.
  split=1
fi
if [[ -n $existing ]]; then mode=existing
elif [[ -n $split ]]; then mode=new
else mode=$(mode_of); fi
if [[ $mode == existing ]]; then
  [[ -z $base$split ]] \
    || die "usage: work-start.sh [<ticket-id>] [<title>] --branch NAME [--reset-local] [--no-track]\
 [--harness HARNESS] [--skill SKILL ARGS] [--role ROLE] [-- <agent flags>...]"
  branch=$existing
  # One positional argument is the title.
  if [[ -n $ticket && -z $text ]]; then text=$ticket; ticket=""; fi
  # A PR title can start with the draft marker and the ticket id.
  text=${text#Draft: }
  if [[ -n $ticket ]]; then
    for prefix in "[$ticket] " "$ticket: " "$ticket "; do text=${text#"$prefix"}; done
  fi
  if [[ -z $text ]]; then title=$branch
  elif [[ -n $ticket ]]; then title="[$ticket] $text"
  else title=$text; fi
else
  # One positional argument is the slug text.
  if [[ -n $ticket && -z $text ]]; then text=$ticket; ticket=""; fi
  [[ -n $text && -z $reset_local$no_track ]] \
    || die "usage: work-start.sh [<ticket-id>] <slug-text> [--base REF] [-- <agent flags>...]"
  [[ -z $harness$skill || ( -z $split && $mode == new ) ]] \
    || die "--harness and --skill need the new mode with no --split or --child"
  if [[ -n $whole_slug ]]; then slug=$(slugify "$text"); else slug=$(short_slug "$text" 40); fi
  [[ -n $slug ]] || die "slug text has no letters or digits: $text"
  if [[ -z $ticket || $ticket == "$placeholder" ]]; then title=$text
  else title="[$ticket] $text"; fi
  id_args=()
  [[ -z $ticket ]] || id_args=(--ticket "$ticket")
  branch=$("$watch_client" branch-name "${id_args[@]}" "$slug" 2>&1) || die "$branch"
fi
git check-ref-format --branch "$branch" >/dev/null 2>&1 || die "not a valid branch name: $branch"
# An invalid config stops the script before the first change.
kinds=$("$watch_client" config get kinds 2>&1) || die "$kinds"
start_effort=""
if [[ -n ${NONO_CAP_FILE:-} ]] && ((${#agent_args[@]})); then
  [[ ${#agent_args[@]} -eq 2 && ${agent_args[0]} == --effort ]] \
    || die "in a nono sandbox, the only agent flag is --effort <level>, not: ${agent_args[*]}"
  start_effort=${agent_args[1]}
fi

if [[ $mode == existing && -z $harness ]]; then harness=$(agent_default_harness) || exit 1; fi
pane=""
handoff_needed=""
if [[ -n $split || $mode == stack ]]; then handoff_needed=1; fi
if [[ -z $harness || -n $handoff_needed ]]; then
  if ! pane=$("$bin/mux.sh" pane-current); then
    [[ -z $handoff_needed ]] || die "cannot find the multiplexer pane of this session"
    harness=$(agent_default_harness) || exit 1
  fi
fi
[[ -n $harness ]] || harness=$(harness "$pane") || exit 1
adapter=$(agent_adapter "$harness") || exit 1
session=""
summary=""
if [[ -n $handoff_needed ]]; then
  # No session id (Rex) is no error: the handoff leaves it out.
  session=$("$bin/mux.sh" agent-session "$pane" 2>/dev/null) || session=""
  summary=$(cat 2>/dev/null <&3) || true
  [[ -n $summary ]] || die "the handoff needs the summary on fd 3"
fi
if [[ $mode != stack ]]; then
  if [[ -n ${NONO_CAP_FILE:-} ]]; then
    starter=""
    for file in "$(dirname "$adapter")"/start-*; do
      if [[ -e $file && $file != *.test.sh ]]; then starter=$file; fi
    done
    [[ -n $starter ]] || die "no sandbox start command in $(dirname "$adapter")"
  else
    out=$("$adapter" start-args "$title" "${agent_args[@]}" 2>&1) || die "$out"
    mapfile -t start_args <<<"$out"
  fi
fi
if [[ -n $skill ]]; then
  prompt=$("$adapter" skill "$skill" "$skill_args" 2>&1) || die "$prompt"
else
  prompt=$(cat)
  [[ -n $prompt ]] || die "no prompt text on stdin"
fi
if [[ $mode != existing ]]; then
  role=${role:-mine}
  add_role_lines
fi
mark=""
if git show-ref --verify --quiet "refs/heads/$branch"; then
  [[ $mode == stack ]] || mark=$(start_mark)
  [[ $mode == existing || -n $mark ]] || die "branch exists: $branch"
fi

if [[ $mode == stack ]]; then
  [[ -z $base ]] || die "--base does not apply in a linked worktree"
  ((${#agent_args[@]} == 0)) || die "agent flags do not apply in a linked worktree"
  [[ -z $(git status --porcelain) ]] || die "the worktree has changes: the old work is not done"
  old=$(git branch --show-current)
  [[ -n $old ]] || die "detached HEAD: check out a branch first"
  # `kamaji ticket` prints the ticket of the new work after `register_work`.
  old_ticket=$("$watch_client" ticket 2>/dev/null) || old_ticket=""

  base=${onto:-$old}
  create=(git-spice branch create "$branch" --no-commit)
  [[ -z $onto ]] || create+=(--target "$onto")
  if ! out=$("${create[@]}" 2>&1); then
    if git show-ref --verify --quiet "refs/heads/$branch"; then
      fail "git-spice branch create failed: $out"
    fi
    die "git-spice branch create failed: $out"
  fi
  register_work "$PWD"

  handoff="---
Handoff from the previous session in this worktree:
- Branch \`$branch\` is stacked on \`$base\` (git-spice). Compare against \`$base\`, not \
trunk."
  handoff+=$'\n'"- Previous session: \"$old\"${session:+, id $session}"
  if [[ -z $pr ]]; then
    pr=$("$watch_client" pr show "$old" 2>/dev/null | jq -r .web_url) || pr=""
  fi
  [[ -z $pr ]] || handoff+=$'\n'"- PR of \`$old\`: $pr"
  if [[ -n $old_ticket ]]; then
    ai=$("$watch_client" artifacts-root)
    files=()
    while IFS= read -r folder; do
      for f in "$ai/$folder"/*-"$old_ticket"-*; do
        # An id such as `12` can also match the date at the start of the name.
        name=${f##*/}
        name=-${name#[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]-}
        [[ ! -e $f || $name != *-"$old_ticket"-* ]] || files+=("$f")
      done
    done < <("$watch_client" artifact --folders)
    if ((${#files[@]})); then
      handoff+=$'\n- Related files:'
      for f in "${files[@]}"; do handoff+=$'\n'"  - $f"; done
    fi
  fi
  handoff+=$'\n\nSummary of the previous session:\n'"$summary"
  prompt+=$'\n\n'"$handoff"

  "$watch_client" submit-after-turn "$pane" --clear "$old" "rename $title" <<<"$prompt" \
    || fail "the prompt is not submitted"
  jq -n --arg branch "$branch" --arg base "$base" --arg pane "$pane" \
    --arg worktree "$(git rev-parse --show-toplevel)" \
    '{mode: "stack", branch: $branch, base: $base, tracked: true, worktree: $worktree,
      pane_id: $pane}'
  exit 0
fi
[[ -z $onto$pr ]] || die "--onto and --pr apply only in a linked worktree"

# Opens the worktree of the branch. A workspace that is open already stops the script, except after
# an unfinished start. Sets worktree, workspace, pane, and has_agent.
has_agent=""
open_worktree() {
  local opened agents status
  # The removal of the worktree ended its work, so the new worktree needs a new one.
  [[ -z $mark || -n $(worktree_of "$branch") ]] || mark=created
  # Stdout only: a stderr warning of a success is not JSON. A failure shows its own stderr.
  opened=$("$here/worktree.sh" "$branch" --repo "$main") || fail "worktree.sh failed"
  worktree=$(jq -r '.path' <<<"$opened")
  workspace=$(jq -r '.workspace_id' <<<"$opened")
  pane=$(jq -r '.root_pane_id' <<<"$opened")
  [[ -z $pane ]] || return 0
  if [[ -n $mark ]]; then
    pane=$("$bin/mux.sh" workspace-first-pane "$workspace") || fail "workspace-first-pane failed"
    agents=$("$bin/mux.sh" agent-list) || fail "agent-list failed"
    status=$(awk -F '\t' -v pane="$pane" '$1 == pane { print $2; exit }' <<<"$agents")
    [[ -z $status ]] || has_agent=1
    [[ $status == working ]] || return 0
  fi
  echo "work-start: $branch is open in workspace $workspace already" >&2
  exit 5
}

# A second `kamaji work` for one start makes a second work.
register_start() {
  [[ $mark != registered ]] || return 0
  register_work "$worktree"
  mark_start registered
}

origin_head() { git symbolic-ref --quiet --short refs/remotes/origin/HEAD; }
ref=$(origin_head || { git remote set-head origin --auto >/dev/null 2>&1 && origin_head; }) \
  || die "cannot find trunk: origin/HEAD is not set"
default=${ref#origin/}


main=$(worktree_of "$default")
[[ -n $main ]] || die "no worktree has $default checked out"

# kamaji finds the stack of a branch from its git-spice tracking on trunk.
track() {
  git show-ref --verify --quiet "$spice_ref" \
    || git-spice -C "$main" repo init --trunk "$default" --remote origin --no-prompt \
      >/dev/null 2>&1 \
    || fail "git-spice repo init failed"
  git-spice -C "$main" branch track "$branch" --base "$default" >/dev/null 2>&1 \
    || fail "git-spice branch track failed"
}

reset_branch() {
  local checkout
  checkout=$(worktree_of "$branch")
  if [[ -n $checkout ]]; then
    [[ -z $(git -C "$checkout" status --porcelain) ]] \
      || die "cannot reset $branch: $checkout has local changes"
    git -C "$checkout" reset --hard --quiet "origin/$branch"
  else
    git -C "$main" branch --force --quiet "$branch" "origin/$branch"
  fi
}

# True if the local branch is the head of a merged PR of the branch, with no local changes in its
# worktree. The forge keeps the PR head. Thus a reset loses no commit.
merged_head() {
  local checkout tip
  checkout=$(worktree_of "$branch")
  [[ -z $checkout || -z $(git -C "$checkout" status --porcelain) ]] || return 1
  tip=$(git -C "$main" rev-parse "refs/heads/$branch")
  (cd "$main" && "$watch_client" pr merged "$branch" "$tip" >/dev/null 2>&1)
}

if [[ $mode == existing ]]; then
  if git -C "$main" ls-remote --exit-code --heads origin "refs/heads/$branch" >/dev/null 2>&1; then
    if [[ -n $reset_local ]]; then
      git -C "$main" fetch --quiet origin "$branch" || die "git fetch origin $branch failed"
      reset_branch
    fi
    # The fetch updates origin/<branch> also when the branches diverged.
    if ! out=$(cd "$main" && "$watch_client" pr fetch "$branch" 2>&1); then
      if [[ $out != *diverged* ]] || ! merged_head; then die "cannot update $branch: $out"; fi
      reset_branch
    fi
  elif ! git -C "$main" show-ref --verify --quiet "refs/heads/$branch"; then
    die "branch not found in the local repo or on origin: $branch"
  fi
  tracked=false
  if [[ -z $no_track ]]; then
    track
    tracked=true
  fi

  open_worktree
  role=${role:-$("$watch_client" pr role "$branch" 2>/dev/null || echo mine)}
  add_role_lines
  register_start
else
  git -C "$main" fetch --quiet origin || die "git fetch origin failed"

  if [[ -z $base ]]; then
    git -C "$main" merge --ff-only --quiet "origin/$default" >/dev/null 2>&1 \
      || die "cannot fast-forward $default to origin/$default in $main"
    base=$default
  else
    if git -C "$main" show-ref --verify --quiet "refs/heads/$base"; then
      die "base $base is a local branch: stack it in its worktree with /work"
    fi
    git -C "$main" rev-parse --verify --quiet "$base^{commit}" >/dev/null \
      || die "base not found: $base"
  fi

  if [[ -z $mark ]]; then
    # No checkout: the main worktree stays on trunk.
    git -C "$main" branch --no-track "$branch" "$base" >/dev/null \
      || die "git branch failed: $branch"
    mark_start created
  fi

  # git-spice needs a local base branch, so a remote base gets no tracking.
  tracked=false
  if [[ $base == "$default" ]]; then
    track
    tracked=true
  fi

  if [[ -n $mark ]]; then
    open_worktree
  else
    made=$("$bin/mux.sh" worktree-create "$main" "$branch") || fail "worktree-create failed"
    IFS=$'\t' read -r worktree workspace pane <<<"$made"
  fi
  register_start
fi

if [[ -n $handoff_needed ]]; then
  prompt+="

---
Handoff from a session in another worktree:
- Previous session: \"$(git branch --show-current)\"${session:+, id $session}"
  [[ -z $child ]] || prompt+="
- This work is a child of the work of that session. If the summary has the path of a shared spec, \
read the spec first."
  prompt+="

Summary of the previous session:
$summary"
fi

# herdr agent names: a lowercase letter first, then [a-z0-9_-], 32 characters max, unique among
# live agents. Repos can have the same branch, so the pane id makes the name unique.
pane_tag=$(slugify "$pane")
name="$(short_slug "$branch" $((31 - ${#pane_tag})))-$pane_tag"

if [[ -n ${NONO_CAP_FILE:-} ]]; then
  # nono denies `herdr agent start` in the sandbox, and finds this mediated command by name on PATH.
  start=("$(basename "$starter")" "$name" "$pane" "$title" ${start_effort:+"$start_effort"})
else
  start=("$bin/mux.sh" agent-start "$pane" "$name" "$harness" -- "${start_args[@]}")
fi
# The shell of a new pane needs some time to show its prompt: exit 5 until then.
started=$has_agent
for _ in {1..30}; do
  [[ -z $started ]] || break
  code=0
  out=$("${start[@]}" 2>&1) || code=$?
  if ((code == 0)); then started=1; break; fi
  ((code == 5)) || break
  sleep 1
done
if [[ -z $started ]]; then
  if ((code == 6)); then
    echo "work-start: agent not ready in pane $pane (branch $branch stays)" >&2
    exit 4
  fi
  fail "agent-start failed: $out"
fi

"$bin/mux.sh" agent-submit "$pane" "$prompt" || fail "agent-submit failed"
unmark_start

jq -n --arg mode "$mode" --arg branch "$branch" --arg base "$base" --argjson tracked "$tracked" \
  --arg worktree "$worktree" --arg workspace "$workspace" --arg pane "$pane" --arg agent "$name" \
  '{mode: $mode, branch: $branch, base: (if $base == "" then null else $base end),
    tracked: $tracked, worktree: $worktree, workspace_id: $workspace, pane_id: $pane,
    agent: $agent}'
