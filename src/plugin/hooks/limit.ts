// A box whose turn died on a usage limit is woken, once, when that limit resets; and skein's own
// wakes go slower as a limit nears (SKEIN-1368).
//
// * **The reset.** A main-loop turn that the API ended with `rate_limit` (`classic.StopFailure`)
//   leaves the agent idle mid-work, and nobody is about to type. The window it ran into is read
//   from the session's own rate-limit figures (`$.session.usage()`): of the windows that have not
//   reset yet, the latest-resetting one at 100% or more, or else the fullest one at `PACE_PERCENT` or
//   more. One reset is armed at a time, its kind and its `resetsAt` its id: a turn that dies on the
//   same window again arms the same one. The wake (wake.ts) tells it at its first idle tick
//   `SLACK_MS` after that time, and forgets it. It cannot be armed again: a window whose `resetsAt`
//   has passed is never the one waited on, whatever the stale reading says. Any later main-loop turn
//   means the box moved on without it, whoever started that turn, and it is forgotten untold. A
//   `rate_limit` with no window to wait on (no subscription figures, or none near full) arms
//   nothing.
// * **Pacing.** The figures are the last response's, so a window whose `resetsAt` has passed is not
//   read as full whatever it said. While a window is at 100% or more, a woken turn would end on the
//   limit at once, so the wake waits, and what it found is told with the reset. While one is at
//   `PACE_PERCENT` or more, only what a person or another box is waiting on wakes it (the owner's
//   answers and refusals, mail): CI results wait for the window to reset.
// * **A full reading holds the owner's own words only while it is fresh** (SKEIN-2167). Only a turn
//   renews the figures, and the limit can be gone long before `resetsAt`: the owner signs the box in
//   to another account, or moves to a bigger plan. So a reading older than `READING_MS`, or of an
//   age this module does not know, does not say whether the limit still holds, and the owner's
//   answers and messages are told. If it does hold, that turn ends on it: the words are in the
//   conversation, the reset is armed again, and the reading is fresh for another `READING_MS`.

import type { ClassicHookInputs, EngineInterface, SessionRateLimit } from 'claude-code'

type Engine = EngineInterface

/** A window this full holds back the wakes nothing waits on. */
export const PACE_PERCENT = 90

/** How long after a window's reset the box is woken: the reset is the API's, not this clock's. */
export const SLACK_MS = 60_000

/** How long after a turn's end its reading of a full window is taken to hold still. */
export const READING_MS = 5 * 60_000

/** `$.store` key: the limit reset the box waits to be woken at, or null. */
export const LIMIT_KEY = 'wake.limit'

/** A limit reset the box is to be woken at. */
type Armed = { id: string; kind: string; resetsAt: string }

/** When a turn last ended in this module, the main loop's or a subagent's: the reading's age. */
let readAt = Number.NEGATIVE_INFINITY

// ------------------------------------------------------------------------------------------------
// The parts wake.ts and register.tsx call
// ------------------------------------------------------------------------------------------------

/** The API ended a turn. On the main loop, on a rate limit, the window it waits on is armed. */
export async function onStopFailure($: Engine, e: ClassicHookInputs['StopFailure']): Promise<void> {
  if (e.agent_id !== undefined || e.error !== 'rate_limit') return
  const now = await $.clock.now()
  const w = waitedOn((await $.session.usage()).rateLimits, now)
  if (w === null || w.resetsAt === undefined) return
  const armed: Armed = { id: `${w.kind}@${w.resetsAt}`, kind: w.kind, resetsAt: w.resetsAt }
  await $.store.set(LIMIT_KEY, armed)
}

/** A main-loop turn started: the box is moving again, so no reset is waited on. */
export async function onTurnStart($: Engine): Promise<void> {
  if ((await $.store.get(LIMIT_KEY)) != null) await $.store.set(LIMIT_KEY, null)
}

/** A turn ended, whoever's: the figures are as new as it is. */
export async function onTurnComplete($: Engine): Promise<void> {
  readAt = await $.clock.now()
}

/** Whether the figures are new enough to say that a full window is still full. */
export async function isFresh($: Engine): Promise<boolean> {
  return (await $.clock.now()) - readAt < READING_MS
}

/** When a reading that is fresh now stops being so, in ms. */
export function freshUntil(): number {
  return readAt + READING_MS
}

/** When the last of the windows at their limit resets, ISO 8601: empty when one of them does not say,
 * null when none is at its limit. */
export async function spentUntil($: Engine): Promise<string | null> {
  const windows = (await $.session.usage()).rateLimits
  const spent = current(windows, await $.clock.now()).filter(w => w.percentUsed >= 100)
  if (spent.length === 0) return null
  const ends = spent.map(w => Date.parse(w.resetsAt ?? ''))

  return ends.every(Number.isFinite) ? new Date(Math.max(...ends)).toISOString() : ''
}

/** The line that the armed limit reset, once its time has come, forgetting it; else none. */
export async function reset($: Engine): Promise<string[]> {
  const armed = asArmed(await $.store.get(LIMIT_KEY))
  if (armed === null) return []
  const at = Date.parse(armed.resetsAt)
  if (!Number.isFinite(at) || (await $.clock.now()) < at + SLACK_MS) return []
  await $.store.set(LIMIT_KEY, null)

  return [toldReset(armed.kind, armed.resetsAt)]
}

/** How full the fullest window that has not reset is, in percent used; 0 with none. */
export async function fullest($: Engine): Promise<number> {
  let windows: SessionRateLimit[]
  try {
    windows = (await $.session.usage()).rateLimits
  } catch {
    return 0
  }
  const now = await $.clock.now()

  return Math.max(0, ...current(windows, now).map(w => w.percentUsed))
}

// ------------------------------------------------------------------------------------------------
// The windows
// ------------------------------------------------------------------------------------------------

/** The windows that have not reset by `now`: a passed `resetsAt` is a window started over. */
function current(windows: SessionRateLimit[], now: number): SessionRateLimit[] {
  return windows.filter(w => {
    const at = w.resetsAt === undefined ? Number.NaN : Date.parse(w.resetsAt)

    return !Number.isFinite(at) || at > now
  })
}

/** The window a turn that died on a rate limit waits on (the head of this file), or null. */
export function waitedOn(windows: SessionRateLimit[], now: number): SessionRateLimit | null {
  const open = current(windows, now).filter(w => w.resetsAt !== undefined)
  const full = open.filter(w => w.percentUsed >= 100)
  if (full.length > 0) return full.reduce((a, b) => (Date.parse(b.resetsAt ?? '') > Date.parse(a.resetsAt ?? '') ? b : a))
  const near = open.filter(w => w.percentUsed >= PACE_PERCENT)
  if (near.length === 0) return null

  return near.reduce((a, b) => (b.percentUsed > a.percentUsed ? b : a))
}

/** What the agent is told when the limit its turn ended on has reset. */
export function toldReset(kind: string, resetsAt: string): string {
  const name = kind.replace(/[^\x21-\x7e]/g, '?')

  return `skein: the usage limit your last turn stopped on (the ${name} window) reset at ${resetsAt}. Carry on from where that turn stopped.`
}

function asArmed(v: unknown): Armed | null {
  if (typeof v !== 'object' || v === null) return null
  const a = v as Record<string, unknown>
  if (typeof a.id !== 'string' || typeof a.kind !== 'string' || typeof a.resetsAt !== 'string') return null

  return { id: a.id, kind: a.kind, resetsAt: a.resetsAt }
}
