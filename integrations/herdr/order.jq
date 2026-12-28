# The order of the workspaces in each herdr worktree group: my work, bots, code reviews of
# others, then other roles. My work is unwatched, then watched or stopped, then done. In the other
# roles, done comes last. Alphabetical by label in each part. A child work is directly below its
# parent work, with the children in the order of their ids. The repo rows stay in place. A group
# with no tokens is not of this daemon: it stays, or the follower of its daemon sorts it.
#
#   in:  {workspaces: [<herdr workspace>], tokens: {<id>: {watch_role, watch_phase, watch_work}}}
#        workspaces: in sidebar order, from `herdr api snapshot`
#        tokens: the output of sidebar.jq
#   out: [<workspace.move_block params>], one for each group in the wrong order
#
# Pure: watch.sh does the reads and the herdr calls.

# A worktree with no role is my work from before kamaji. A new worktree gets the role `mine`
# before an agent watches it. A stopped watch keeps its place: its PR is still open.
def rank:
  (.watch_role // "") as $role
  | .watch_phase as $phase
  | if $role | IN("", "mine") then
      [0, ({watching: 1, stopped: 1, done: 2}[$phase // ""] // 0)]
    else
      [{bot: 1, theirs: 2}[$role] // 3, (if $phase == "done" then 1 else 0 end)]
    end;

# ABC-23 before ABC-123: each run of digits compares as a number.
def label_key: ascii_downcase | [scan("[0-9]+|[^0-9]+") | tonumber? // .];

# The sort key of a row. A child has the key of its parent, then its own number. The index keeps the
# children of two equal rows apart.
def place($rows):
  (.tokens.watch_work // "" | split(".")) as $parts
  | (first($rows[] | select($parts[1] and .tokens.watch_work == ($parts[:-1] | join(".")))) // null)
    as $parent
  | if $parent then ($parent | place($rows)) + [$parts[-1] | tonumber]
    else [[(.tokens | rank), (.label | label_key), .index]] end;

.tokens as $tokens
| .workspaces as $workspaces
| [$workspaces[] | select(.worktree.is_linked_worktree == false) | .worktree.repo_key] as $repos
| [$workspaces | to_entries[]
    | select(.value.worktree.is_linked_worktree and (.value.worktree.repo_key | IN($repos[])))]
| group_by(.value.worktree.repo_key)
| map(select(any(.[]; $tokens[.value.workspace_id]))
    | (map(.value.workspace_id)) as $current
    | (map({index: .key, id: .value.workspace_id, label: (.value.label // ""),
        tokens: ($tokens[.value.workspace_id] // {})})
      | . as $rows | sort_by(place($rows)) | map(.id)) as $sorted
    | select($sorted != $current)
    | {workspace_ids: $sorted}
      + ($workspaces[last.key + 1].workspace_id as $next
         | if $next then {before_workspace_id: $next} else {} end))
