#!/usr/bin/env bash
set -euo pipefail

crate=$(cd "$(dirname "$0")" && pwd)
# The program keeps the path of this folder, and a linked worktree is temporary.
if git_dir=$(git -C "$crate" rev-parse --absolute-git-dir 2>/dev/null) &&
  [ "$git_dir" != "$(git -C "$crate" rev-parse --path-format=absolute --git-common-dir)" ]; then
  echo "build.sh: $crate is a linked worktree. Run sample/sample start to try it, or run build.sh in the main clone." >&2
  exit 1
fi
cargo build -q --release --locked --manifest-path "$crate/Cargo.toml"
mkdir -p "$HOME/.local/bin"
# The rename keeps the old file of a running daemon, and the daemon sees a new inode.
cp "$crate/target/release/kamaji" "$HOME/.local/bin/.kamaji.tmp"
mv "$HOME/.local/bin/.kamaji.tmp" "$HOME/.local/bin/kamaji"
