// A box whose turn died on a usage limit is woken once when the limit resets, through the whole
// module (SKEIN-1368). Nothing sits beneath the plugin: the API's failure is `classic.StopFailure`
// raised here, and the rate-limit windows are the session's usage as each test sets it, which, as
// the engine's do, keep the last response's reading after its `resetsAt` has passed.

import { expect, mock, test } from 'claude-code/testing'
import type { On, SessionRateLimit } from 'claude-code'
import type { MockClock } from 'claude-code/testing'

const NOW = Date.parse('2026-12-22T12:00:00Z')
const START = { cwd: '/boxes/web-main/tree', surface: 'terminal', isInteractive: true } as const
const TICK = 15_000
const RESET = NOW + 5 * 60_000
const at = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z')
const RESETS_AT = at(RESET)
const TOLD = `skein: the usage limit your last turn stopped on (the five_hour window) reset at ${RESETS_AT}. Carry on from where that turn stopped.`

type Box = { clock: MockClock; windows: SessionRateLimit[]; submitted: string[] }

function engine(on: On, store: Record<string, unknown> = {}): Box {
  const b: Box = { clock: mock.clock(on, { now: NOW }), windows: [], submitted: [] }
  mock.env(on, { HOME: '/home/agent', SKEIN_BOX: 'web-main', SKEIN_STATE: '/run/skein/state/web-main' })
  mock.store(on, store)
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('classic.StopFailure', () => ({}))
  on('session.usage', () => ({ value: { startedAt: NOW, context: {}, rateLimits: b.windows } as never }))
  on('fs.read', (_, e) => {
    throw new Error(`ENOENT: ${e.path}`)
  })
  on('fs.list', (_, e) => {
    throw new Error(`ENOENT: ${e.path}`)
  })
  on('process.run', () => ({ value: { exitCode: 1, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }))
  on('prompt.submit', (_, e) => {
    b.submitted.push(e.text)

    return { text: e.text }
  })

  return b
}

/** A main-loop turn that the API ended, with `error`; `agent` for a subagent's. */
async function died($: { classic: { StopFailure: (e: never) => Promise<unknown> }; turn: { start: (e: never) => Promise<unknown>; complete: (e: never) => Promise<unknown> } }, turnId: string, error = 'rate_limit', agent?: string) {
  await $.turn.start({ text: 'work', turnId } as never)
  await $.turn.complete({ answer: '', durationMs: 5, isAborted: false, turnId, reason: 'error' } as never)
  await $.classic.StopFailure({ error, ...(agent === undefined ? {} : { agent_id: agent }) } as never)
}

// What would make it fail: a box left idle once the limit it stopped on resets, woken before the
// reset, told in other words, or woken again at the next tick. Watched: with `limitStopFailure` not
// called from register.tsx's `classic.StopFailure`, `submitted` stayed [] and the second comparison
// failed; with `reset` not waiting for `SLACK_MS` past the reset, it failed too.
test('a turn that died on a usage limit wakes the box once, after the limit resets', async ($, on) => {
  const b = engine(on)
  b.windows = [
    { kind: 'five_hour', percentUsed: 100, resetsAt: RESETS_AT },
    { kind: 'seven_day', percentUsed: 41, resetsAt: at(NOW + 3 * 86_400_000) },
  ]
  await $.session.start(START)
  await died($, 't1')

  await b.clock.set(RESET)
  expect(b.submitted).toEqual([])
  await b.clock.advance(60_000 + TICK)
  expect(b.submitted).toEqual([TOLD])

  await b.clock.advance(TICK * 4)
  expect(b.submitted.length).toBe(1)
})

// What would make it fail: a box woken at the reset although a turn already moved it on.
// Watched: with `limitTurnStart` not called from wake.ts's `onTurnStart`, `submitted` read [TOLD].
test('a turn started before the reset, by anyone, means no wake for it', async ($, on) => {
  const b = engine(on)
  b.windows = [{ kind: 'five_hour', percentUsed: 100, resetsAt: RESETS_AT }]
  await $.session.start(START)
  await died($, 't1')
  await $.turn.start({ text: 'the person typed', turnId: 't2' })
  await $.turn.complete({ answer: 'ok', durationMs: 5, isAborted: false, turnId: 't2', reason: 'answer' })

  await b.clock.set(RESET + 60_000 + TICK * 3)
  expect(b.submitted).toEqual([])
})

// What would make it fail: a subagent's failure, or another kind of error, read as the box's own
// turn stopping on a limit; or a limit with no reset time to wait for arming a wake.
// Watched: with the `e.error !== 'rate_limit'` test dropped, `submitted` read [TOLD].
test("another error, a subagent's limit, or no window to wait on wakes nothing", async ($, on) => {
  const b = engine(on)
  b.windows = [{ kind: 'five_hour', percentUsed: 100, resetsAt: RESETS_AT }]
  await $.session.start(START)
  await died($, 't1', 'overloaded')
  await $.classic.StopFailure({ error: 'rate_limit', agent_id: 'lane-1' } as never)
  await b.clock.set(RESET + 60_000 + TICK * 3)
  expect(b.submitted).toEqual([])

  // Far from full, it is no limit to wait on, though it resets a minute from now.
  b.windows = [{ kind: 'five_hour', percentUsed: 12, resetsAt: at(b.clock.now() + 60_000) }]
  await died($, 't2')
  await b.clock.advance(3 * 60_000)
  expect(b.submitted).toEqual([])
})

// What would make it fail: one reset told twice, when the woken turn dies again and the reading is
// still the stale one, at 100% with its `resetsAt` passed. Watched: with `current` keeping every
// window, the second failure armed the passed reset again and a second prompt came.
test('a reset is told once, whatever fails on the stale reading after it, across a reload', async ($, on) => {
  const store: Record<string, unknown> = {}
  const b = engine(on, store)
  b.windows = [{ kind: 'five_hour', percentUsed: 100, resetsAt: RESETS_AT }]
  await $.session.start(START)
  await died($, 't1')
  await b.clock.set(RESET + 60_000 + TICK)
  expect(b.submitted).toEqual([TOLD])

  await $.session.start(START)
  await died($, 't2')
  await b.clock.advance(TICK * 4)
  expect(b.submitted).toEqual([TOLD])
})

// What would make it fail: a turn that died near, not at, a limit left with nothing to wait on.
// Watched: with the `near` branch of `waitedOn` returning null, `submitted` stayed [].
test('a turn that died on a window near full waits on that window', async ($, on) => {
  const b = engine(on)
  b.windows = [
    { kind: 'five_hour', percentUsed: 97.5, resetsAt: RESETS_AT },
    { kind: 'seven_day', percentUsed: 91, resetsAt: at(NOW + 3 * 86_400_000) },
  ]
  await $.session.start(START)
  await died($, 't1')
  // The seven-day window is at 91%: pacing holds nothing a reset is, and no CI is watched here.
  await b.clock.set(RESET + 60_000 + TICK)
  expect(b.submitted).toEqual([TOLD])
})
