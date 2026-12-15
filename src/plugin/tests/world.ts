// The world beneath the plugin, for the tests of the features that read the box: its files, its
// processes, its subagents and its screen. Each test builds one, says what is in it, and reads back
// what the plugin did to it. Nothing sits beneath the plugin under test, so each `on` here stands
// for the engine.

import { mock } from 'claude-code/testing'
import type { AgentInfo, On } from 'claude-code'

export const HOME = '/home/agent'
export const SESSION = 'sess-1'
export const RULES = `${HOME}/.local/state/skein/standing-rules.md`
/** The box's own rules log, and the owner's, which the host writes under `$SKEIN_STATE` (SKEIN-1614). */
export const OWN_RULES = `${HOME}/.local/state/skein/rules.jsonl`
export const STATE = '/var/skein/boxes/web-main'
export const OWNER_RULES = `${STATE}/rules.jsonl`
export const WATCH = `${HOME}/.claude/sync/${SESSION}.watch`
/** A box skein launched, and the outbox its rule asks are filed in (SKEIN-1664, SKEIN-1517). */
export const IN_BOX = { SKEIN_BOX: 'web-main', SKEIN_STATE: STATE, SKEIN_FLEET_ROOT: '/fleet' }
export const OUTBOX = '/fleet/.skein/outbox/web-main'
/** The old drop-box a box started before it had an outbox files its rule asks in. */
export const RULE_ASKS = '/fleet/.skein/asks/requests/web-main/rule'

/**
 * One of the session's agents, as `$.agent.list()` gives it. Claude Code 2.1.332 added fields to
 * `AgentInfo` that the pinned floor's declarations do not have (`kind`, `taskStatus`, `label`,
 * `startTime`, `cwd`, `tokenCount`, `tokenSamples`, `hasRow`), so one fixture is written for both:
 * every field the newer build requires is here, and the cast is what lets the older build's
 * declarations take a literal that says more than they know (SKEIN-1681).
 */
export function agent(id: string, description: string, status: AgentInfo['status'], name?: string): AgentInfo {
  return {
    id,
    description,
    type: 'general-purpose',
    status,
    ...(name === undefined ? {} : { name }),
    kind: 'local_agent',
    taskStatus: status === 'completed' ? 'completed' : 'running',
    label: description,
    startTime: Date.parse('2026-10-30T12:00:00Z'),
    cwd: '/boxes/web-main/tree',
    tokenCount: 0,
    tokenSamples: [],
    hasRow: true,
  } as AgentInfo
}

export type World = {
  /** Files by absolute path, or by a path's end for the plugin's own (its root is the kit's). */
  files: Map<string, string>
  /** Modification times by absolute path, for a stat. */
  stats: Map<string, number>
  /** What `skein-mcp requests` prints. */
  requests: string
  agents: AgentInfo[]
  /** Every `$.ui.status` text, in order. */
  status: (string | undefined)[]
  /** Every `$.ui.invalidate` event, in order. */
  invalidated: string[]
  /** Every tool the plugin's calls reached, and every one the model made. */
  tools: string[]
  /** The argv of every process run. */
  ran: string[][]
  /** Every command and tool the plugin registered. */
  registered: string[]
  /** Every prompt the plugin submitted. */
  prompts: string[]
  /** Whether the box has an outbox it can write ([`OUTBOX`]); false for one started before it had one. */
  outbox: boolean
}

