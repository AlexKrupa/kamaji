import { expect, test } from 'claude-code/testing'
import type { Engine } from 'claude-code/testing'
import type { On } from 'claude-code'

const ENV = { CLAUDE_CODE_SESSION_ID: 's1', CLAUDE_PID: '42' }

const POLL_MS = 1
/** Only for a check that nothing happens: under load it is too short to wait for a result. */
const SETTLE_MS = 50

/** The runtime has it, but the types of the test kit do not. */
declare function setTimeout(run: (value: unknown) => void, delayMs: number): unknown

type Wait = { input: string | undefined; env: unknown; end: (code: number, text?: string) => void }
type Submit = { text: string; enter: () => void; drop: () => void; fail: () => void }

/** Each wait blocks until the test calls `end`, and each submit until one of its functions. */
function harness(on: On) {
  const waits: Wait[] = []
  const submits: Submit[] = []
  const counts = { running: 0, mostRunning: 0, logs: 0, turns: 0 }
  on('session.cwd', () => ({ value: '/r-wt' }))
  on('process.hookEnv', () => ({ value: ENV }))
  on('ui.log', () => {
    counts.logs += 1
    return { value: undefined }
  })
  on('turn.start', (_, e) => {
    counts.turns += 1
    return { turnId: e.turnId }
  })
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  on('process.spawn', async function* (_, e) {
    counts.running += 1
    counts.mostRunning = Math.max(counts.mostRunning, counts.running)
    const ended = await new Promise<{ code: number; text: string }>(resolve => {
      waits.push({ input: e.input, env: e.env, end: (code, text = '') => resolve({ code, text }) })
    })
    counts.running -= 1
    if (ended.text !== '') {
      yield { stream: 'stderr' as const, text: ended.text }
    }
    return { value: { code: ended.code, signal: null } }
  })
  on('prompt.submit', (_, e) => {
    expect(e.wait).toBe(false)
    return new Promise((resolve, reject) => {
      submits.push({
        text: e.text,
        enter: () => resolve({ text: e.text }),
        drop: () => resolve({ drop: 'the prompt was removed from the queue before it ran' }),
        fail: () => reject(new Error('no such option')),
      })
    })
  })
  return { waits, submits, counts }
}

/** `settle` of the mocked clock takes a second while a wait blocks. */
function settle() {
  return new Promise(resolve => setTimeout(resolve, SETTLE_MS))
}

/** A condition that stays false fails the test at the time limit of the kit. */
async function until(condition: () => boolean) {
  while (!condition()) {
    await new Promise(resolve => setTimeout(resolve, POLL_MS))
  }
}

async function endTurn($: Engine, turnId: string) {
  await $.turn.complete({ turnId, answer: 'done', reason: 'answer', durationMs: 1, isAborted: false })
}

async function endSession($: Engine, reason: 'clear' | 'resume') {
  await $.session.end({ reason, sessionId: 's1', resume: { id: 's1' } })
}

/**
 * The test kit resolves `$.turn.start` late while a wait blocks, so the test does not await it. If the
 * test ends before, the call rejects.
 */
function startTurn($: Engine, turnId: string, agentId?: string) {
  $.turn.start({ text: 'go', turnId, ...(agentId === undefined ? {} : { agentId }) }).catch(() => undefined)
}

test('gives_each_delivery_of_a_turn_to_the_agent', async ($, on) => {
  const { waits, submits } = harness(on)
  startTurn($, 't1')
  await until(() => waits.length === 1)

  waits[0]!.end(2, '{"kind":"message","text":"one"}\n')
  await until(() => submits.length === 1)
  submits[0]!.enter()
  await until(() => waits.length === 2)
  waits[1]!.end(2, 'kamaji error: token expired\n')
  await until(() => submits.length === 2)

  expect(submits.map(submit => submit.text)).toEqual([
    '{"kind":"message","text":"one"}',
    'kamaji error: token expired',
  ])
  expect(waits[0]!.env).toEqual(ENV)
  expect(JSON.parse(waits[0]!.input!)).toEqual({ cwd: '/r-wt' })
})

