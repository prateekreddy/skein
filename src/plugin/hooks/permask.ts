// A permission prompt can be answered from the cockpit's Inbox as well as in the terminal
// (SKEIN-1592).
//
// The engine draws its permission dialog alone, but it also runs the `PermissionRequest` hooks for
// the same ask, and in an interactive session it does not wait for them before showing the dialog:
// the dialog opens, the hooks run beside it, and whichever answers first is the answer, the other
// being ignored (measured on 2.1.332, SKEIN-1585: docs/architecture.md §11.1). So this hook can carry
// the ask out and wait for the owner's answer without taking the dialog away from a person at the
// terminal.
//
// * **Carried out into the box's own outbox.** The ask is filed as a `permission` envelope,
//   `<fleet root>/.skein/outbox/<box>/<id>.json`, in the outbox the launcher binds read-write into
//   this box alone (outbox.ts, SKEIN-1517), so the directory says which box asked, as it does for a
//   question. skein copies it once and offers the copy. Its id is the call's own `tool_use_id`,
//   from the `tool.check` ask that preceded it, so the call returning settles it. A box with no
//   outbox it can write files nothing, and the dialog is the only place to answer.
// * **Answered from where only the host writes.** skein writes the owner's answer to
//   `$SKEIN_STATE/permission/<id>.json`, under the box's state directory, which is bound read-only
//   into the box (`mailbox::owner_inbox`'s reason): nothing in a box, this one included, can put an
//   answer there. An answer is applied only when it names this ask's own tool, input and suggested
//   rules exactly, so an ask the agent rewrote in its outbox after it was filed, which the owner
//   may have been shown, never answers the call the engine is asking about.
// * **"Always" is the engine's own suggestion.** Allowing for good saves the rules the engine
//   offered with the ask (`permission_suggestions`), and only when the owner was shown those same
//   rules. Nothing from a file becomes a rule.
// * **The terminal stays the person's.** The wait ends the moment the ask is settled in any other
//   way: the call returns (the person answered in the dialog, or another hook did) or the turn ends.
//   A `withdraw` naming it is filed then, so the Inbox stops offering it and the box's inbox reads
//   it `withdrawn`. Never a deletion: skein's copy is the ask, and a file gone from the outbox looks
//   like one lost by accident. One the owner answered here needs no withdrawal: the answer settled
//   it. A session's start withdraws what an earlier session left unsettled, since nothing will
//   answer it.
// * **A subagent's ask is waited on briefly.** The engine awaits the hooks before the dialog for a
//   loop that runs in the background, and the hook cannot tell that loop from one in front of the
//   person, so a subagent's ask is offered for [`SUBAGENT_WAIT_MS`] and then left to the dialog.
// * **One writer per box.** Only the interactive session carries an ask out (attention.ts, "One
//   writer"). A `claude -p` in the box has no dialog, and its asks stay its own.
// * **The agent's own question is dialog.ts's.** The engine counts a mod's allow of an
//   `AskUserQuestion` dialog as no answer, so that dialog is carried out from its `tool.call`
//   instead, through the same outbox, answers and wait, which this file exports for it.
// * **The owner hears of it where they are.** Each ask carried out raises a notification through
//   their own channel (notify.ts).

import { notifyAsk } from './notify'
import { fileEnvelope, ownOutbox, withdrawalOf } from './outbox'
import type {
  ClassicHookInputs,
  EngineInterface,
  On,
  PermissionRequestDecision,
  SessionStartInput,
  ToolCallInput,
  TurnCompleteInput,
} from 'claude-code'

/** How long a subagent's ask is offered before it is left to the dialog alone. */
export const SUBAGENT_WAIT_MS = 60_000

/** One wait for the answer, in seconds: under `$.process.run`'s ten-minute ceiling. */
export const WAIT_SLICE_S = 540

/** What the deny tells the model, so it knows a person said no and where. */
export const DENIED = 'The owner denied this from the skein Inbox.'

/** The tool whose dialog puts the agent's plan to its person (SKEIN-2028). */
export const PLAN_TOOL = 'ExitPlanMode'

