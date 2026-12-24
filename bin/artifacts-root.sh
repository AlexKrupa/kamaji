#!/usr/bin/env bash
# Usage: artifacts-root.sh [<slug>]
# Prints the absolute folder of the artifacts of a repo: `artifacts.root` of the watchd config of the
# current folder, with <slug> (default: the output of repo-slug.sh) for {repo}. With no program, or
# if it fails, uses the default template. The program is ${WATCHD:-$HOME/.local/bin/watchd}.
# Writes nothing. Exit codes: 0 ok.
set -euo pipefail

bin=$(cd "$(dirname "$0")" && pwd)
slug=${1:-$("$bin/repo-slug.sh")}

template=$("${WATCHD:-$HOME/.local/bin/watchd}" config get artifacts.root 2>/dev/null) || template=
[[ -n $template ]] || template="~/.ai/{repo}"

folder=${template//"{repo}"/"$slug"}
[[ $folder != "~/"* ]] || folder=$HOME/${folder:2}
printf '%s\n' "$folder"
