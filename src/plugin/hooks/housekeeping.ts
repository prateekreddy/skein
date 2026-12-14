// Before the agent goes: the list of what this box can remove and make again, each item with what
// skein can tell about it, so the agent clears what it judges stale (SKEIN-1814; owner, 2026-12-14:
// "isn't it better for agent to figure what to drop ... stop hook yes btw").
//
// skein writes the list into the signal file as `housekeeping` (`resource_signal::before_stop`),
// non-empty only while what can be removed now comes to 500 MB or more. This hands it to the agent
// as the block reason of a Stop, which the engine gives back to the agent as one more turn.
//
// **Stop, not SessionEnd.** A `session.end` hook's result changes nothing (core echoes
// `{ sessionId }`), and the whole chain runs inside one short wall-clock bound, so nothing said
// there reaches the agent. A Stop's `block` re-prompts it with the reason. Stop fires at the end of
// every turn, and no hook can tell which turn is the last, so the list is given at the first Stop
// that has one and then at most once a day in a session; never to a Stop that a block already
// continued (`stop_hook_active`), so a session is never held in a loop.

import { atom, read, update } from 'claude-code'
import type { ClassicHookInputs, EngineInterface as Engine } from 'claude-code'

import type { SkeinHousekeeping } from '../types'

const given = atom({ plugin: 'skein', key: 'housekeeping' } as const, null, { shape: 'housekeeping-1' })

/** How often one session is given the list at a Stop. */
export const EVERY_MS = 24 * 60 * 60 * 1000

// skein writes the signal file every 60 s, and the plugin believes nothing in one older than five
// minutes (`STALE_AFTER` in `bin/skein-resources`, `band.tsx`'s own).
const STALE_AFTER_MS = 300_000

/** As the main loop stops (`register.tsx`'s one `classic.Stop` hook calls it): the list to block the
 * stop with, or null to let it stop. */
export async function onStop($: Engine, e: ClassicHookInputs['Stop']): Promise<string | null> {
  if (e.stop_hook_active) return null
  const now = await $.clock.now()
  const last = await read($, given)
  if (last !== null && now - last.at < EVERY_MS) return null
  const list = await listed($, now)
  if (list === null) return null
  await update($, given, () => ({ at: now }))

  return list
}

/** skein's list from the signal file while the file is fresh, or null. */
async function listed($: Engine, now: number): Promise<string | null> {
  const state = await $.env.get('SKEIN_STATE')
  if (!state) return null
  try {
    const parsed: unknown = JSON.parse(await $.fs.read(`${state}/signals/resources.json`))
    if (typeof parsed !== 'object' || parsed === null) return null
    const { at, housekeeping } = parsed as Record<string, unknown>
    if (typeof at !== 'string' || typeof housekeeping !== 'string' || housekeeping === '') return null
    const written = Date.parse(at)

    return Number.isNaN(written) || now - written > STALE_AFTER_MS ? null : housekeeping
  } catch {
    return null
  }
}