/** The longest words sending a plan back that the agent is told, as skein records them. */
export const SAID_MAX = 4000

/** What the agent is told when the owner sends its plan back from the Inbox, with their words. */
export function sentBack(said: string): string {
  const words = said.trim()
  return words === ''
    ? 'The owner sent this plan back from the skein Inbox without approving it. Stay in plan mode and ask what they want changed.'
    : `The owner sent this plan back from the skein Inbox without approving it, and said:\n\n${words}\n\nStay in plan mode and revise the plan.`
}

type PermissionRequest = ClassicHookInputs['PermissionRequest']

/** The tool whose dialog is the agent's own question: dialog.ts carries it out, not this file. */
export const QUESTION_TOOL = 'AskUserQuestion'

/** Where this session files an ask (its outbox) and reads its answer, or null outside a box. */
export type Places = { asks: string; answers: string; session: string; box: string }

/** One ask carried out, as its file says it. */
export type Pending = {
  id: string
  tool: string
  input: unknown
  rules: unknown[]
  agent: string
}

// Set by `onStart` for an interactive session in a box; null everywhere else.
let places: Places | null = null
// The asks `tool.check` put to a person, by call, so the PermissionRequest that follows has its id.
const asked = new Map<string, { tool: string; input: string; agent: string }>()
// The asks carried out and not yet settled, by id.
const open = new Map<string, Pending>()

const BOX_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/** As the session starts: find the outbox and the answers, and settle what an earlier session left. */
export async function onStart($: EngineInterface, e: SessionStartInput): Promise<void> {
  places = null
  asked.clear()
  open.clear()
  if (!e.isInteractive) return
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  if (!BOX_NAME.test(box) || box.includes('..') || state === '') return

  const outbox = await ownOutbox($)
  if (outbox === null) return
  places = { asks: outbox, answers: `${state}/permission`, session: await $.session.id(), box }
  await withdrawLeftovers($, places)
}

// An earlier session's asks died with it: nothing will answer them, and the Inbox must not offer
// them. Each permission envelope in the outbox with neither the owner's answer nor its withdrawal
// is withdrawn now.
async function withdrawLeftovers($: EngineInterface, where: Places): Promise<void> {
  let names: string[]
  try {
    names = (await $.fs.list(where.asks)).filter(f => f.kind === 'file').map(f => f.name)
  } catch {
    return
  }
  const have = new Set(names)
  for (const name of names) {
    if (name.startsWith('.') || !name.endsWith('.json')) continue
    let env: Record<string, unknown>
    try {
      env = JSON.parse(await $.fs.read(`${where.asks}/${name}`)) as Record<string, unknown>
    } catch {
      continue
    }
    const id = typeof env.id === 'string' ? env.id : ''
    if (env.kind !== 'permission' || `${id}.json` !== name || have.has(`${withdrawalOf(id)}.json`)) continue
    try {
      await $.fs.read(`${where.answers}/${id}.json`)
      continue
    } catch {
      // Not answered: withdrawn below.
    }
    await withdraw($, where, id)
  }
}

// File the withdrawal that settles ask `id` in the outbox.
async function withdraw($: EngineInterface, where: Places, id: string): Promise<void> {
  const wid = withdrawalOf(id)
  await fileEnvelope($, where.asks, {
    schema: 1,
    id: wid,
    kind: 'withdraw',
    at: new Date(await $.clock.now()).toISOString(),
    withdraws: id,
  })
}

/** Where this session carries an ask out to, or null: not an interactive session in a box. */
export function placesNow(): Places | null {
  return places
}

/**
 * File `pending` as a `permission` envelope in the outbox and hold it open until it is settled.
 * Whether it was filed: when not, the dialog is the only place to answer it.
 */
