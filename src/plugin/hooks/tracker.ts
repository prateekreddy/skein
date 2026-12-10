// Tracker discipline (SKEIN-1366): what this session holds in the tracker, and a gentle word when a
// turn ends with a claim that has gone quiet or is about to run out.
//
// What is held comes from the tracker tools' own answers, heard as they pass: a `claim` adds the
// item, a `complete` or `release` that succeeded takes it away, and a `held` replaces the list with
// the tracker's. Nothing here asks the tracker anything, and nothing here ever releases: the box is
// told, and what to do is the box's call.
//
// The sync plugin keeps a claim alive from outside the session: its monitor renews the lease every
// couple of minutes and, on each renewal the tracker answers, rewrites this session's credential
// file (`~/.claude/sync/<session>.watch`). So that file's modification time is the last renewal.
// Only its time is read. The file holds a credential, and it is never opened here.
//
// The quiet-claim reminder is said once per item, however often the item goes quiet again, and
// never for an item the tracker labels needs-human: that one waits on a person, and telling the box
// to finish it is noise (SKEIN-1616). The label is read from the answers heard, like everything else
// here: `claim`'s briefing and `why`'s item both carry the item's labels.
//
// A claim made before this module loaded (a resumed session, a CLI restart onto a new rollout) was
// never heard. So once a session, as soon as the tracker's `held` is listed, the module asks it
// itself: through `$.tool.call`, which runs every hook but the caller's, so the `tool.call` hook
// below hears the answer exactly as it hears the model's own `held`. It is asked only where the
// permission check already allows it, so no dialog ever opens for it (SKEIN-1400). `held` names an
// item only by its id, so each one this session knows no better is then looked up once with the
// tracker's read-only `why`, on the same rule; where that is not allowed it keeps its id (SKEIN-1401).
//
// The compaction keeper (keeper.ts) reads the same list, through `heldNow`.

import { atom, read, update } from 'claude-code'
import type { EngineInterface, On, SessionStartInput, TurnCompleteInput } from 'claude-code'

import type { SkeinLease, SkeinLeases } from '../types'

export const leases = atom({ plugin: 'skein', key: 'leases' } as const, null, {
  shape: 'leases-2',
})

/** True once this session has asked the tracker's `held` for itself, or decided not to. */
export const seeded = atom({ plugin: 'skein', key: 'leasesSeeded' } as const, false)

/**
 * A tracker tool, by either name the engine lists it under: `mcp__plugin_sync_sync__claim` where
 * the sync plugin's own server is the one connected, `mcp__sync__claim` where the box signs in with
 * its placed token and the user-scope `sync` server stands in the plugin's place (SKEIN-1666).
 */
const TRACKER_TOOL = /^mcp__(?:.+_)?sync__([a-z_]+)$/

/** The tracker's label for an item that waits on a person. */
export const NEEDS_HUMAN = 'needs-human'

/** Turns a lease may go untouched before the box is reminded of it, once. */
export const IDLE_TURNS = 3

/** How close to running out a lease is when the box is warned. */
export const EXPIRY_WARN_MS = 3 * 60 * 1000

type Engine = EngineInterface

export function register(on: On): void {
  on('tool.call', { tool: TRACKER_TOOL }, async ($, e, next) => {
    const done = await next(e)
    const which = TRACKER_TOOL.exec(String(e.tool))
    if (which === null || done.deny !== undefined || done.isError === true) return done
    await heard($, which[1] ?? '', e as unknown as Record<string, unknown>, done.text ?? '')

    return done
  })
}

/** At the session's start, from the one `session.start` hook register.tsx holds (SKEIN-1387). */
export async function onStart($: Engine, _e: SessionStartInput): Promise<void> {
  await seed($)
}

/** As a turn ends, from the one `turn.complete` hook register.tsx holds (SKEIN-1387). */
export async function onTurnComplete($: Engine, e: TurnCompleteInput): Promise<void> {
  if (e.agentId !== undefined) return
  // The tracker's tools may not have been listed yet when the session started.
  try {
    await seed($)
  } catch {
    // Not asked this time; the reminders still run on what was heard.
  }
  await remind($)
}

/**
 * Ask the tracker's `held` once a session, so a claim made before this module loaded is known by
 * its item. Nothing before the tracker is listed; never where the permission check would ask.
 */
async function seed($: Engine): Promise<void> {
  if (await read($, seeded)) return
  const held = (await $.tool.list()).map(t => t.name).find(isHeld)
  if (held === undefined) return
  let first = false
  await update($, seeded, was => {
    first = !was
    return true
  })
  if (!first) return
  const { decision } = await $.tool.check({ tool: held, input: {} })
  if (decision !== 'allow') return
  // Heard by the `tool.call` hook in `register`, like the model's own `held`.
  const done = await $.tool.call({ tool: held })
  if (done.deny !== undefined || done.isError === true) return
  await nameSeeded($, held, done.text ?? '')
}

