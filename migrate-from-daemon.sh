#!/usr/bin/env bash
# One-off move of a machine from the old `daemon` folder to watchd (state format 5). Safe to run
# again.
#
# Run it through `claude-restart` from a shell pane in herdr. It quits the Claude sessions, runs
# this script, and resumes the sessions. First get only this script and the new `claude-restart`,
# with no build:
#
#   chezmoi git pull
#   chezmoi apply -P --exclude scripts ~/.config/fish/conf.d/claude.fish \
#     ~/.config/agents/watchd/migrate-from-daemon.sh
#   exec fish
#   claude-restart --run ~/.config/agents/watchd/migrate-from-daemon.sh
#
# The script:
# 1. Saves the role of each worktree from the format-4 state. The new daemon deletes that state.
# 2. Stops the `watchd wait` processes of the quit sessions, so that no old client is left.
# 3. Runs `chezmoi apply`. It installs watchd and the herdr plugin `watchd`, and the daemon
#    restarts with the new binary.
# 4. Stops the old herdr follower, unlinks `local.watch`, and deletes the old files and state.
# 5. Renames the review reports `<date>-mr-<number>-...` to `<date>-pr-<number>-...`, so that the
#    hub finds them.
# 6. Installs the Claude Code plugin from its new marketplace path.
# 7. Sets the saved roles again. A bump agent then gets the role `bump` when it starts its watch
#    again after the upgrade text.
#
# Usage: migrate-from-daemon.sh [--dry-run]
set -euo pipefail
shopt -s nullglob

dry_run=
[[ ${1:-} == --dry-run ]] && dry_run=1

run() {
  echo "+ $*"
  [[ -n $dry_run ]] || "$@"
}

die() { echo "watchd-upgrade: $1" >&2; exit 1; }

state=${XDG_STATE_HOME:-$HOME/.local/state}

# 1. Roles. Format 4 says `kind`, and `mine` is `author` now.
roles=()
if [[ $(cat "$state/watchd/format" 2>/dev/null) == 4 ]]; then
  for file in "$state"/watchd/worktrees/*.json; do
    line=$(jq -r 'select(.kind != null) | "\(if .kind == "mine" then "author" else .kind end) \(.path)"' "$file") || continue
    [[ -n $line ]] && roles+=("$line")
  done
fi
echo "Saved roles: ${#roles[@]}"

# 2. Old clients.
if pgrep -f "watchd wait" >/dev/null; then
  run pkill -f "watchd wait" || true
fi

# 3. New files, binary, and herdr plugin.
run chezmoi apply
[[ -x $HOME/.config/agents/watchd/build.sh ]] || [[ -n $dry_run ]] || die "no ~/.config/agents/watchd after chezmoi apply"

# 4. Old herdr follower, plugin, files, and state. chezmoi does not delete a renamed target.
old_plugin=$HOME/.config/herdr/plugins/watch
if pids=$(pgrep -f "$old_plugin/watch.sh"); then
  run pkill -P "$(echo $pids | tr ' ' ',')" || true
  run kill $pids || true
fi
if herdr plugin list --json | jq -e '.result.plugins[] | select(.plugin_id == "local.watch")' >/dev/null; then
  run herdr plugin unlink local.watch
fi
old_paths=(
  "$HOME/.config/agents/daemon"
  "$old_plugin"
  "$HOME/.config/rex/watch.sh"
  "$HOME/.config/rex/watch.test.sh"
  "$HOME/.config/agents/references/watch/reviewer.md"
  "$HOME/.config/agents/skills/bump/evals/fixtures/mr-compile-failure.sh"
  "$HOME/.config/agents/skills/draft-pr/evals/fixtures/watch-runner-failure.sh"
  "$state/watch-gitlab"
  "$state/herdr-watch"
)
for path in "${old_paths[@]}"; do
  [[ -e $path ]] || continue
  if chezmoi source-path "$path" >/dev/null 2>&1; then
    echo "skip: chezmoi still manages $path"
    continue
  fi
  run rm -rf "$path"
done

# 5. Review reports.
for report in "$HOME"/.ai/*/reviews/*-mr-[0-9]*-*.md; do
  target=$(dirname "$report")/$(basename "$report" | sed -E 's/-mr-([0-9]+)-/-pr-\1-/')
  if [[ -e $target ]]; then
    echo "skip: $target exists"
    continue
  fi
  run mv "$report" "$target"
done

# 6. Claude Code plugin.
run "$HOME/.config/agents/integrations/claude-code/install.sh"

# 7. Roles, after the daemon restarts with format 5.
if [[ -z $dry_run ]]; then
  for _ in $(seq 60); do
    [[ $(cat "$state/watchd/format" 2>/dev/null) == 5 ]] && break
    watchd status >/dev/null 2>&1 || true
    sleep 0.5
  done
  [[ $(cat "$state/watchd/format" 2>/dev/null) == 5 ]] || die "the daemon did not restart with format 5"
fi
for entry in "${roles[@]}"; do
  role=${entry%% *}
  path=${entry#* }
  if [[ ! -d $path ]]; then
    echo "skip: no worktree at $path"
    continue
  fi
  echo "+ (cd $path && watchd role $role)"
  [[ -n $dry_run ]] || (cd "$path" && watchd role "$role") || echo "watchd-upgrade: role $role failed in $path" >&2
done

echo "Restart the Rex watch pane if one is open. It runs ~/.config/agents/watchd/integrations/rex/watchd.sh now."
