import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register, ToolCallResult } from 'claude-code'

import type { Artifact, Branch, Ticket, View, ViewRow, Work } from '../types'
import { attach, setWaiting } from './attach'
import { deliverDuringTurns, endSession } from './delivery'

const shownView = atom({ plugin: 'kamaji', key: 'view' } as const, null, { shape: 'view-6' })

const RESTART_MS = 2000
/** A slow daemon start must not hold the tool call or the first prompt. */
const KAMAJI_TIMEOUT_MS = 2000
const LABEL_GAP = 3
/** The border and the padding on both sides of the band. */
const FRAME_COLUMNS = 4
const BULLET_COLUMNS = 2
/** A row that waits for the user has the warning color. The other rows are information. */
const SECTION_COLORS: Record<ViewRow['section'], string> = {
  NeedsYou: 'warning',
  Agent: 'permission',
  Info: 'permission',
}

/**
 * The view of the folder: the view with the longest path that contains it. At the same path,
 * the hub view wins. A view of the main worktree is only for the session of its watch: a
 * different session there, for example a question with no `/hub`, gets no view. Outside git, each
 * session has its own view, also in the same folder.
 */
function pick(views: Map<string, View>, folder: string, session: string): View | null {
  const containing = [...views.values()].filter(
    view =>
      (folder === view.path || folder.startsWith(view.path + '/')) &&
      (!view.outside_git || view.session === session),
  )
  containing.sort((a, b) => b.path.length - a.path.length || Number(b.hub) - Number(a.hub))
  const view = containing[0] ?? null
  return view === null || !view.main || view.session === session ? view : null
}

function isEmpty(view: View): boolean {
  return (
    view.ticket === null &&
    view.works.every(
      work =>
        work.ticket === null &&
        work.phase === null &&
        work.artifacts.length === 0 &&
        work.branches.every(
          branch =>
            branch.ended === null && branch.ticket === null && branch.rows.length === 0 && branch.artifacts.length === 0,
        ),
    )
  )
}

function ticketText(ticket: Ticket): string {
  return ticket.title === null ? ticket.id : `[${ticket.id}] ${ticket.title}`
}

const views = new Map<string, View>()
let folder = ''
let home = ''
let following = false
let isWaking = false

/** A file under `HOME` as `~/...`: shorter, and herdr-pluck opens it. */
function shown(target: string): string {
  return home !== '' && target.startsWith(home + '/') ? '~' + target.slice(home.length) : target
}

/** The session ID changes at `/clear`, so each show reads it. */
async function show($: EngineInterface) {
  const view = pick(views, folder, await $.session.id())
  return update($, shownView, () => ({ view }))
}

/** Shows the view of `folder`, and starts the loops once for the life of the module. */
async function begin($: EngineInterface) {
  home = (await $.env.get('HOME')) ?? ''
  await show($)
  if (following) {
    return
  }
  following = true
  // Each loop ends only when the module unloads, and its last wait then rejects.
  follow($).catch(() => undefined)
  attach($).catch(() => undefined)
}

/**
 * Begins from a draw, where `session.start` did not run in this `$.state`: a Team or Enterprise
 * guard keeps it from user-tier mods, and `/clear`, `/resume` and `/branch` skip it. A draw
 * never writes state, so a timer begins.
 */
function wake($: EngineInterface) {
  if (isWaking) {
    return
  }
  isWaking = true
  $.clock.after(1, () => {
    $.session
      .cwd()
      .then(cwd => {
        folder = cwd
        return begin($)
      })
      .catch(error => $.ui.log(`kamaji band: ${String(error)}`, { to: 'debug' }))
      .finally(() => {
        isWaking = false
      })
  })
}

/** The first lines of a new stream have all views: the views of the stream before go. */
async function take($: EngineInterface, text: string, isFirst: boolean) {
  if (isFirst) {
    views.clear()
  }
  for (const line of text.split('\n')) {
    if (line.trim() === '') {
      continue
    }
    const value = JSON.parse(line)
    if (value.type !== 'view') {
      continue
    }
    if (value.removed === true) {
      views.delete(value.key)
    } else {
      const { type: _, ...view } = value
      views.set(view.key, view as View)
    }
  }
  await show($)
}

/**
 * Runs `kamaji follow` for the life of the module, and again after each end. After an end, the
 * band keeps the last view until the first new line. After a failure, it draws nothing.
 */
async function follow($: EngineInterface) {
  for (;;) {
    let pending = ''
    let isFirst = true
    try {
      const follower = $.process.spawn({ argv: ['kamaji', 'follow'] })
      for await (const { stream, text } of follower) {
        if (stream === 'stderr') {
          $.ui.log(`kamaji follow: ${text}`, { to: 'debug' })
          continue
        }
        const end = (pending + text).lastIndexOf('\n')
        const complete = (pending + text).slice(0, end + 1)
        pending = (pending + text).slice(end + 1)
        if (complete !== '') {
          await take($, complete, isFirst)
          isFirst = false
        }
      }
      const { code } = await follower.result
      if (code !== 0) {
        throw new Error(`exit ${code}`)
      }
      $.ui.log('kamaji follow ended, starting it again', { to: 'debug' })
    } catch (error) {
      $.ui.log(`kamaji follow failed: ${String(error)}`, { to: 'debug' })
      views.clear()
      await show($)
    }
    await $.clock.sleep(RESTART_MS)
  }
}