/**
 * Each lease `held` answered that this session knew no name for, named by one `why` (SKEIN-1401),
 * heard by the same `tool.call` hook. Only where allowed.
 *
 * Driven by `held`'s own answer, which also gives the project `why` needs: every read of `$.state`
 * in one dispatch reads one moment, so the ledger read here is as it stood before `held` was folded
 * in, which is exactly the names already known.
 */
async function nameSeeded($: Engine, held: `mcp__${string}__held`, text: string): Promise<void> {
  const why = `${held.slice(0, -'held'.length)}why` as `mcp__${string}__why`
  if (!(await $.tool.list()).some(t => t.name === why)) return
  const listed = field(parse(text), 'leases')
  if (!Array.isArray(listed)) return
  const known = (await read($, leases))?.items ?? []
  for (const l of listed) {
    const workItemId = str(l, 'workItemId')
    const projectId = str(l, 'projectId')
    if (workItemId === null || projectId === null || field(l, 'thisSession') === false) continue
    if (known.some(k => k.workItemId === workItemId && k.readableId !== null)) continue
    const input = { projectId, workItemId }
    if ((await $.tool.check({ tool: why, input })).decision !== 'allow') continue
    await $.tool.call({ tool: why, ...input })
  }
}

/** The tracker's `held`, by the name the engine lists it under. */
function isHeld(name: string): name is `mcp__${string}__held` {
  return TRACKER_TOOL.exec(name)?.[1] === 'held'
}

/** What the session holds now, and whether there is a tracker at all, for the compaction keeper. */
export async function heldNow($: Engine): Promise<{ items: SkeinLease[]; hasTracker: boolean; hasClaimed: boolean }> {
  const kept = await read($, leases)
  const watch = await lastRenewal($)

  return {
    items: kept?.items ?? [],
    hasTracker: kept?.hasTracker === true || watch !== null,
    hasClaimed: watch !== null || (kept?.items.length ?? 0) > 0,
  }
}

/** One tracker tool's successful answer, folded into the list. */
async function heard($: Engine, tool: string, input: Record<string, unknown>, text: string): Promise<void> {
  const answer = parse(text)
  await update($, leases, prev => {
    const now: SkeinLeases = prev ?? { items: [], turns: 0, hasTracker: true }
    let items = now.items.slice()
    const id = typeof input.workItemId === 'string' ? input.workItemId : null
    const agentId = typeof input.agentId === 'string' ? input.agentId : null

    if (tool === 'claim') {
      const lease = field(answer, 'lease')
      const briefing = field(answer, 'briefing')
      const claimed = str(lease, 'workItemId')
      if (claimed !== null) {
        // Claimed again, it is still the one item: the reminder it already had is not said twice.
        const before = items.find(l => l.workItemId === claimed)
        items = items.filter(l => l.workItemId !== claimed)
        items.push({
          workItemId: claimed,
          readableId: str(briefing, 'readableId'),
          title: str(briefing, 'title'),
          agentId,
          ...timing(lease),
          touchedTurn: now.turns,
          remindedIdle: before?.remindedIdle ?? false,
          needsHuman: labelled(briefing) ?? before?.needsHuman ?? false,
          remindedExpiryAt: null,
        })
      }
    } else if ((tool === 'complete' || tool === 'release') && id !== null) {
      items = items.filter(l => l.workItemId !== id)
    } else if (tool === 'why') {
      // The tracker's own word for an item: its readable id and title, where this session holds it.
      const item = field(answer, 'item')
      const about = str(item, 'workItemId')
      items = items.map(l =>
        l.workItemId === about
          ? {
              ...l,
              readableId: str(item, 'readableId') ?? l.readableId,
              title: str(item, 'title') ?? l.title,
              needsHuman: labelled(item) ?? l.needsHuman,
            }
          : l,
      )
    } else if (tool === 'held') {
      const listed = field(answer, 'leases')
      if (Array.isArray(listed)) {
        items = listed
          .filter(l => str(l, 'workItemId') !== null && field(l, 'thisSession') !== false)
          .map(l => {
            const workItemId = str(l, 'workItemId') as string
            const known = items.find(k => k.workItemId === workItemId)
            return {
              workItemId,
              readableId: known?.readableId ?? null,
              title: known?.title ?? null,
              agentId: known?.agentId ?? null,
              ...timing(l),
              touchedTurn: known?.touchedTurn ?? now.turns,
              remindedIdle: known?.remindedIdle ?? false,
              needsHuman: labelled(l) ?? known?.needsHuman ?? false,
              remindedExpiryAt: null,
            }
          })
      }
    }

    // Any other tracker call that names a held item is work on it: a comment, a capture from it.
    const named = JSON.stringify(input)
    items = items.map(l =>
      tool !== 'held' && named.includes(l.workItemId) ? { ...l, touchedTurn: now.turns } : l,
    )

    return { ...now, items, hasTracker: true }
  })
}

