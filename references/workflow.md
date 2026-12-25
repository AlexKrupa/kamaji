# Workflow

The task says what to achieve. The workflow says how. The config of kamaji describes the workflow:
the kinds of work, the phases of each kind, and the skill of each phase. Follow these rules from the
first prompt of the work to its last phase. The record of the kind is not the end of the task.

- Before the entry phase, read the file that `kamaji config get workflow.instructions` prints, and
  the files that it tells you to read. They have the method: how to do the work.
- `classify`: before the entry phase, pick the kind from the first prompt of the work.
  `kamaji config get kinds` prints one line for each kind: the name, then its phases in their order.
  The first phase after the name is the entry phase. If the kind is not obvious, ask the user.
  Record it with `kamaji kind <kind>`, then start the entry phase in the same turn.
- `kamaji kind <kind>` and `kamaji artifact <path>` print the next phases, with their skills and
  approvals. The rules below apply also to a phase that has no such text.
- Do the phases of the kind in order. Use the skill of each phase: the output of
  `kamaji config get phases.<phase>`. If a phase has no skill, do it as the method tells. If the
  method says so, skip a phase.
- If `kamaji config get phases.<phase>.approval` prints `true`, stop after the phase and wait for
  the approval of the user. With `false`, continue with the next phase, unless the method tells you
  to stop.
- The config overrides the skills and the hooks of workflow plugins.
