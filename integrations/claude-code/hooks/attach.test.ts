import { expect, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { ChildPiece, On } from 'claude-code'

const POLL_MS = 1

/** The runtime has it, but the types of the test kit do not. */
declare function setTimeout(run: (value: unknown) => void, delayMs: number): unknown

/**
 * `write` gives a piece to the running `kamaji attach`, and `sent` has its input. `ran` has the
 * commands and the prompts. `answers` is what Claude Code does with the next ones.
 */
function harness(on: On) {
  const opened: (readonly string[])[] = []
  const sent: unknown[] = []
  const ran: unknown[] = []
  const pieces: ChildPiece[] = []
  const answers: { drop?: string; isRejected?: boolean } = {}
  let blockCount = 0
  let wakeRead = () => {}
  let wakeSleep = () => {}
  on('ui.log', () => ({ value: undefined }))
  on('env.get', () => ({ value: '/home/u' }))
  on('session.id', () => ({ value: 's1' }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  on('session.state', (_, e) => ({ status: e.status }))
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '42' } }))
  // `kamaji follow` runs with no output.
  on('process.spawn', async function* () {
    await new Promise(() => {})
    return { value: { code: 0, signal: null } }
  })
  on('clock.sleep', async () => {
    blockCount += 1
    await new Promise<void>(resolve => (wakeSleep = resolve))
    return { value: undefined }
  })
  on('process.open', (_, e) => {
    opened.push(e.argv)
    return { value: { pid: 7 } }
  })
  on('process.read', async () => {
    blockCount += 1
    while (pieces.length === 0) {
      await new Promise<void>(resolve => (wakeRead = resolve))
    }
    return { value: pieces.shift()! }
  })
  on('process.send', (_, e) => {
    expect(e.text.endsWith('\n')).toBe(true)
    sent.push(JSON.parse(e.text))
    return { value: undefined }
  })
  on('command.list', () => ({
    value: ['clear', 'rename', 'a', 'plugin:b'].map(name => ({ name, description: '', source: 'user' as const })),
  }))
  on('command.run', (_, e) => {
    if (answers.isRejected === true) {
      throw new Error('the command was removed from the queue before it ran')
    }
    ran.push([e.command, e.args])
    return { text: '' }
  })
  on('prompt.submit', (_, e): { text: string } | { drop: string } => {
    expect(e.origin).toMatchObject({ asUser: true })
    ran.push(e.text)
    return answers.drop === undefined ? { text: e.text } : { drop: answers.drop }
  })
  const untilBlockedAgain = async (wake: () => void) => {
    const before = blockCount
    wake()
    await until(() => blockCount > before)
  }
  const write = (piece: ChildPiece) =>
    untilBlockedAgain(() => {
      pieces.push(piece)
      wakeRead()
    })
  return {
    opened,
    sent,
    ran,
    answers,
    write,
    submit: async (id: string, text: string) => {
      const before = sent.length
      await write({ stream: 'stdout', text: JSON.stringify({ type: 'submit', id, text }) + '\n' })
      await until(() => sent.length > before)
    },
    endSleep: () => untilBlockedAgain(() => wakeSleep()),
    /** Resolves when the mod is attached and waits for the first piece. */
    start: ($: Engine) =>
      untilBlockedAgain(() => {
        // The test kit resolves this late while a read blocks. If the test ends before, it rejects.
        $.session.start({ cwd: '/r-wt', surface: 'terminal', isInteractive: true }).catch(() => undefined)
      }),
  }
}

/** A condition that stays false fails the test at the time limit of the kit. */
async function until(condition: () => boolean) {
  while (!condition()) {
    await new Promise(resolve => setTimeout(resolve, POLL_MS))
  }
}

test('attaches_with_the_pid_of_the_harness_process_and_runs_a_command', async ($, on) => {
  const { opened, sent, ran, submit, start } = harness(on)
  await start($)

  await submit('7', '/clear Old  title\nline 2')

  expect(opened).toEqual([['kamaji', 'attach', '--harness-pid', '42']])
  expect(ran).toEqual([['clear', 'Old  title\nline 2']])
  expect(sent).toEqual([{ type: 'submitted', id: '7', result: 'ok' }])
})

