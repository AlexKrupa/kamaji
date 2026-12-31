import { expect, mock, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'

import type { View } from '../types'

const PR = 'https://g/a/b/-/merge_requests/410'
const SESSION = 's1'

const BAND = {
  plugin: 'kamaji',
  component: 'AbovePrompt',
  props: {
    hasSurvey: false,
    isCollapsed: false,
    isWorking: false,
    maxRows: 20,
    bodyColumns: 100,
    scroll: { offset: 0, bodyRows: 19 },
    view: {},
  },
} as const

function stack(): View {
  return {
    key: 'app-1',
    path: '/r-wt',
    hub: false,
    main: false,
    outside_git: false,
    forge: 'gitlab',
    session: null,
    ticket: { id: 'APP-1', title: null, url: 'https://t/APP-1' },
    stack_count: 2,
    works: [
      {
        id: 1,
        ticket: null,
        phase: null,
        artifacts: [],
        branches: [
          {
            name: 'a/APP-1-x',
            title: 'Extract repo',
            number: 410,
            position: 1,
            ended: null,
            ticket: null,
            pr_status: ['ready to merge'],
            rows: [
              { id: 2, section: 'NeedsYou', kind: 'comment', what: '@bob: "Why?"', result: 'Reply', url: null },
            ],
            artifacts: [
              { kind: 'PR', target: PR },
              { kind: 'ci', target: 'https://g/a/b/-/pipelines/7' },
            ],
          },
          {
            name: 'a/APP-1-y',
            title: 'a/APP-1-y',
            number: null,
            position: 2,
            ended: null,
            ticket: null,
            pr_status: [],
            rows: [],
            artifacts: [],
          },
        ],
      },
    ],
  }
}

function withWork(view: View, change: Partial<View['works'][number]>): View {
  return { ...view, works: [{ ...view.works[0]!, ...change }] }
}

function line(view: View): string {
  return JSON.stringify({ type: 'view', ...view }) + '\n'
}

/**
 * Each `kamaji follow` writes the text of its turn, then ends. A `null` turn exits 1.
 * Returns the count of starts. Also answers the session start, the session ID, the debug log,
 * and `HOME`.
 */
function follow(on: On, texts: (string | null)[]): { starts: number } {
  const calls = { starts: 0 }
  mock.env(on, { HOME: '/home/u' })
  on('process.spawn', async function* (_, e) {
    expect(e.argv).toEqual(['kamaji', 'follow'])
    const text = calls.starts < texts.length ? texts[calls.starts]! : ''
    calls.starts += 1
    if (text === null) {
      return { value: { code: 1, signal: null } }
    }
    if (text !== '') {
      yield { stream: 'stdout' as const, text }
    }
    return { value: { code: 0, signal: null } }
  })
  on('ui.log', () => ({ value: undefined }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: SESSION }))
  return calls
}

async function start($: Engine, cwd: string) {
  await $.session.start({ cwd, surface: 'terminal', isInteractive: true })
}

async function texts(ui: { findAll: (query: { type: 'Text' }) => Promise<{ text: string }[]> }) {
  return (await ui.findAll({ type: 'Text' })).map(found => found.text)
}

test('draws_a_stack_view', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(stack())])
  await start($, '/r-wt')
  await clock.settle()

  for (const surface of ['terminal', 'desktop'] as const) {
    const ui = await $.ui.mount({ ...BAND, surface })
    const all = (await texts(ui)).join('\n')

    for (const part of ['APP-1', 'stack of 2', '1 Extract repo · !410 · ready to merge', '2 a/APP-1-y', '● comment', '→ Reply', '↗ PR', PR]) {
      expect(all).toContain(part)
    }
    expect(all).not.toContain('work 1')
    await ui.unmount()
  }
})

test('draws_a_hash_before_the_number_of_a_github_pr', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line({ ...stack(), forge: 'github' })])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect((await texts(ui)).join('\n')).toContain('1 Extract repo · #410')
  await ui.unmount()
})

test('draws_the_ticket_title_as_a_link', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line({ ...stack(), ticket: { id: 'APP-1', title: 'Retry requests', url: 'https://t/APP-1' } })])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const link = await ui.find({ type: 'Link' })

  expect(link?.props.href).toBe('https://t/APP-1')
  expect((await texts(ui)).join('\n')).toContain('[APP-1] Retry requests')
  await ui.unmount()
})

