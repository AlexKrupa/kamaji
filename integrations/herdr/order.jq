# The order of the workspaces in each herdr worktree group: my work, debugging, bumps, code
# reviews, then other roles. My work is unwatched, then watched or stopped, then done. In the other
# roles, done comes last. Alphabetical by label in each part. The parent rows stay in place. A group with no tokens is not of this daemon: it stays, or
# the follower of its daemon sorts it.
#
#   in:  {workspaces: [<herdr workspace>], tokens: {<id>: {watch_role, watch_stage}}}
#        workspaces: in sidebar order, from `herdr api snapshot`
#        tokens: the output of sidebar.jq
#   out: [<workspace.move_block params>], one for each group in the wrong order
#
# Pure: watch.sh does the reads and the herdr calls.

# A worktree with no role is my work from before watchd. A new worktree gets the role `author`
# before an agent watches it. A stopped watch keeps its place: its PR is still open.
def rank:
  (.watch_role // "") as $role
  | .watch_stage as $stage
  | if $role | IN("", "author") then
      [0, ({watching: 1, stopped: 1, done: 2}[$stage // ""] // 0)]
    else
      [{debug: 1, bump: 2, review: 3}[$role] // 4, (if $stage == "done" then 1 else 0 end)]
    end;

# ABC-23 before ABC-123: each run of digits compares as a number.
def label_key: ascii_downcase | [scan("[0-9]+|[^0-9]+") | tonumber? // .];

.tokens as $tokens
| .workspaces as $workspaces
| [$workspaces[] | select(.worktree.is_linked_worktree == false) | .worktree.repo_key] as $parents
| [$workspaces | to_entries[]
    | select(.value.worktree.is_linked_worktree and (.value.worktree.repo_key | IN($parents[])))]
| group_by(.value.worktree.repo_key)
| map(select(any(.[]; $tokens[.value.workspace_id]))
    | (map(.value.workspace_id)) as $current
    | (sort_by(.value | [($tokens[.workspace_id] // {} | rank),
        (.label // "" | label_key)]) | map(.value.workspace_id)) as $sorted
    | select($sorted != $current)
    | {workspace_ids: $sorted}
      + ($workspaces[last.key + 1].workspace_id as $next
         | if $next then {before_workspace_id: $next} else {} end))
