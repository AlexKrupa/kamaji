# The sidebar tokens of each herdr workspace in a worktree that the daemon knows. The labels plugin
# shows them.
#
#   in:  {watches: [<watch> + {live, forge_status}], worktrees: {<path>: <worktree state>},
#         folders: {<id>: <folder>}}
#        watches: the watches of the daemon. `repo` is the worktree of the watch.
#        forge_status: the status values of the forge state of the agent
#        worktrees: the state of each worktree that the daemon knows: role, phase, work_kind, stack,
#          conflict, and the status values of the last check of each key of the worktree
#        folders: the folder of each herdr workspace
#        status_order: all status values, in priority order
#   out: {<id>: {watch_role, watch_phase, watch_status, watch_stack, watch_conflict, watch_kind}}.
#        With no live agent, the role is the stored role of the worktree, except for `hub`.
#        An empty value clears the token. `watch_kind` is `problem` for the work of a problem,
#        else empty.
#
# Pure: watch.sh does the reads and the herdr calls.

def ordered_unique: reduce .[] as $value ([]; if any(.[]; . == $value) then . else . + [$value] end);

# Each watch and each key sorts its own values. The values of several, together, need a sort again.
def by_priority($order): ordered_unique | sort_by(. as $value | $order | index($value) // length);

def worktree_path($worktrees):
  . as $folder
  | [$worktrees | keys[] | . as $path
      | select($folder == $path or ($folder | startswith($path + "/")))]
  | max_by(length);

(.status_order // []) as $order
| (.worktrees // {}) as $worktrees
| (.watches | map(select(.live)) | group_by(.repo) | map({key: .[0].repo, value: .}) | from_entries)
  as $live
| (.folders // {}) | to_entries
| map((.value | worktree_path($worktrees)) as $path | select($path)
  | $worktrees[$path] as $state | $live[$path] as $watches
  | {key: .key, value:
      ((if $watches then
          {watch_role: ($state.role // $watches[0].role), watch_phase: ($state.phase // ""),
           watch_status: ([$watches[].forge_status[]] | by_priority($order) | join(","))}
        else
          {watch_role: (if $state.role == "hub" then "" else $state.role // "" end),
           watch_phase: ($state.phase // ""),
           watch_status: ([$state.status // {} | .[][]] | by_priority($order) | join(","))}
        end)
       + {watch_stack: (if ($state.stack // [] | length) >= 2 then "1" else "" end),
          watch_conflict: (if ($state.conflict // [] | length) > 0 then "1" else "" end),
          watch_kind: (if $state.work_kind == "problem" then "problem" else "" end)})})
| from_entries
