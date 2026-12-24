# shellcheck shell=bash
# Functions for an installer of Claude Code skills and plugins. Source it, call the functions, then
# print_entries, and exit with $failed. Needs bash 4, jq, and claude on PATH.

CLAUDE_DIR="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
failed=0

# "path|status|target" lines. print_entries aligns them.
entries=()
declare -A linked_skills=()

add_entry() {
  local path="$1" status="$2" target="${3-}"
  entries+=("$path|$status|$target")
}

tilde_path() {
  local home="$HOME"
  echo "${1/$home/\~}"
}

# link_skills <root> <glob>...: links the skill folders <root>/<glob> into ~/.claude/skills/ with no
# group folder. A match with no SKILL.md is a group folder and gets no link. A link into
# <root>/skills/ with no source folder is stale, and the function removes it.
link_skills() {
  local root="$1" target_dir="$CLAUDE_DIR/skills"
  shift
  local globs=("${@/#/$root/}")
  local src base target link_target entry
  mkdir -p "$target_dir"

  for src in ${globs[@]}; do
    [ -f "$src/SKILL.md" ] || continue
    base="$(basename "$src")"
    target="$target_dir/$base"
    linked_skills["$base"]=1

    if [ -L "$target" ] && [ "$(readlink "$target")" = "$src" ]; then
      add_entry "skills/$base" "linked" "$(tilde_path "$src")"
    elif [ -L "$target" ] && [[ "$(readlink "$target")" == "$root/skills/"* ]]; then
      ln -sfn "$src" "$target"
      add_entry "skills/$base" "relinked" "$(tilde_path "$src")"
    elif [ -e "$target" ] || [ -L "$target" ]; then
      add_entry "skills/$base" "local"
    else
      ln -s "$src" "$target"
      add_entry "skills/$base" "NEW" "$(tilde_path "$src")"
    fi
  done

  for entry in "$target_dir"/*; do
    [ -L "$entry" ] || continue
    base="$(basename "$entry")"
    link_target="$(readlink "$entry")"
    [ -z "${linked_skills[$base]+x}" ] && [[ "$link_target" == "$root/skills/"* ]] || continue
    rm "$entry"
    add_entry "skills/$base" "removed" "$(tilde_path "$link_target") (was stale)"
  done
}

add_marketplace() {
  local name="$1" source="$2"
  claude plugin marketplace add "$source" --scope user >/dev/null && return
  add_entry "marketplaces/$name" "FAILED" "$source"
  failed=1
}

install_path() {
  claude plugin list --json \
    | jq -r --arg id "$1" '.[] | select(.scope == "user" and .id == $id) | .installPath'
}

# Succeeds if the install path of the plugin is the source folder or an equal copy of it.
copy_matches() {
  local path
  path="$(install_path "$1")"
  [ "$(cd "$path" && pwd -P)" = "$2" ] || diff -r "$path" "$2" >/dev/null
}

# install_plugin <plugin>@<marketplace> [<source folder>]: with a source folder, installs a copy
# that differs from it again, one time.
install_plugin() {
  local plugin="$1" source_folder="${2-}" status
  if [ -n "$(install_path "$plugin")" ]; then
    status="installed"
  elif claude plugin install "$plugin" --scope user >/dev/null; then
    status="NEW"
  else
    add_entry "plugins/$plugin" "FAILED"
    failed=1
    return
  fi

  if [ -z "$source_folder" ] || copy_matches "$plugin" "$source_folder"; then
    add_entry "plugins/$plugin" "$status"
  elif claude plugin uninstall "$plugin" --scope user >/dev/null \
    && claude plugin install "$plugin" --scope user >/dev/null; then
    if copy_matches "$plugin" "$source_folder"; then
      add_entry "plugins/$plugin" "$status"
    else
      add_entry "plugins/$plugin" "STALE" "$(tilde_path "$(install_path "$plugin")")"
      failed=1
    fi
  else
    add_entry "plugins/$plugin" "FAILED"
    failed=1
  fi
}

print_entries() {
  local max_path=0 max_status=0 line path status target
  for line in "${entries[@]}"; do
    IFS='|' read -r path status _ <<< "$line"
    (( ${#path} <= max_path )) || max_path=${#path}
    (( ${#status} <= max_status )) || max_status=${#status}
  done

  for line in "${entries[@]}"; do
    IFS='|' read -r path status target <<< "$line"
    if [ -n "$target" ]; then
      printf "%-${max_path}s  %-${max_status}s  -> %s\n" "$path" "$status" "$target"
    else
      printf "%-${max_path}s  %-${max_status}s\n" "$path" "$status"
    fi
  done
}