test('draws_the_phase_after_the_stack', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(withWork(stack(), { phase: 'implement 3/7' }))])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const all = await texts(ui)

  expect(all).toContain('stack of 2')
  expect(all).toContain(' · implement 3/7')
  expect(all.indexOf(' · implement 3/7')).toBe(all.indexOf('stack of 2') + 1)
  await ui.unmount()
})

test('draws_the_phase_alone_with_no_ticket_and_no_stack', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(withWork({ ...stack(), ticket: null, stack_count: 1 }, { phase: 'spec' }))])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const all = await texts(ui)

  expect(all[0]).toBe('spec')
  await ui.unmount()
})

test('draws_a_phase_with_no_rows_or_artifacts', async ($, on) => {
  const clock = mock.clock(on)
  const view = withWork({ ...stack(), ticket: null, stack_count: 0 }, { phase: 'design', branches: [] })
  follow(on, [line(view)])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toEqual(['design'])
  await ui.unmount()
})

test('draws_a_group_for_each_of_several_works', async ($, on) => {
  const clock = mock.clock(on)
  const view = stack()
  const [open, other] = view.works[0]!.branches
  view.stack_count = 3
  view.works = [
    {
      id: 1,
      ticket: null,
      phase: 'watching',
      artifacts: [{ kind: 'spec', target: '/home/u/.ai/app/specs/s.md' }],
      branches: [
        { ...open!, title: 'Add login form', number: 40, position: null, ended: 'merged', pr_status: [], rows: [],
          artifacts: [{ kind: 'PR', target: 'https://g/a/b/-/merge_requests/40' }] },
        { ...open! },
      ],
    },
    {
      id: 2,
      ticket: null,
      phase: 'plan',
      artifacts: [{ kind: 'plan', target: '/home/u/.ai/app/plans/p.md' }],
      branches: [{ ...other!, artifacts: [{ kind: 'pr-draft', target: '/home/u/.ai/app/prs/d.md' }] }],
    },
  ]
  follow(on, [line(view)])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const all = await texts(ui)
  const joined = all.join('\n')

  expect(all).toContain('stack of 3')
  for (const part of ['work 1', ' · watching', 'work 2', ' · plan', '~/.ai/app/specs/s.md', '~/.ai/app/prs/d.md']) {
    expect(joined).toContain(part)
  }
  expect(all.indexOf('work 1')).toBeLessThan(all.indexOf('work 2'))
  const links = await ui.findAll({ type: 'Link' })
  const ended = links.find(link => link.props.href === 'https://g/a/b/-/merge_requests/40')
  expect(ended?.text).toContain('merged Add login form !40')
  await ui.unmount()
})

test('aligns_kinds_with_a_gap_of_3', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(stack())])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const label = (await texts(ui)).find(text => text.startsWith('↗ PR'))

  // The border and the padding take the first 2 columns, the arrow and its space the next 2.
  expect(label).toBe('↗ ' + 'PR'.padEnd('comment'.length + 3))
  await ui.unmount()
})

test('draws_nothing_with_no_view', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [])
  await start($, '/elsewhere')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

test('yields_to_a_survey', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(stack())])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, props: { ...BAND.props, hasSurvey: true }, surface: 'terminal' })

  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

test('wraps_a_long_target', async ($, on) => {
  const clock = mock.clock(on)
  const url = 'https://g/' + 'x'.repeat(190)
  const view = stack()
  view.works[0]!.branches = view.works[0]!.branches.map(branch => ({ ...branch, artifacts: [{ kind: 'PR', target: url }] }))
  follow(on, [line(view)])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, props: { ...BAND.props, bodyColumns: 60 }, surface: 'terminal' })
  const target = await ui.find({ type: 'Text', text: url })

  expect(target?.text).toBe(url)
  expect(target?.props.wrap ?? 'wrap').toBe('wrap')
  await ui.unmount()
})

test('starts_follow_again_after_the_end', async ($, on) => {
  const clock = mock.clock(on)
  const calls = follow(on, [line(stack())])
  await start($, '/r-wt')
  await clock.settle()

  await clock.advance(2000)

  expect(calls.starts).toBe(2)
  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect((await texts(ui)).join('\n')).toContain('Extract repo')
  await ui.unmount()
})

