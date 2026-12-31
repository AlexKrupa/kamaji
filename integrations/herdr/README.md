# herdr integration

A herdr plugin that follows the daemon. It shows the notifications, writes the role, phase, and
status of each workspace to the sidebar, and sorts the worktrees: your work, then bots, then
reviews. A child work is directly below its parent work.

In a folder outside git, a workspace shows the work of the live session there. If several sessions
have an open work in the folder, it shows nothing.

## Install

```sh
herdr plugin link "$PWD/integrations/herdr"
```

If you move the clone, link it again.

## Maintenance

- The plugin only writes tokens (`watch_role`, `watch_phase`, and others). Another plugin or the
  herdr config must show them. `watch_child` is `1` for a child work below its parent work.
- `watch.sh` runs detached. If it dies, the next herdr event, for example a focus of a workspace,
  starts it again. After a change of `watch.sh`, it restarts itself.
- Its state is in `~/.local/state/herdr-kamaji/`.
- The rules are in `sidebar.jq`, `order.jq`, and `lib/notify/notify.jq`. The Rex integration also
  uses the last one.
- Tests: `bash tests/test.sh` in this folder.