/** The one folder whose files a read records: an agent reads the handoff of its work. */
const HANDOFFS = 'handoffs'

/** The artifact folder names of the config, for each session folder. */
const artifactFolders = new Map<string, string[]>()

/** The arguments of `kamaji artifact`. Outside git, the work is of the session. */
async function recordArgs($: EngineInterface, args: string[]): Promise<string[]> {
  return ['artifact', '--session', await $.session.id(), ...args]
}

/** The stdout of a `kamaji` call, or null. A failed call goes to the debug log. */
async function runKamaji($: EngineInterface, args: string[]): Promise<string | null> {
  try {
    const run = await $.process.run(['kamaji', ...args], { timeoutMs: KAMAJI_TIMEOUT_MS })
    if (run.exitCode === 0) {
      return run.stdout.trim()
    }
    $.ui.log(`kamaji ${args.join(' ')}: ${run.stderr}`, { to: 'debug' })
  } catch (error) {
    $.ui.log(`kamaji ${args.join(' ')}: ${String(error)}`, { to: 'debug' })
  }
  return null
}

async function writtenFolders($: EngineInterface): Promise<string[]> {
  const cwd = await $.session.cwd()
  const known = artifactFolders.get(cwd)
  if (known !== undefined) {
    return known
  }
  const names = await runKamaji($, ['artifact', '--folders'])
  if (names === null) {
    return []
  }
  artifactFolders.set(cwd, names.split('\n'))
  return names.split('\n')
}

function isIn(folders: string[], path: string): boolean {
  return path.split('/').some(name => folders.includes(name))
}

/**
 * Records a file with one of the folder names in its path. kamaji skips it if the root differs.
 * For a new file, the main session gets the text of kamaji about the next phase.
 */
async function recordWrite(
  $: EngineInterface,
  e: { file_path: string; agentId?: string },
  result: ToolCallResult,
): Promise<ToolCallResult> {
  if (result.deny !== undefined || result.isError === true || !isIn(await writtenFolders($), e.file_path)) {
    return result
  }
  return withText(e, result, await runKamaji($, await recordArgs($, ['--new', e.file_path])))
}

/** Only the main session does the phases, so a subagent gets no text about them. */
function withText(e: { agentId?: string }, result: ToolCallResult, text: string | null): ToolCallResult {
  if (!text || e.agentId !== undefined) {
    return result
  }
  return { ...result, context: [...(result.context ?? []), text] }
}

/** A failed command counts too, because it can have written a file before its error. */
async function recordCommand(
  $: EngineInterface,
  e: { command: string; agentId?: string },
  since: number,
  result: ToolCallResult,
): Promise<ToolCallResult> {
  if (result.deny !== undefined) {
    return result
  }
  const isCommit = e.command.includes('commit')
  if (!isCommit && !(await writtenFolders($)).some(name => name !== '' && e.command.includes(name))) {
    return result
  }
  const args = ['after-command', '--session', await $.session.id(), '--since', String(Math.floor(since)), e.command]
  return withText(e, result, await runKamaji($, args))
}

