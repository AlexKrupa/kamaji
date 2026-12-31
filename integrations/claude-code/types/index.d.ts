/** A view line of `kamaji follow`, as `kamaji/src/view.rs` writes it. */
export type View = {
  key: string
  path: string
  hub: boolean
  main: boolean
  /** The path is a folder outside git: the view is only for `session`. */
  outside_git: boolean
  forge: 'gitlab' | 'github'
  /** The session of the watch of `key`, or `null` with no watch. Outside git, the session of the work. */
  session: string | null
  /** The ticket that all branches of the view share. */
  ticket: Ticket | null
  stack_count: number
  /** Oldest first. */
  works: Work[]
}

export type Ticket = { id: string; title: string | null; url: string | null }

export type Work = {
  /** 0 for a worktree with no work, and for the hub. */
  id: number
  /** The ticket that all branches of the work share, if the view has no ticket. */
  ticket: Ticket | null
  /** Like `spec` or `implement 3/7`. */
  phase: string | null
  artifacts: Artifact[]
  branches: Branch[]
}

export type Branch = {
  name: string | null
  title: string
  number: number | null
  /** The place in the stack, from 1 at the trunk end, for an open branch of a stack of 2 or more. */
  position: number | null
  /** `merged` or `closed`. */
  ended: string | null
  /** The ticket of the branch, if its work and the view have no ticket. */
  ticket: Ticket | null
  pr_status: string[]
  rows: ViewRow[]
  artifacts: Artifact[]
}

export type ViewRow = {
  id: number
  section: 'NeedsYou' | 'Agent' | 'Info'
  kind: string
  what: string
  result: string | null
  url: string | null
}

export type Artifact = { kind: string; target: string }

declare module 'claude-code' {
  interface PluginState {
    /** `null` until the module shows a view in this `$.state`. */
    kamaji: { view: Shaped<{ view: View | null } | null> }
  }
}