export async function carryOut($: EngineInterface, where: Places, pending: Pending, says: string): Promise<boolean> {
  // The session bound now, not the one the start read: a /clear or a resume binds another with no
  // `session.start`, and the cockpit offers only the asks of the session the engine signal names,
  // which follows the one bound (attention.ts `keep`, SKEIN-1951).
  const session = await $.session.id().catch(() => where.session)
  const filed = await fileEnvelope($, where.asks, {
    schema: 1,
    id: pending.id,
    kind: 'permission',
    at: new Date(await $.clock.now()).toISOString(),
    body: { session, tool: pending.tool, input: pending.input, rules: pending.rules, agent: pending.agent },
  })
  if (!filed) return false
  open.set(pending.id, pending)
  await notifyAsk($, where.box, says)

  return true
}

/** A call returned, whoever answered it: its ask, if one was carried out, is settled. */
export async function onToolCall($: EngineInterface, e: ToolCallInput): Promise<void> {
  const id = e.tool_use_id
  if (id === undefined) return
  asked.delete(id)
  if (open.has(id)) await settle($, id)
}

/** A turn ended, the main loop's or a subagent's: every ask of its own still open is over. */
export async function onTurnComplete($: EngineInterface, e: TurnCompleteInput): Promise<void> {
  const agent = e.agentId ?? ''
  for (const [id, ask] of asked) if (ask.agent === agent) asked.delete(id)
  for (const [id, ask] of [...open]) if (ask.agent === agent) await settle($, id)
}

export function register(on: On): void {
  // Which call an ask is about. The PermissionRequest that follows names no call, so the ask is
  // remembered here by its tool and input, as `tool.check` heard them, and found again by them.
  on('tool.check', { approver: 'person' }, async ($, e, next) => {
    const verdict = await next(e)
    if (verdict.decision === 'ask' && e.tool_use_id !== undefined && places !== null && e.tool !== QUESTION_TOOL) {
      asked.set(e.tool_use_id, { tool: e.tool, input: canonical(e.input), agent: e.agentId ?? '' })
    }

    return verdict
  })

}

/**
 * The PermissionRequest hook, called from `register.tsx`: only the module entry hooks an event bare
 * (`runtime::tests::only_the_module_entry_hooks_an_event_bare`).
 */
export async function onPermissionRequest<R extends { decision?: PermissionRequestDecision }>(
  $: EngineInterface,
  e: PermissionRequest,
  next: (e: PermissionRequest) => Promise<R>,
): Promise<R> {
  const beneath = await next(e)
  // The agent's own question is dialog.ts's, carried out from its call.
  if (beneath.decision !== undefined || places === null || e.tool_name === QUESTION_TOOL) return beneath
  const where = places
  const pending: Pending = {
    id: idFor(e),
    tool: e.tool_name,
    input: e.tool_input ?? null,
    rules: e.permission_suggestions ?? [],
    agent: e.agent_id ?? '',
  }
  // Not filed: the dialog is the only place to answer, as it was.
  if (!(await carryOut($, where, pending, pending.tool === PLAN_TOOL ? 'asks you to approve its plan' : `asks to use ${headline(pending)}`))) return beneath
  let answer: unknown = null
  try {
    answer = await awaitAnswer($, where, pending)
    const decision = answer === null ? null : decided(answer, pending, e)

    return decision === null ? beneath : { ...beneath, decision }
  } finally {
    // An ask the owner answered here is settled by that answer, and needs no withdrawal.
    await settle($, pending.id, answer !== null)
  }
}

/**
 * What the owner's answer says to do, or null when it is not an answer to this ask: another id, a
 * tool, input or set of rules other than this ask's, or a word that is none of the three.
 */
export function decided(answer: unknown, pending: Pending, e: PermissionRequest): PermissionRequestDecision | null {
  if (typeof answer !== 'object' || answer === null) return null
  const a = answer as Record<string, unknown>
  if (a.id !== pending.id || a.tool !== pending.tool) return null
  if (canonical(a.input ?? null) !== canonical(pending.input)) return null
  if (canonical(a.rules ?? []) !== canonical(pending.rules)) return null
  switch (a.decision) {
    case 'allow':
      return { behavior: 'allow' }
    case 'always': {
      // A plan is approved once: a rule would approve the plans to come, unseen.
      if (pending.tool === PLAN_TOOL) return null
      const rules = e.permission_suggestions ?? []
      return rules.length === 0 ? null : { behavior: 'allow', updatedPermissions: rules }
    }
    case 'deny': {
      if (pending.tool !== PLAN_TOOL) return a.said === undefined || a.said === '' ? { behavior: 'deny', message: DENIED } : null
      const said = a.said ?? ''
      if (typeof said !== 'string' || said.length > SAID_MAX) return null

      return { behavior: 'deny', message: sentBack(said) }
    }
    default:
      return null
  }
}