test('picks_the_view_of_the_session_folder', async ($, on) => {
  const clock = mock.clock(on)
  const first = stack().works[0]!.branches[0]!
  const hub: View = withWork({ ...stack(), key: 'app', path: '/r', hub: true, main: true, session: SESSION, ticket: null }, {
    branches: [{ ...first, title: 'Hub PR' }],
  })
  const worktree: View = { ...stack(), key: 'app-wt', path: '/r-wt' }
  const root: View = withWork({ ...stack(), key: 'app-root', path: '/r', main: true }, {
    branches: [{ ...first, title: 'Root PR' }],
  })
  follow(on, [line(hub) + line(worktree) + line(root), line(hub) + line(worktree) + line(root)])

  await start($, '/r-wt/src')
  await clock.settle()
  const inWorktree = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect((await texts(inWorktree)).join('\n')).toContain('Extract repo')
  await inWorktree.unmount()

  await start($, '/r')
  await clock.advance(2000)
  const inRoot = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect((await texts(inRoot)).join('\n')).toContain('Hub PR')
  await inRoot.unmount()
})

test('hides_a_main_worktree_view_of_a_different_session', async ($, on) => {
  const clock = mock.clock(on)
  const hub: View = { ...stack(), key: 'app', path: '/r', hub: true, main: true, session: 's2', ticket: null }
  const root: View = { ...stack(), key: 'app-root', path: '/r', main: true }
  follow(on, [line(hub) + line(root)])
  await start($, '/r/src')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

/** The view of a work outside git: it has no branch. */
function outside(session: string, phase: string): View {
  const view: View = { ...stack(), key: `session-${session}`, path: '/dots', outside_git: true }
  return withWork({ ...view, session, ticket: null, stack_count: 0 }, { phase, branches: [] })
}

test('draws_the_view_of_the_own_session_outside_git', async ($, on) => {
  const clock = mock.clock(on)
  const own = withWork(outside(SESSION, 'spec'), {
    phase: 'spec',
    branches: [],
    artifacts: [{ kind: 'spec', target: '/ai/dots/specs/a.md' }],
  })
  follow(on, [line(outside('s0', 'plan')) + line(own) + line(outside('s2', 'plan'))])
  await start($, '/dots')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const all = (await texts(ui)).join('\n')

  expect(all).toContain('spec')
  expect(all).toContain('/ai/dots/specs/a.md')
  expect(all).not.toContain('plan')
  await ui.unmount()
})

test('draws_no_view_of_another_session_outside_git', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(outside('s2', 'plan'))])
  await start($, '/dots')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

/** A guard above the mod, or `/clear`, `/resume` and `/branch`, skip `session.start`. */
function cwd(on: On, folder: string) {
  on('session.cwd', () => ({ value: folder }))
}

test('starts_follow_at_the_first_draw_without_a_session_start', async ($, on) => {
  const clock = mock.clock(on)
  const calls = follow(on, [line(stack())])
  cwd(on, '/r-wt')

  const first = await $.ui.mount({ ...BAND, surface: 'terminal' })
  await first.unmount()
  await clock.advance(1)

  expect(calls.starts).toBe(1)
  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect((await texts(ui)).join('\n')).toContain('Extract repo')
  await ui.unmount()
})

test('shows_the_view_again_after_a_state_reset', async ($, on) => {
  const clock = mock.clock(on)
  const calls = follow(on, [line(stack())])
  cwd(on, '/r-wt')
  // A reset `$.state` reads as never written, until the next write.
  let isReset = false
  on('state.get', (_, e, next) => (isReset ? { value: { value: undefined, version: 0 } } : next(e)))
  on('state.set', (_, e, next) => {
    isReset = false
    return next(e)
  })
  await start($, '/r-wt')
  await clock.settle()

  isReset = true
  const reset = await $.ui.mount({ ...BAND, surface: 'terminal' })
  await reset.unmount()
  await clock.advance(1)

  expect(calls.starts).toBe(1)
  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect((await texts(ui)).join('\n')).toContain('Extract repo')
  await ui.unmount()
})

/**
 * The argument vectors of the `kamaji` calls. `folders` are the artifact folders of the config.
 * With `fails`, each record call rejects. `text` is the stdout of a record call, and `context` is
 * the context that the tool result has already.
 */
function runs(
  on: On,
  {
    folders = ['thoughts', 'handoffs'],
    fails = false,
    text = '',
    context = undefined as readonly string[] | undefined,
  } = {},
): (readonly string[])[] {
  const calls: (readonly string[])[] = []
  on('session.cwd', () => ({ value: '/r-wt' }))
  on('session.id', () => ({ value: SESSION }))
  on('process.run', (_, e) => {
    calls.push(e.argv)
    const isFolders = e.argv[2] === '--folders'
    if (fails && !isFolders) {
      throw new Error('kamaji: no such file')
    }
    const stdout = isFolders ? `${folders.join('\n')}\n` : text
    return { value: { exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('tool.call', () => ({ result: {}, context }))
  on('ui.log', () => ({ value: undefined }))
  return calls
}

const FOLDERS = ['kamaji', 'artifact', '--folders']
const RECORD = ['kamaji', 'artifact', '--session', SESSION]

test('records_a_write_and_an_edit_in_a_folder_of_the_config', async ($, on) => {
  const calls = runs(on)

  await $.tool.call({ tool: 'Write', file_path: '/ai/app/thoughts/a.md', content: '# A' })
  await $.tool.call({ tool: 'Edit', file_path: '/ai/app/thoughts/b.md', old_string: 'a', new_string: 'b' })

  expect(calls).toEqual([
    FOLDERS,
    [...RECORD, '--new', '/ai/app/thoughts/a.md'],
    [...RECORD, '--new', '/ai/app/thoughts/b.md'],
  ])
})

test('records_a_read_handoff_only', async ($, on) => {
  const calls = runs(on)

  await $.tool.call({ tool: 'Read', file_path: '/ai/app/thoughts/a.md' })
  await $.tool.call({ tool: 'Read', file_path: '/ai/app/handoffs/h.md' })

  expect(calls).toEqual([[...RECORD, '/ai/app/handoffs/h.md']])
})

test('ignores_a_write_outside_the_folders_of_the_config', async ($, on) => {
  const calls = runs(on)

  await $.tool.call({ tool: 'Write', file_path: '/ai/app/specs/a.md', content: 'x' })
  await $.tool.call({ tool: 'Write', file_path: '/tmp/a.md', content: 'x' })

  expect(calls).toEqual([FOLDERS])
})

test('a_failed_call_does_not_block_the_tool', async ($, on) => {
  const calls = runs(on, { fails: true })

  const result = await $.tool.call({ tool: 'Write', file_path: '/ai/app/thoughts/p.md', content: '# P' })

  expect(calls).toEqual([FOLDERS, [...RECORD, '--new', '/ai/app/thoughts/p.md']])
  expect(result.deny).toBeUndefined()
  expect(result.isError ?? false).toBe(false)
  expect(result.context).toBeUndefined()
})

const NEXT = 'The file of the phase `think` is saved.'
const THOUGHT = { tool: 'Write', file_path: '/ai/app/thoughts/a.md', content: '# A' } as const

test('adds_the_text_of_a_new_file_to_the_context_of_a_write_and_an_edit', async ($, on) => {
  runs(on, { text: `${NEXT}\n`, context: ['other'] })

  const written = await $.tool.call(THOUGHT)
  const edited = await $.tool.call({ ...THOUGHT, tool: 'Edit', old_string: 'a', new_string: 'b' })

  expect(written.context).toEqual(['other', NEXT])
  expect(edited.context).toEqual(['other', NEXT])
})

test('records_the_file_of_a_subagent_with_no_text', async ($, on) => {
  const calls = runs(on, { text: `${NEXT}\n` })

  const result = await $.tool.call({ ...THOUGHT, agentId: 'a1' })

  expect(calls).toEqual([FOLDERS, [...RECORD, '--new', '/ai/app/thoughts/a.md']])
  expect(result.context).toBeUndefined()
})

test('an_empty_output_adds_no_context', async ($, on) => {
  runs(on)

  const result = await $.tool.call(THOUGHT)

  expect(result.context).toBeUndefined()
})

test('a_read_handoff_adds_no_context', async ($, on) => {
  runs(on, { text: `${NEXT}\n` })

  const result = await $.tool.call({ tool: 'Read', file_path: '/ai/app/handoffs/h.md' })

  expect(result.context).toBeUndefined()
})

const SINCE = 1_700_000_000_000
const AFTER = ['kamaji', 'after-command', '--session', SESSION, '--since', String(SINCE)]

test('starts_kamaji_after_a_command_with_a_folder_name_or_a_commit_only', async ($, on) => {
  mock.clock(on, { now: SINCE })
  const calls = runs(on)

  await $.tool.call({ tool: 'Bash', command: 'git commit -m a' })
  await $.tool.call({ tool: 'Bash', command: 'ls /tmp' })
  await $.tool.call({ tool: 'Bash', command: 'cat >/ai/app/thoughts/a.md' })

  expect(calls).toEqual([[...AFTER, 'git commit -m a'], FOLDERS, [...AFTER, 'cat >/ai/app/thoughts/a.md']])
})

test('adds_the_text_after_a_command_to_the_context_of_the_main_session_only', async ($, on) => {
  mock.clock(on, { now: SINCE })
  const calls = runs(on, { text: `${NEXT}\n`, context: ['other'] })
  const commit = { tool: 'Bash', command: 'git commit -m a' } as const

  const main = await $.tool.call(commit)
  const subagent = await $.tool.call({ ...commit, agentId: 'a1' })

  expect(main.context).toEqual(['other', NEXT])
  expect(subagent.context).toEqual(['other'])
  expect(calls.length).toBe(2)
})

test('a_failed_call_after_a_command_does_not_change_the_result', async ($, on) => {
  mock.clock(on, { now: SINCE })
  runs(on, { fails: true })

  const result = await $.tool.call({ tool: 'Bash', command: 'git commit -m a' })

  expect(result.isError ?? false).toBe(false)
  expect(result.context).toBeUndefined()
})

const DATE = { name: 'currentDate', text: '2026-01-01' }

test('adds_the_workflow_to_the_context_of_the_conversation', async ($, on) => {
  const calls = runs(on, { text: '# Workflow of this repo\n' })
  on('prompt.context', () => ({ blocks: [DATE] }))

  const { blocks } = await $.prompt.context({ blocks: [DATE] })

  expect(blocks).toEqual([DATE, { name: 'kamajiWorkflow', text: '# Workflow of this repo' }])
  expect(calls).toEqual([['kamaji', 'context', '--session', SESSION]])
})

for (const [name, options] of [
  ['an_empty_output', {}],
  ['a_failed_call', { fails: true }],
] as const) {
  test(`${name}_adds_no_block`, async ($, on) => {
    runs(on, options)
    on('prompt.context', () => ({ blocks: [DATE] }))

    const { blocks } = await $.prompt.context({ blocks: [DATE] })

    expect(blocks).toEqual([DATE])
  })
}

test('forgets_the_views_of_an_ended_stream_at_the_first_new_line', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(stack()), '{"type": "sidebar"}\n'])
  await start($, '/r-wt')
  await clock.settle()

  await clock.advance(2000)

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

test('clears_a_removed_view', async ($, on) => {
  const clock = mock.clock(on)
  const removed = JSON.stringify({ type: 'view', key: 'app-1', removed: true }) + '\n'
  follow(on, [line(stack()) + removed])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

test('draws_nothing_when_follow_fails', async ($, on) => {
  const clock = mock.clock(on)
  follow(on, [line(stack()), null])
  await start($, '/r-wt')
  await clock.settle()

  await clock.advance(2000)

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })
  expect(await texts(ui)).toEqual([])
  await ui.unmount()
})

test('shows_a_file_under_home_with_a_tilde', async ($, on) => {
  const clock = mock.clock(on)
  const view = withWork(stack(), { artifacts: [{ kind: 'spec', target: '/home/u/.ai/app/specs/a.md' }] })
  follow(on, [line(view)])
  await start($, '/r-wt')
  await clock.settle()

  const ui = await $.ui.mount({ ...BAND, surface: 'terminal' })

  expect(await texts(ui)).toContain('~/.ai/app/specs/a.md')
  await ui.unmount()
})

test('puts_a_target_that_does_not_fit_under_its_label', async ($, on) => {
  const clock = mock.clock(on)
  const view = stack()
  view.works[0]!.branches = view.works[0]!.branches.map(branch => ({
    ...branch,
    artifacts: [{ kind: 'PR', target: 'https://g/' + 'x'.repeat(40) }],
  }))
  follow(on, [line(view)])
  await start($, '/r-wt')
  await clock.settle()

  const wide = await $.ui.mount({ ...BAND, surface: 'terminal' })
  const beside = await wide.find({ key: 'artifact-0-0' })
  await wide.unmount()
  const narrow = await $.ui.mount({ ...BAND, props: { ...BAND.props, bodyColumns: 60 }, surface: 'terminal' })
  const under = await narrow.find({ key: 'artifact-0-0' })
  await narrow.unmount()

  expect(beside?.props.flexDirection).toBe('row')
  expect(under?.props.flexDirection).toBe('column')
})
