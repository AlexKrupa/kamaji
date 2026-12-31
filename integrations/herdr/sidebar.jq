# The sidebar tokens of each herdr workspace in a worktree that the daemon knows, or in the
# folder of a work outside git. The labels plugin shows them.
#
#   in:  {watches: [<watch> + {live, forge_status}], worktrees: {<path>: <worktree state>},
#         folder_works: [<work outside git>], folders: {<id>: <folder>}, groups: {<id>: <repo key>}}
#        watches: the watches of the daemon. `repo` is the worktree of the watch.
#        forge_status: the status values of the forge state of the agent
#        worktrees: the state of each worktree that the daemon knows: role, phase, work_kind, work_id,
#          stack, conflict, and the status values of the last check of each key of the worktree
#        folder_works: the work of each session outside git: path, live, role, work_kind, phase. They
#          show only in a workspace of exactly the same folder.
#        folders: the folder of each herdr workspace
#        groups: the worktree group of each workspace that order.jq sorts
#        status_order: all status values, in priority order
#   out: {<id>: {watch_role, watch_phase, watch_status, watch_stack, watch_conflict, watch_kind,
#         watch_work, watch_child}}.
#        With no live agent, the role is the stored role of the worktree, except for `hub`.
#        An empty value clears the token. `watch_kind` is the kind of the work and `watch_work`
#        its id. `watch_child` is 1 if the workspace of its parent work is open in the same group.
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

# With several open works, the phase of one is wrong for the other sessions.
def folder_work($works):
  . as $folder
  | [$works[] | select(.live and .path == $folder)] as $live
  | [$live[] | select(.phase != "done")] as $open
  | if ($open | length) == 1 then $open[0] elif $open == [] then $live[0] else null end;

(.status_order // []) as $order
| (.worktrees // {}) as $worktrees
| (.folder_works // []) as $folder_works
| (.groups // {}) as $groups
| (.watches | map(select(.live)) | group_by(.repo) | map({key: .[0].repo, value: .}) | from_entries)
  as $live
| (.folders // {}) | to_entries
| map((.value | worktree_path($worktrees)) as $path
  | (if $path then $worktrees[$path] else .value | folder_work($folder_works) end) as $state | select($state)
  | $live[$path // ""] as $watches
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
          watch_kind: ($state.work_kind // ""), watch_work: ($state.work_id // "")})})
| from_entries
| . as $tokens
| with_entries($groups[.key] as $group
  | (.value.watch_work | split(".")[:-1] | join(".")) as $parent
  | .value.watch_child = (if $group and $parent != "" and any($tokens | to_entries[];
      $groups[.key] == $group and .value.watch_work == $parent) then "1" else "" end))