export const register: Register = on => {
  deliverDuringTurns(on)

  on('session.state', ($, e, next) => {
    setWaiting($, e.status === 'waiting')
    return next(e)
  })

  // Claude Code allows only one hook without a matcher for each event of a plugin.
  on('session.end', ($, e, next) => {
    endSession($, e.reason)
    setWaiting($, false)
    return next(e)
  })

  on('session.start', async ($, e, next) => {
    const started = await next(e)
    folder = e.cwd
    await begin($)
    return started
  })

  on('tool.call', { tool: 'Write' }, async ($, e, next) => recordWrite($, e, await next(e)))

  on('tool.call', { tool: 'Edit' }, async ($, e, next) => recordWrite($, e, await next(e)))

  on('tool.call', { tool: 'Bash' }, async ($, e, next) => {
    const since = await $.clock.now()
    return recordCommand($, e, since, await next(e))
  })

  // The engine asks again after `/clear` and after a compaction.
  on('prompt.context', async ($, e, next) => {
    const result = await next(e)
    const text = await runKamaji($, ['context', '--session', await $.session.id()])
    return text ? { ...result, blocks: [...result.blocks, { name: 'kamajiWorkflow', text }] } : result
  })

  on('tool.call', { tool: 'Read' }, async ($, e, next) => {
    const result = await next(e)
    if (result.deny === undefined && result.isError !== true && isIn([HANDOFFS], e.file_path)) {
      await runKamaji($, await recordArgs($, [e.file_path]))
    }
    return result
  })

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const state = await read($, shownView)
    if (state === null) {
      wake($)
      return next(e)
    }
    const view = state.view
    if (e.props.hasSurvey || view === null || isEmpty(view)) {
      return next(e)
    }
    const { Box, Text, Link } = $.ui.resolve(e)
    const branches = view.works.flatMap(work => work.branches)
    const kinds = [
      ...view.works.flatMap(work => work.artifacts),
      ...branches.flatMap(branch => [...branch.rows, ...branch.artifacts]),
    ].map(item => item.kind.length)
    const labelColumns = Math.max(0, ...kinds) + LABEL_GAP
    const isOneWork = view.works.length === 1

    const ticketElement = (ticket: Ticket) =>
      ticket.url === null ? <Text>{ticketText(ticket)}</Text> : <Link href={ticket.url}>{ticketText(ticket)}</Link>
    const stackText = view.stack_count > 1 ? `stack of ${view.stack_count}` : null
    const firstPhase = isOneWork ? (view.works[0]?.phase ?? null) : null
    const ticketLine = view.ticket === null ? null : <Text bold>{ticketElement(view.ticket)}</Text>
    const stackLine =
      stackText === null ? (
        firstPhase === null ? null : (
          <Text bold>{firstPhase}</Text>
        )
      ) : (
        <Text>
          <Text bold>{stackText}</Text>
          {firstPhase === null ? null : <Text dimColor> · {firstPhase}</Text>}
        </Text>
      )

    // A target that does not fit beside its label goes under it, so that it wraps less.
    const line = (key: string, bullet: JSX.Element, kind: string, body: JSX.Element, isBeside = true) => (
      <Box key={key} flexDirection={isBeside ? 'row' : 'column'}>
        <Text>
          {bullet} <Text dimColor>{kind.padEnd(labelColumns)}</Text>
        </Text>
        <Box flexShrink={1}>{body}</Box>
      </Box>
    )
    const artifactLine = (key: string, artifact: Artifact) => {
      const target = shown(artifact.target)
      const isBeside = BULLET_COLUMNS + labelColumns + target.length <= e.props.bodyColumns - FRAME_COLUMNS
      return line(
        key,
        <Text dimColor>↗</Text>,
        artifact.kind,
        <Text dimColor wrap="wrap">
          {target}
        </Text>,
        isBeside,
      )
    }
    const rowLine = (key: string, row: ViewRow) => {
      const color = SECTION_COLORS[row.section]
      return line(
        key,
        <Text color={color}>{row.section === 'NeedsYou' ? '●' : '·'}</Text>,
        row.kind,
        <Text wrap="wrap">
          {row.what}
          {row.result === null ? '' : <Text color={color}> → {row.result}</Text>}
        </Text>,
      )
    }
    const prText = (number: number) => `${view.forge === 'github' ? '#' : '!'}${number}`
    const endedLine = (key: string, branch: Branch) => {
      const text = [branch.ended, branch.title, ...(branch.number === null ? [] : [prText(branch.number)])].join(' ')
      const url = branch.artifacts.find(artifact => artifact.kind === 'PR')?.target
      return line(
        key,
        <Text dimColor>↗</Text>,
        'PR',
        url === undefined ? <Text wrap="wrap">{text}</Text> : <Link href={url}>{text}</Link>,
      )
    }
    const branchBlock = (branch: Branch, index: number) => {
      if (branch.ended !== null) {
        return endedLine(`branch-${index}`, branch)
      }
      const meta = [...(branch.number === null ? [] : [prText(branch.number)]), ...branch.pr_status]
      return (
        <Box key={`branch-${index}`} flexDirection="column">
          <Text wrap="wrap">
            {branch.position === null ? null : <Text dimColor>{branch.position} </Text>}
            <Text bold>{branch.title}</Text>
            {branch.ticket === null ? null : (
              <Text dimColor>
                {' · '}
                {ticketElement(branch.ticket)}
              </Text>
            )}
            <Text dimColor>{meta.map(part => ` · ${part}`).join('')}</Text>
          </Text>
          {branch.rows.map(row => rowLine(`row-${row.id}`, row))}
          {branch.artifacts.map((artifact, at) => artifactLine(`artifact-${index}-${at}`, artifact))}
        </Box>
      )
    }
    const workLine = (work: Work) => (
      <Text>
        <Text bold>work {work.id}</Text>
        {work.ticket === null ? null : (
          <Text>
            {' · '}
            {ticketElement(work.ticket)}
          </Text>
        )}
        {work.phase === null ? null : <Text dimColor> · {work.phase}</Text>}
      </Text>
    )
    // One index for the branches of all works keeps each key unique.
    const firstIndex = (work: Work) => branches.indexOf(work.branches[0]!)
    const workBlock = (work: Work) => (
      <Box key={`work-${work.id}`} flexDirection="column">
        {isOneWork ? null : workLine(work)}
        <Box flexDirection="column" paddingLeft={isOneWork ? 0 : 2}>
          {work.artifacts.map((artifact, at) => artifactLine(`work-${work.id}-${at}`, artifact))}
          {work.branches.map((branch, at) => branchBlock(branch, firstIndex(work) + at))}
        </Box>
      </Box>
    )

    return (
      <Box flexDirection="column" borderStyle="round" borderDimColor paddingX={1}>
        {ticketLine}
        {stackLine}
        {view.works.map(workBlock)}
      </Box>
    )
  })
}
