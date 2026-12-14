// The list skein gives the agent at a Stop, through the whole module (`claude plugin test
// src/plugin` loads it from register.tsx): skein's `housekeeping` from the signal file, as the
// stop's block reason, so the agent clears what it judges stale before it goes (SKEIN-1814).
//
// Nothing sits beneath the plugin but what each test puts there: the signal file through
// `fs.read`, and the settings hooks' answer to the Stop.

import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

const NOW = Date.parse('2026-12-14T12:00:00Z')
const STATE = '/fleet-root-example/.skein/state/web-main'
const stamp = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z')

const LIST =
  'skein: before you stop, clear what is stale. What this box can remove and make again, biggest first, with what skein can tell about each:\n' +
  '- ~/.cache/skein/claude/claude-1000/-p/other: scratchpad, 2.0G; session running, transcript last written 5m ago\n' +
  '- ~/.cache/skein/claude/claude-1000/-p/old: scratchpad, 1.0G; session not running, transcript last written 3d ago\n' +
  'Which of these are stale is yours to judge: call `skein_clean` with `paths` set to the ones you choose, named as listed.'

/** The engine and the box: a signal file `ago` seconds old whenever it is read, carrying
 * `housekeeping`, and the settings hooks beneath answering the Stop with `beneath`. */
function engine(on: On, housekeeping: string, ago = 30, beneath: { block?: string } = {}) {
  const clock = mock.clock(on, { now: NOW })
  mock.env(on, { SKEIN_BOX: 'web-main', SKEIN_STATE: STATE })
  on('classic.Stop', () => beneath)
  on('fs.read', (_, e) => {
    if (e.path === `${STATE}/signals/resources.json`) {
      return { value: JSON.stringify({ at: stamp(clock.now() - ago * 1000), asks: [], housekeeping }) }
    }
    throw new Error(`no such file: ${e.path}`)
  })

  return clock
}

const STOP = { stop_hook_active: false, background_tasks: [] } as never
const CONTINUED = { stop_hook_active: true, background_tasks: [] } as never

// What would make it fail: the Stop not hooked for the list, the list not read from the signal
// file, or not handed back as the block. Watched: with `housekeepingStop` not called in
// register.tsx's `classic.Stop`, the first stop came back with no block and this failed.
test('a stop is blocked once with skein\'s list, and not again in the day', async ($, on) => {
  const clock = engine(on, LIST)

  expect((await $.classic.Stop(STOP)).block).toBe(LIST)
  // The turn the block gave the agent ends in a stop of its own: never held again.
  expect((await $.classic.Stop(CONTINUED)).block).toBeUndefined()
  // A later stop inside the day goes.
  await clock.advance(60 * 60 * 1000)
  expect((await $.classic.Stop(STOP)).block).toBeUndefined()
  // A day on, the list is given again.
  await clock.advance(24 * 60 * 60 * 1000)
  expect((await $.classic.Stop(STOP)).block).toBe(LIST)
})

// What would make it fail: a stale file believed, or an empty list blocking the stop. Watched:
// with the `STALE_AFTER_MS` check dropped from `listed`, the ten-minute-old file blocked the stop.
test('no list, or a stale signal file, lets the stop go', async ($, on) => {
  engine(on, LIST, 600)
  expect((await $.classic.Stop(STOP)).block).toBeUndefined()
})

test('an empty list lets the stop go', async ($, on) => {
  engine(on, '')
  expect((await $.classic.Stop(STOP)).block).toBeUndefined()
})

// What would make it fail: the list replacing a block the settings hooks gave (the mailbox's
// stop-check, mail that arrived mid-turn). Watched: with `block: list` returned whatever was
// beneath, the mail's reason was lost and this failed.
test('a block from beneath is kept, and the list follows it', async ($, on) => {
  engine(on, LIST, 30, { block: 'You have mail.' })
  expect((await $.classic.Stop(STOP)).block).toBe(`You have mail.\n\n${LIST}`)
})