test('submits_a_prompt_as_the_user', async ($, on) => {
  const { sent, ran, submit, start } = harness(on)
  await start($)

  await submit('1', 'AB-1\n\nFix it')

  expect(ran).toEqual(['AB-1\n\nFix it'])
  expect(sent).toEqual([{ type: 'submitted', id: '1', result: 'ok' }])
})

for (const [name, text] of [
  ['two_commands', '/a /plugin:b task'],
  ['two_commands_on_two_lines', '/a\n /plugin:b task'],
  ['an_unknown_command', '/other task'],
  ['a_command_after_a_newline', '\n/a task'],
] as const) {
  test(`does_not_run_${name}`, async ($, on) => {
    const { sent, ran, submit, start } = harness(on)
    await start($)

    await submit('1', text)

    expect(ran).toEqual([])
    expect(sent).toEqual([{ type: 'submitted', id: '1', result: 'unsupported' }])
  })
}

test('runs_a_command_with_a_path_as_its_argument', async ($, on) => {
  const { ran, submit, start } = harness(on)
  await start($)

  await submit('1', '/a /home/u/spec.md')

  expect(ran).toEqual([['a', '/home/u/spec.md']])
})

test('reports_a_dropped_prompt', async ($, on) => {
  const { sent, answers, submit, start } = harness(on)
  answers.drop = 'the session was stopped'
  await start($)

  await submit('1', 'go')

  expect(sent).toEqual([{ type: 'submitted', id: '1', result: 'failed', error: 'the session was stopped' }])
})

test('reports_a_rejected_command', async ($, on) => {
  const { sent, answers, submit, start } = harness(on)
  answers.isRejected = true
  await start($)

  await submit('1', '/clear old')

  expect(sent).toEqual([{ type: 'submitted', id: '1', result: 'failed', error: expect.any(String) }])
})

test('reads_a_line_in_two_pieces', async ($, on) => {
  const { sent, ran, write, start } = harness(on)
  await start($)

  await write({ stream: 'stdout', text: '{"type":"submit","id":"1",' })
  await write({ stream: 'stdout', text: '"text":"go"}\n' })
  await until(() => sent.length === 1)

  expect(ran).toEqual(['go'])
})

test('attaches_again_after_an_end', async ($, on) => {
  const { opened, sent, write, submit, endSleep, start } = harness(on)
  await start($)

  await write({ exit: { code: 0, signal: null } })
  const openedBeforeWait = opened.length
  await endSleep()
  await submit('1', 'go')

  expect(openedBeforeWait).toBe(1)
  expect(opened.length).toBe(2)
  expect(sent).toEqual([{ type: 'submitted', id: '1', result: 'ok' }])
})

const WAITS = { type: 'waits', waits: true }
const RUNS = { type: 'waits', waits: false }

test('reports_that_a_dialog_blocks_the_agent_and_its_end', async ($, on) => {
  const { sent, start } = harness(on)
  await start($)

  await $.session.state({ status: 'busy' })
  await $.session.state({ status: 'waiting', waitingFor: 'permission prompt' })
  await $.session.state({ status: 'waiting', waitingFor: 'dialog open' })
  await $.session.state({ status: 'idle' })
  await until(() => sent.length === 4)

  expect(sent).toEqual([RUNS, WAITS, WAITS, RUNS])
})

test('reports_no_waiting_after_the_end_of_a_session', async ($, on) => {
  const { sent, start } = harness(on)
  await start($)
  await $.session.state({ status: 'waiting', waitingFor: 'dialog open' })

  await $.session.end({ reason: 'resume', sessionId: 's1', resume: { id: 's1' } })
  await until(() => sent.length === 2)

  expect(sent).toEqual([WAITS, RUNS])
})

test('reports_a_waiting_agent_again_after_a_new_connection', async ($, on) => {
  const { sent, write, endSleep, start } = harness(on)
  await start($)
  await write({ exit: { code: 0, signal: null } })
  await $.session.state({ status: 'waiting', waitingFor: 'input needed' })
  const sentWithNoConnection = sent.length

  await endSleep()

  expect(sentWithNoConnection).toBe(0)
  expect(sent).toEqual([WAITS])
})