for (const end of ['drop', 'fail'] as const) {
  test(`gives_a_text_again_at_the_next_turn_after_a_${end}`, async ($, on) => {
    const { waits, submits, counts } = harness(on)
    startTurn($, 't1')
    await until(() => waits.length === 1)
    waits[0]!.end(2, 'one')
    await until(() => submits.length === 1)

    submits[0]![end]()
    await until(() => counts.logs === 1)
    await settle()
    const waitsWhileIdle = waits.length
    const submitsWhileIdle = submits.length
    startTurn($, 't2')
    await until(() => submits.length === 2 && waits.length === 2)
    submits[1]!.enter()
    await settle()
    startTurn($, 't3')
    await until(() => counts.turns === 3)
    await settle()

    expect(waitsWhileIdle).toBe(1)
    expect(submitsWhileIdle).toBe(1)
    expect(submits.map(submit => submit.text)).toEqual(['one', 'one'])
    expect(waits.length).toBe(2)
  })
}

for (const [name, code] of [['no_text', 0], ['a_failed_start', 127]] as const) {
  test(`waits_again_only_at_the_next_turn_after_${name}`, async ($, on) => {
    const { waits, submits } = harness(on)
    startTurn($, 't1')
    await until(() => waits.length === 1)

    waits[0]!.end(code, code === 0 ? '' : 'not found')
    await settle()
    const waitsInTurn = waits.length
    startTurn($, 't2')
    await until(() => waits.length === 2)

    expect(waitsInTurn).toBe(1)
    expect(waits.length).toBe(2)
    expect(submits).toEqual([])
  })
}

test('takes_the_watches_of_the_old_session_only_with_the_first_wait_after_a_clear', async ($, on) => {
  const { waits } = harness(on)
  await endSession($, 'clear')
  startTurn($, 't1')
  await until(() => waits.length === 1)
  waits[0]!.end(0)
  await settle()
  startTurn($, 't2')
  await until(() => waits.length === 2)

  expect(waits.map(wait => JSON.parse(wait.input!))).toEqual([
    { cwd: '/r-wt', source: 'clear' },
    { cwd: '/r-wt' },
  ])
})

for (const [reason, texts] of [['clear', ['one', 'one']], ['resume', ['one']]] as const) {
  test(`after_a_${reason}_the_next_turn_gets_${texts.length - 1}_dropped_texts`, async ($, on) => {
    const { waits, submits, counts } = harness(on)
    startTurn($, 't1')
    await until(() => waits.length === 1)
    waits[0]!.end(2, 'one')
    await until(() => submits.length === 1)
    submits[0]!.drop()
    await until(() => counts.logs === 1)

    await endSession($, reason)
    startTurn($, 't2')
    await until(() => waits.length === 2 && submits.length === texts.length)

    expect(submits.map(submit => submit.text)).toEqual([...texts])
  })
}

test('starts_no_wait_for_the_turn_of_a_subagent', async ($, on) => {
  const { waits, counts } = harness(on)

  startTurn($, 't1', 'a1')
  await until(() => counts.turns === 1)
  await settle()

  expect(waits).toEqual([])
})

test('runs_one_wait_at_a_time', async ($, on) => {
  const { waits, submits, counts } = harness(on)
  startTurn($, 't1')
  startTurn($, 't2')
  await until(() => waits.length === 1)
  waits[0]!.end(2, 'one')
  await until(() => submits.length === 1)
  startTurn($, 't3')
  await until(() => counts.turns === 3)
  await settle()
  const waitsBeforeEnter = waits.length

  submits[0]!.enter()
  await until(() => waits.length === 2)

  expect(waitsBeforeEnter).toBe(1)
  expect(waits.length).toBe(2)
  expect(counts.mostRunning).toBe(1)
})

test('waits_again_if_the_stop_hook_replaces_the_wait_in_the_next_turn', async ($, on) => {
  const { waits, counts } = harness(on)
  startTurn($, 't1')
  await until(() => waits.length === 1)
  await endTurn($, 't1')
  startTurn($, 't2')
  await until(() => counts.turns === 2)

  waits[0]!.end(0)
  await until(() => waits.length === 2)
  await endTurn($, 't2')
  waits[1]!.end(0)
  await settle()

  expect(waits.length).toBe(2)
})
