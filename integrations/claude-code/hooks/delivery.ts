import type { EngineInterface, On, SessionEndReason } from 'claude-code'

/** As in `hooks.json`: the folder of this file can be a copy of the clone. */
const WAIT = 'exec "$("$HOME/.local/bin/kamaji" root)/integrations/claude-code/wait.sh"'
/** The exit code of `wait.sh` with a text for the agent. */
const HAS_TEXT = 2

let isWaiting = false
/** A turn of the main agent runs, and no wait started since its start. */
let needsWait = false
/** The session ID changed with `/clear`, and no wait started since. */
let isCleared = false
const dropped: string[] = []

function log($: EngineInterface, text: string) {
  $.ui.log(`kamaji wait: ${text}`, { to: 'debug' })
}

/** Resolves with the text for the agent, or an empty text, for example if a newer waiter runs. */
async function nextText($: EngineInterface): Promise<string> {
  // The wait of the `SessionStart` hook can connect later, and only the first one takes the watches.
  const source = isCleared ? 'clear' : undefined
  isCleared = false
  const [cwd, env] = await Promise.all([$.session.cwd(), $.process.hookEnv()])
  const input = JSON.stringify({ cwd, source })
  const wait = $.process.spawn({ argv: ['sh', '-c', WAIT], env, input })
  let text = ''
  for await (const piece of wait) {
    if (piece.stream === 'stderr') {
      text += piece.text
    }
  }
  const { code } = await wait.result
  if (code === HAS_TEXT) {
    return text.trim()
  }
  if (code !== 0) {
    log($, `exit ${code}: ${text}`)
  }
  return ''
}

/** Resolves with false after Esc: Claude Code drops each text until the next prompt of the user. */
async function submit($: EngineInterface, text: string): Promise<boolean> {
  try {
    const { drop } = await $.prompt.submit({ text, wait: false })
    if (drop === undefined) {
      return true
    }
    log($, `text dropped: ${drop}`)
  } catch (error) {
    log($, `text dropped: ${String(error)}`)
  }
  dropped.push(text)
  return false
}

/**
 * After a dropped text, the next lines stay in the daemon until the next turn, because the memory of
 * the mod is lost at the end of the session.
 */
async function deliver($: EngineInterface) {
  if (isWaiting) {
    return
  }
  isWaiting = true
  try {
    let isDelivered = false
    while (needsWait || isDelivered) {
      needsWait = false
      const text = await nextText($)
      isDelivered = text !== '' && (await submit($, text))
    }
  } catch (error) {
    log($, String(error))
  } finally {
    isWaiting = false
  }
}

export function deliverDuringTurns(on: On) {
  // The first model request waits for this hook, so the hook awaits no wait and no submit.
  on('turn.start', ($, e, next) => {
    if (e.agentId === undefined) {
      needsWait = true
      const texts = dropped.splice(0)
      if (texts.length > 0) {
        void submit($, texts.join('\n'))
      }
      void deliver($)
    }
    return next(e)
  })

  on('turn.complete', ($, e, next) => {
    if (e.agentId === undefined) {
      needsWait = false
    }
    return next(e)
  })
}

/** The state of this module continues after `/clear` and `/resume`. */
export function endSession($: EngineInterface, reason: SessionEndReason) {
  isCleared = reason === 'clear'
  if (reason === 'resume' && dropped.length > 0) {
    log($, `texts of the old session lost: ${dropped.splice(0).join('\n')}`)
  }
}