/** JSON with every object's keys sorted, so two writers' spellings of one value compare equal. */
export function canonical(value: unknown): string {
  return JSON.stringify(sorted(value))
}

function sorted(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sorted)
  if (typeof value !== 'object' || value === null) return value
  const out: Record<string, unknown> = {}
  for (const key of Object.keys(value).sort()) out[key] = sorted((value as Record<string, unknown>)[key])

  return out
}

// The ask's id: the call's own, when `tool.check` asked about this tool and input, else one made
// here. Either is a file name the cockpit accepts.
function idFor(e: PermissionRequest): string {
  const input = canonical(e.tool_input ?? null)
  for (const [id, ask] of asked) {
    if (ask.tool === e.tool_name && ask.input === input && !open.has(id) && /^[A-Za-z0-9_-]{1,64}$/.test(id)) {
      return id
    }
  }
  let made = 'p-'
  for (let i = 0; i < 12; i++) made += Math.floor(Math.random() * 16).toString(16)

  return made
}

// What a permission ask is about, in a line: the tool and its command or path.
function headline(p: Pending): string {
  const input = (typeof p.input === 'object' && p.input !== null ? p.input : {}) as Record<string, unknown>
  const what = ['command', 'file_path', 'url', 'path', 'pattern'].map(k => input[k]).find(v => typeof v === 'string')

  return typeof what === 'string' ? `${p.tool}: ${what.split('\n')[0]}` : p.tool
}

/**
 * Waits for the owner's answer to `pending`, and returns what the answer file holds, or null once
 * the ask is settled some other way or, for a subagent's, its time is up. Settled is its file gone
 * or its withdrawal filed. The wait is a child process, which costs the hook none of its own
 * budget; it looks once a second.
 */
export async function awaitAnswer($: EngineInterface, where: Places, pending: Pending): Promise<unknown> {
  const answer = `${where.answers}/${pending.id}.json`
  const file = `${where.asks}/${pending.id}.json`
  const withdrawn = `${where.asks}/${withdrawalOf(pending.id)}.json`
  const slice = pending.agent === '' ? WAIT_SLICE_S : Math.ceil(SUBAGENT_WAIT_MS / 1000)
  const script = [
    'i=0',
    'while [ "$i" -lt "$3" ]; do',
    '  [ -f "$1" ] && exit 0',
    '  [ -f "$2" ] || exit 3',
    '  [ -n "$4" ] && [ -e "$4" ] && exit 3',
    '  sleep 1; i=$((i + 1))',
    'done',
    'exit 2',
  ].join('\n')
  for (;;) {
    if (!open.has(pending.id)) return null
    let code: number
    try {
      const ran = await $.process.run(['bash', '-c', script, 'skein-permask', answer, file, String(slice), withdrawn], {
        timeoutMs: (slice + 30) * 1000,
      })
      code = ran.exitCode
    } catch {
      return null
    }
    if (code === 0) {
      try {
        return JSON.parse(await $.fs.read(answer)) as unknown
      } catch {
        return null
      }
    }
    // 3: the file is gone, so the ask was settled; 2: this slice is over. A subagent's ask is
    // offered for one slice only.
    if (code !== 2 || pending.agent !== '') return null
  }
}

/**
 * The ask is over: forget it and file its withdrawal, so the Inbox stops offering it and its wait
 * ends. One the owner answered here is settled already.
 */
export async function settle($: EngineInterface, id: string, answered = false): Promise<void> {
  const where = places
  if (!open.delete(id) || where === null) return
  if (!answered) await withdraw($, where, id)
}
