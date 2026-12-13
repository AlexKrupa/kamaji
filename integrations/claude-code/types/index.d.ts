/** A view line of `watchd follow`, as `watchd/src/view.rs` writes it. */
export type View = {
  key: string
  path: string
  hub: boolean
  /** The path is the main worktree of the repo. */
  main: boolean
  /** The session of the watch of `key`, or `null` with no watch. */
  session: string | null
  heading: string | null
  /** The phase of the work, like `spec` or `implement 3/7`, or `null` with no phase. */
  phase: string | null
  artifacts: Artifact[]
  branches: Branch[]
}

export type Branch = {
  name: string | null
  title: string
  number: number | null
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
    watchd: { view: Shaped<{ view: View | null } | null> }
  }
}