/** At the end of a main-conversation turn: count it, and say what has gone quiet or is running out. */
async function remind($: Engine): Promise<void> {
  const nowMs = await $.clock.now()
  const renewed = await lastRenewal($)
  const said: string[] = []
  const shown: string[] = []
  const after = await update($, leases, prev => {
    // `update` runs this again when another write landed first, so it starts from nothing each time.
    said.length = 0
    shown.length = 0
    if (prev === null) return prev
    const turns = prev.turns + 1
    const items = prev.items.map(l => {
      let next = l
      const quiet = turns - l.touchedTurn
      if (quiet >= IDLE_TURNS && !l.needsHuman) {
        shown.push(`${name(l)} untouched for ${quiet} turns`)
        if (!l.remindedIdle) {
          said.push(idleWords(l, quiet))
          next = { ...next, remindedIdle: true }
        }
      }
      const ends = expiry(l, renewed)
      if (ends !== null && ends - nowMs <= EXPIRY_WARN_MS) {
        shown.push(`${name(l)}'s claim ${runsOut(ends - nowMs)}`)
        if (l.remindedExpiryAt !== ends) {
          said.push(expiryWords(l, ends - nowMs, renewed ?? l.expiresAt))
          next = { ...next, remindedExpiryAt: ends }
        }
      }
      return next
    })

    return { ...prev, turns, items }
  })
  if (after === null) return

  $.ui.status(shown.length > 0 ? `skein: ${shown.join(' · ')}` : undefined)
  if (said.length > 0) {
    await $.session.append({
      message: { type: 'user', content: [{ type: 'text', text: said.join('\n') }] },
    })
  }
}

/** When the lease runs out, as best this session can tell: the tracker's word, moved on by each renewal since. */
function expiry(l: SkeinLease, renewed: number | null): number | null {
  if (l.expiresAt === null) return null
  if (renewed === null || l.renewsForMs === null) return l.expiresAt

  return Math.max(l.expiresAt, renewed + l.renewsForMs)
}

/** When the sync plugin last renewed this session's claims: its credential file's time, never its contents. */
async function lastRenewal($: Engine): Promise<number | null> {
  const dir = (await $.env.get('SYNC_STATE_DIR')) || `${(await $.env.get('HOME')) ?? ''}/.claude/sync`
  try {
    const session = await $.session.id()
    if (session === '') return null
    const stat = await $.fs.stat(`${dir}/${session}.watch`)

    return stat.kind === 'file' ? stat.mtimeMs : null
  } catch {
    return null
  }
}

export function name(l: SkeinLease): string {
  return l.readableId ?? l.title ?? l.workItemId.slice(0, 8)
}

function idleWords(l: SkeinLease, quiet: number): string {
  return (
    `skein: you still hold ${name(l)} in the tracker, and no tracker call has named it for ${quiet} turns. ` +
    'If it is done, complete it with the evidence; if you have set it aside, release it. ' +
    'skein does not release anything for you.'
  )
}

function expiryWords(l: SkeinLease, leftMs: number, since: number | null): string {
  const quiet = since === null ? '' : `, and nothing has renewed it since ${clock(since)}`

  return (
    `skein: your claim on ${name(l)} ${runsOut(leftMs)}${quiet}. ` +
    'Call held to see where you stand, and claim it again if you are still working on it. ' +
    'skein does not release anything for you.'
  )
}

function runsOut(leftMs: number): string {
  const minutes = Math.round(leftMs / 60000)

  return minutes >= 1 ? `runs out in about ${minutes} min` : 'runs out about now'
}

function clock(ms: number): string {
  const d = new Date(ms)

  return `${String(d.getUTCHours()).padStart(2, '0')}:${String(d.getUTCMinutes()).padStart(2, '0')} UTC`
}

function timing(lease: unknown): { expiresAt: number | null; renewsForMs: number | null } {
  const expiresAt = time(str(lease, 'expiresAt'))
  const from = time(str(lease, 'heartbeatAt')) ?? time(str(lease, 'claimedAt'))

  return {
    expiresAt,
    renewsForMs: expiresAt !== null && from !== null && expiresAt > from ? expiresAt - from : null,
  }
}

function time(s: string | null): number | null {
  if (s === null) return null
  const t = Date.parse(s)

  return Number.isNaN(t) ? null : t
}

function parse(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

function field(v: unknown, key: string): unknown {
  return typeof v === 'object' && v !== null && key in v ? (v as Record<string, unknown>)[key] : undefined
}

/**
 * Whether an item the tracker described carries the needs-human label: true or false where its
 * `labels` were said, null where they were not. A label is a name, or an object with one.
 */
function labelled(v: unknown): boolean | null {
  const labels = field(v, 'labels')
  if (!Array.isArray(labels)) return null

  return labels.some(l => (typeof l === 'string' ? l : str(l, 'name')) === NEEDS_HUMAN)
}

function str(v: unknown, key: string): string | null {
  const got = field(v, key)

  return typeof got === 'string' && got !== '' ? got : null
}
