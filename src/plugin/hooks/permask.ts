// A permission prompt can be answered from the cockpit's Inbox as well as in the terminal
// (SKEIN-1592).
//
// The engine draws its permission dialog alone, but it also runs the `PermissionRequest` hooks for
// the same ask, and in an interactive session it does not wait for them before showing the dialog:
// the dialog opens, the hooks run beside it, and whichever answers first is the answer, the other
// being ignored (measured on 2.1.332, SKEIN-1585: docs/inventory.md §9.1). So this hook can carry
// the ask out and wait for the owner's answer without taking the dialog away from a person at the
// terminal.
//
// * **Carried out into the box's own drop-box.** The ask is written to
//   `<fleet root>/.skein/asks/requests/<box>/permission/<id>.json`, inside the asks queue's
//   directory, which the launcher binds read-write into this box alone (`src/box-session.sh`, "Every
//   box's drop-boxes"), so the directory says which box asked, as it does for a question. Its id is
//   the call's own `tool_use_id`, from the `tool.check` ask that preceded it, so the call returning
//   settles it.
// * **Answered from where only the host writes.** skein writes the owner's answer to
//   `$SKEIN_STATE/permission/<id>.json`, under the box's state directory, which is bound read-only
//   into the box (`mailbox::owner_inbox`'s reason): nothing in a box, this one included, can put an
//   answer there. An answer is applied only when it names this ask's own tool, input and suggested
//   rules exactly, so an ask the agent rewrote in the drop-box after it was filed, which the owner
//   may have been shown, never answers the call the engine is asking about.
// * **"Always" is the engine's own suggestion.** Allowing for good saves the rules the engine
//   offered with the ask (`permission_suggestions`), and only when the owner was shown those same
//   rules. Nothing from a file becomes a rule.
// * **The terminal stays the person's.** The wait ends the moment the ask is settled in any other
//   way: the call returns (the person answered in the dialog, or another hook did) or the turn ends.
//   Its file is removed then, so the Inbox stops offering it.
// * **A subagent's ask is waited on briefly.** The engine awaits the hooks before the dialog for a
//   loop that runs in the background, and the hook cannot tell that loop from one in front of the
//   person, so a subagent's ask is offered for [`SUBAGENT_WAIT_MS`] and then left to the dialog.
// * **One writer per box.** Only the interactive session carries an ask out (attention.ts, "One
//   writer"). A `claude -p` in the box has no dialog, and its asks stay its own.

import type {
  ClassicHookInputs,
  EngineInterface,
  On,
  PermissionRequestDecision,
  SessionStartInput,
  ToolCallInput,
  TurnCompleteInput,
} from 'claude-code'

/** The pending file's shape tag. The cockpit reads only shapes it knows (`permask::SHAPE`). */
export const SHAPE = 'permask-1'

/** How long a subagent's ask is offered before it is left to the dialog alone. */
export const SUBAGENT_WAIT_MS = 60_000

/** One wait for the answer, in seconds: under `$.process.run`'s ten-minute ceiling. */
export const WAIT_SLICE_S = 540

/** What the deny tells the model, so it knows a person said no and where. */
export const DENIED = 'The owner denied this from the skein Inbox.'

type PermissionRequest = ClassicHookInputs['PermissionRequest']

/** Where this session files an ask and reads its answer, or null outside a box. */
type Places = { asks: string; answers: string; session: string }

/** One ask carried out, as its file says it. */
type Pending = {
  id: string
  tool: string
  input: unknown
  rules: unknown[]
  agent: string
}

// Set by `onStart` for an interactive session in a box; null everywhere else.
let places: Places | null = null
// The asks `tool.check` put to a person, by call, so the PermissionRequest that follows has its id.
const asked = new Map<string, { tool: string; input: string }>()
// The asks carried out and not yet settled, by id.
const open = new Map<string, Pending>()

const BOX_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/** As the session starts: find the drop-box and the answers, and clear what an earlier session left. */
export async function onStart($: EngineInterface, e: SessionStartInput): Promise<void> {
  places = null
  asked.clear()
  open.clear()
  if (!e.isInteractive) return
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  const fleet = (await $.env.get('SKEIN_FLEET_ROOT')) || '/boxes'
  if (!BOX_NAME.test(box) || box.includes('..') || state === '') return

  const asks = `${fleet}/.skein/asks/requests/${box}/permission`
  // An earlier session's asks died with it: nothing will answer them, and the Inbox must not offer
  // them. The directory is made here, as the one this box writes.
  try {
    const ran = await $.process.run(['bash', '-c', 'rm -rf -- "$1" && mkdir -p -- "$1"', 'skein-permask', asks])
    if (ran.exitCode !== 0) return
  } catch {
    return
  }
  places = { asks, answers: `${state}/permission`, session: await $.session.id() }
}