export function world(on: On, env: Record<string, string> = {}): World {
  const w: World = {
    files: new Map(),
    stats: new Map(),
    requests: JSON.stringify({ result: { box: 'web-main', requests: [] }, said: '' }),
    agents: [],
    status: [],
    invalidated: [],
    tools: [],
    ran: [],
    registered: [],
    prompts: [],
    outbox: true,
  }
  const find = (path: string): string | undefined => {
    if (w.files.has(path)) return w.files.get(path)
    for (const [k, v] of w.files) if (!k.startsWith('/') && path.endsWith(`/${k}`)) return v

    return undefined
  }

  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('command.register', (_, e) => {
    w.registered.push(`/${e.name}`)

    return { value: { command: e.name } }
  })
  on('tool.register', (_, e) => {
    w.registered.push(`mcp__skein__${e.name}`)

    return { value: { tool: `mcp__skein__${e.name}` } }
  })
  on('session.id', () => ({ value: SESSION }))
  on('fs.read', (_, e) => {
    const got = find(e.path)
    if (got === undefined) throw new Error(`ENOENT: ${e.path}`)

    return { value: got }
  })
  on('fs.write', (_, e) => {
    w.files.set(e.path, e.text)

    return { value: undefined }
  })
  on('fs.stat', (_, e) => {
    const at = w.stats.get(e.path)
    if (at === undefined) throw new Error(`ENOENT: ${e.path}`)

    return { value: { kind: 'file', size: 84, mtimeMs: at, isLink: false } }
  })
  on('process.run', (_, e) => {
    w.ran.push([...e.argv])
    // The keeper's drop-box for its rule asks: made, and emptied first when the script says so.
    if (e.argv[3] === 'skein-keeper') {
      const dir = e.argv[4] ?? ''
      if (String(e.argv[2]).startsWith('rm ')) for (const k of [...w.files.keys()]) if (k.startsWith(`${dir}/`)) w.files.delete(k)

      return { value: { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    }
    // wake.ts's `markDelivered`: names appended to the turn-boundary hooks' record, one a line.
    if (e.argv[0] === 'sh' && e.argv[3] === 'skein-wake') {
      const seen = e.argv[4] ?? ''
      w.files.set(seen, (w.files.get(seen) ?? '') + e.argv.slice(5).map(n => `${n}\n`).join(''))

      return { value: { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    }
    // outbox.ts: whether the outbox can be written, and an envelope renamed into place.
    if (e.argv[3] === 'skein-outbox') {
      const [from, to] = [e.argv[4] ?? '', e.argv[5] ?? '']
      let ok = w.outbox && from === OUTBOX
      if (String(e.argv[2]).startsWith('mv ')) {
        const text = w.files.get(from)
        ok = text !== undefined
        if (text !== undefined) {
          w.files.delete(from)
          w.files.set(to, text)
        }
      }

      return { value: { exitCode: ok ? 0 : 1, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
    }
    const asked = e.argv.at(-1) === 'requests'

    return {
      value: {
        exitCode: asked ? 0 : 2,
        stdout: asked ? w.requests : '',
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })
  on('agent.list', () => ({ value: w.agents }))
  on('prompt.submit', (_, e) => {
    w.prompts.push(e.text)

    return { text: e.text }
  })
  on('ui.status', (_, e) => {
    w.status.push(e.text)

    return { value: undefined }
  })
  on('ui.invalidate', (_, e) => {
    w.invalidated.push(e.event)

    return { value: undefined }
  })
  mock.env(on, { HOME, ...env })

  return w
}

export async function start($: { session: { start: (e: { cwd: string; surface: 'terminal'; isInteractive: boolean }) => Promise<unknown> } }): Promise<void> {
  await $.session.start({ cwd: '/work', surface: 'terminal', isInteractive: true })
}

/** A lease as the tracker's `claim` answers it. */
export function claimed(workItemId: string, readableId: string, title: string, at: number, ttlMs = 600000): string {
  return JSON.stringify({
    lease: {
      workItemId,
      epoch: 1,
      state: 'held',
      claimedAt: new Date(at).toISOString(),
      heartbeatAt: new Date(at).toISOString(),
      expiresAt: new Date(at + ttlMs).toISOString(),
    },
    briefing: { workItemId, readableId, title },
  })
}

/** A main-conversation turn's end. */
export const ENDED = { answer: 'done', durationMs: 10, isAborted: false, turnId: 't', reason: 'answer' } as const
