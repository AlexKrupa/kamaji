import type { EngineInterface } from 'claude-code'

const RESTART_MS = 2000

type Submit = { type: 'submit'; id: string; text: string }
type Result = { result: 'ok' } | { result: 'unsupported' } | { result: 'failed'; error: string }
type Child = Awaited<ReturnType<EngineInterface['process']['open']>>['token']

let child: Child | null = null
/** A dialog blocks the agent. */
let isWaiting = false

function log($: EngineInterface, text: string) {
  $.ui.log(`kamaji attach: ${text}`, { to: 'debug' })
}

function commandOf(text: string): { command: string; args: string } | null {
  const match = /^\/(\S+)(?:\s([^]*))?$/.exec(text)
  return match === null ? null : { command: match[1]!, args: match[2] ?? '' }
}

/** Resolves after a command ran, and for a prompt or a skill at the start of its turn. */
async function run($: EngineInterface, text: string): Promise<Result> {
  if (!text.trimStart().startsWith('/')) {
    const { drop } = await $.prompt.submit({ text, asUser: true })
    return drop === undefined ? { result: 'ok' } : { result: 'failed', error: drop }
  }
  const names = (await $.command.list()).map(command => command.name)
  const first = commandOf(text)
  if (first === null || !names.includes(first.command)) {
    return { result: 'unsupported' }
  }
  // Claude Code loads only the first of several commands of a mod.
  const second = commandOf(first.args.trimStart())
  if (second !== null && names.includes(second.command)) {
    return { result: 'unsupported' }
  }
  await $.command.run(first)
  return { result: 'ok' }
}

async function send($: EngineInterface, token: Child, line: object) {
  await $.process.send({ token, text: JSON.stringify(line) + '\n' })
}

async function answer($: EngineInterface, token: Child, { id, text }: Submit) {
  const result = await run($, text).catch(
    (error): Result => ({ result: 'failed', error: error instanceof Error ? error.message : String(error) }),
  )
  await send($, token, { type: 'submitted', id, ...result })
}

async function serve($: EngineInterface) {
  const { CLAUDE_PID } = await $.process.hookEnv()
  const { token } = await $.process.open({ argv: ['kamaji', 'attach', '--harness-pid', String(CLAUDE_PID)] })
  child = token
  if (isWaiting) {
    await send($, token, { type: 'waits', waits: true })
  }
  let pending = ''
  for (;;) {
    const piece = await $.process.read({ token })
    if ('exit' in piece) {
      child = null
      log($, `exit ${piece.exit.code}`)
      return
    }
    if (!('text' in piece)) {
      continue
    }
    if (piece.stream === 'stderr') {
      log($, piece.text)
      continue
    }
    const lines = (pending + piece.text).split('\n')
    pending = lines.pop()!
    for (const line of lines) {
      const value = JSON.parse(line)
      if (value.type === 'submit') {
        answer($, token, value).catch(error => log($, String(error)))
      }
    }
  }
}

/** Runs the texts of `kamaji submit-after-turn` for the life of the module. */
export async function attach($: EngineInterface) {
  for (;;) {
    await serve($).catch(error => log($, String(error)))
    await $.clock.sleep(RESTART_MS)
  }
}

/** Tells the daemon whether a dialog blocks the agent. A new connection gets the last value again. */
export function setWaiting($: EngineInterface, value: boolean) {
  isWaiting = value
  if (child !== null) {
    send($, child, { type: 'waits', waits: value }).catch(error => log($, String(error)))
  }
}