/** A call returned, whoever answered it: its ask, if one was carried out, is settled. */
export async function onToolCall($: EngineInterface, e: ToolCallInput): Promise<void> {
  const id = e.tool_use_id
  if (id === undefined) return
  asked.delete(id)
  if (open.has(id)) await settle($, id)
}

/** The main loop's turn ended: every ask still open in it is over. */
export async function onTurnComplete($: EngineInterface, e: TurnCompleteInput): Promise<void> {
  if (e.agentId !== undefined) return
  asked.clear()
  for (const id of [...open.keys()]) await settle($, id)
}

export function register(on: On): void {
  // Which call an ask is about. The PermissionRequest that follows names no call, so the ask is
  // remembered here by its tool and input, as `tool.check` heard them, and found again by them.
  on('tool.check', { approver: 'person' }, async ($, e, next) => {
    const verdict = await next(e)
    if (verdict.decision === 'ask' && e.tool_use_id !== undefined && places !== null) {
      asked.set(e.tool_use_id, { tool: e.tool, input: canonical(e.input) })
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
  if (beneath.decision !== undefined || places === null) return beneath
  const where = places
  const pending: Pending = {
    id: idFor(e),
    tool: e.tool_name,
    input: e.tool_input ?? null,
    rules: e.permission_suggestions ?? [],
    agent: e.agent_id ?? '',
  }
  const file = `${where.asks}/${pending.id}.json`
  try {
    await $.fs.write(
      file,
      `${JSON.stringify({
        shape: SHAPE,
        id: pending.id,
        session: where.session,
        tool: pending.tool,
        input: pending.input,
        rules: pending.rules,
        agent: pending.agent,
        asked: new Date(await $.clock.now()).toISOString(),
      })}\n`,
    )
  } catch {
    // Not filed: the dialog is the only place to answer, as it was.
    return beneath
  }
  open.set(pending.id, pending)
  try {
    const answer = await awaitAnswer($, where, pending)
    const decision = answer === null ? null : decided(answer, pending, e)

    return decision === null ? beneath : { ...beneath, decision }
  } finally {
    await settle($, pending.id)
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
      const rules = e.permission_suggestions ?? []
      return rules.length === 0 ? null : { behavior: 'allow', updatedPermissions: rules }
    }
    case 'deny':
      return { behavior: 'deny', message: DENIED }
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

// Waits for the owner's answer to `pending`, and returns what the answer file holds, or null once
// the ask is settled some other way or, for a subagent's, its time is up. The wait is a child
// process, which costs the hook none of its own budget; it looks once a second.
async function awaitAnswer($: EngineInterface, where: Places, pending: Pending): Promise<unknown> {
  const answer = `${where.answers}/${pending.id}.json`
  const file = `${where.asks}/${pending.id}.json`
  const slice = pending.agent === '' ? WAIT_SLICE_S : Math.ceil(SUBAGENT_WAIT_MS / 1000)
  const script = [
    'i=0',
    'while [ "$i" -lt "$3" ]; do',
    '  [ -f "$1" ] && exit 0',
    '  [ -f "$2" ] || exit 3',
    '  sleep 1; i=$((i + 1))',
    'done',
    'exit 2',
  ].join('\n')
  for (;;) {
    if (!open.has(pending.id)) return null
    let code: number
    try {
      const ran = await $.process.run(['bash', '-c', script, 'skein-permask', answer, file, String(slice)], {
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

// The ask is over: forget it and remove its file, so the Inbox stops offering it and its wait ends.
async function settle($: EngineInterface, id: string): Promise<void> {
  const where = places
  if (!open.delete(id) || where === null) return
  try {
    await $.process.run(['rm', '-f', '--', `${where.asks}/${id}.json`])
  } catch {
    // Left behind: the next session's start clears it, and the cockpit shows only the asks of the
    // session that is beating.
  }
}
