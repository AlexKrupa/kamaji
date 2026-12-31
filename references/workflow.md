# Workflow

The task is the goal, and the workflow describes how to get there. It is defined in the kamaji
config: the kinds of work, the phases of each kind, and the skill for each phase. Follow these rules
from the first prompt of the work to its last phase. Do not stop after recording the kind.

- Before the entry phase, read the file that `kamaji config get workflow.instructions` prints, and
  the files that it refers to. They describe the method, meaning how to do the work.
- `classify`: before the entry phase, pick the kind from the first prompt of the work.
  `kamaji config get kinds` prints one line for each kind: the name, then its phases in order. The
  first phase is the entry phase. If the kind is not obvious, ask the user. Record it with
  `kamaji kind <kind>`, then start the entry phase in the same turn.
- If your context has the block "Workflow of this repo", it has the kinds of this repo, how code
  ends here, and your current work. If it has no such block, `kamaji context` prints it.
- `kamaji kind <kind>` and `kamaji artifact <path>` print the next phases, with their skills and
  approvals. The rules below also apply to phases that have no such text.
- Do the phases of the kind in order. For each phase, use the skill that
  `kamaji config get phases.<phase>` prints. If there is none, follow the method. You can skip a
  phase if the method allows it.
- If `kamaji config get phases.<phase>.approval` prints `true`, stop after the phase and wait for
  the user's approval. If it prints `false`, continue with the next phase, unless the method says to
  stop.
- Finish code only the way the block says, also if the kind of the work has no phase for it. If the
  block says that the repo does not use PRs, do not offer or open one.
- The config overrides the skills and the hooks of workflow plugins.
