// The moment a box needs its person, told by the box's own engine (SKEIN-1360).
//
// The cockpit has read this from outside: hook edges that nothing clears when a prompt is answered,
// and a screen observer that once read a spinner frozen on one frame as a box at work (SKEIN-321).
// From inside the engine the same moments are events: a tool call asked of a person, a question
// opened, a turn ended and why, a rate-limit window crossing a mark. This feature writes each one
// to one file, `mod.json` in the box's own reports (`<fleet root>/.skein/reports/<box>/`, which
// only this box can write, SKEIN-1896), beside the files the command hooks write.
//
// The file is recorded state with one writer, never authoritative (docs/architecture.md §2.1): the
// cockpit prefers it while it is fresh and falls back to its own reading otherwise. Fresh is the
// `seen` heartbeat, rewritten every HEARTBEAT_MS while the session lives, so a session that died
// stops being believed within the cockpit's window instead of saying "working" for ever: the
// heartbeat is what makes this a level signal rather than one more edge.
//
// Beside the state, every write carries the facts an unattended restart of the box is decided on
// (`turn`, SKEIN-1654): whether the main loop's turn is over, how many questions are open to the
// person, and how many agents are still running, asked of the engine at that write and so at every
// heartbeat. The state alone cannot say the last: a background subagent runs on after the main
// loop's turn ends, and the state then reads `waiting`. `watchers` is what else the engine held in
// the background when the main loop last stopped, which does not hold a restart back and which the
// resumed agent is told of. `mail` is what the wake holds for a used-up limit (`onHeldMail`).
//
// One writer: the box's interactive session alone. A `claude -p` run inside the box loads the same
// plugin, and turn state keyed by box but written by every session is the bug that once wrote
// seventeen spurious `ended`s in 114 seconds (docs/decisions/a-signal-says-where-it-came-from.md), so a session that is not interactive writes
// nothing. Where the file goes and under which box's name is decided by `probe/box-self.sh`, the
// one answer every script skein ships into a box uses (SKEIN-1174), never worked out again here.

import { atom, read, update } from 'claude-code'
import type {
  ClassicHookInputs,
  EngineInterface,
  On,
  Origin,
  SessionEndInput,
  SessionMeasureInput,
  SessionStartInput,
  Timer,
  ToolCallInput,
  TurnCompleteInput,
  TurnStartInput,
} from 'claude-code'

import type { SkeinAttention, SkeinAttentionHeart, SkeinAttentionLimit, SkeinAttentionState, SkeinHeldMail, SkeinWatcher } from '../types'
import { pluginVersion } from './identity'

/** How often the file is rewritten while nothing happens. The cockpit trusts it for three of these. */
export const HEARTBEAT_MS = 30_000

/** The rate-limit marks, in percent used. Crossing one upward is written; falling back is not. */
export const LIMIT_MARKS = [75, 90, 100] as const

/** The file's shape tag. The cockpit reads only shapes it knows (`signals::ENGINE_SHAPE`). */
export const SIGNAL_SHAPE = 'attention-1'

/** The states in which the main loop's turn is over and the person is not being asked anything. */
export const TURN_OVER: readonly SkeinAttentionState[] = ['waiting', 'interrupted', 'refused', 'error']

/** The most watchers written, and the most of each one's words: the file is read every tick. */
export const WATCHERS_CAP = 20
export const WATCHER_WORDS_CAP = 200

const attention = atom({ plugin: 'skein', key: 'attention' } as const, null, {
  shape: 'attention-3',
})

// Prints the box's name and its own reports directory, one per line, through box-self.sh's
// functions, or prints nothing and fails where either is unknown, or where the session's checkout
// has no store: a test suite run inside a box is not the box. `$1` the helper, `$2` the session's
// directory.
const WHERE = [
  '. "$1" 2>/dev/null || exit 1',
  'root="$(git -C "$2" rev-parse --show-toplevel 2>/dev/null || printf %s "$2")"',
  'skein_box_store "$root" >/dev/null || exit 1',
  'name="$(skein_box_name)" || exit 1',
  'reports="$(skein_box_reports)" || exit 1',
  'printf "%s\\n%s\\n" "$name" "$reports"',
].join('\n')

// The heartbeat of this environment. A hot reload drops the old environment's timers with it, and
// a second `session.start` in one environment cancels the first before starting its own.
//
// It is not started by `session.start` alone (SKEIN-1677). What the session holds outlives this
// environment (the atom is the engine's, these variables are the module's), so a session can hold a
// state, write every change of it, and have no timer: after a reload whose start did not reach
// `arm`, after an end the process outlived, or when the engine ended the interval (`$.clock.every`
// ends at a refused period). One live box read `not-reporting` through every turn that way. So
// every event of the session calls `keep`, which starts the heartbeat again when there is none or
// when it has not ticked for `SILENT_MS`.
let heartbeat: Timer | null = null
/** When the heartbeat last ticked, or was started: milliseconds, the engine's clock. */
let tickedAt = 0
/** Which heartbeat the file is beating on, written into it: see `write`. */
let heart: SkeinAttentionHeart | null = null

/** A heartbeat quiet for this long is taken for gone: two periods, inside the cockpit's three. */
export const SILENT_MS = 2 * HEARTBEAT_MS

type Change = (was: SkeinAttention) => SkeinAttention | null

// **One at a time: every change of what the session holds, and every write of the file**
// (SKEIN-2070). Each reads what is held, waits on the engine, and stores or writes what it made of
// it, and the engine raises events while another is still being handled. Side by side, the slower
// put back the state the faster had moved on from: a heartbeat wrote `waiting` over the `working`
// of a turn that had just begun, and a usage measure stored it again, which with the turn's facts
// beside it is what lets skein restart a box unattended. In turn, each starts from what the one
// before it left. Nothing in here may call anything else that takes a turn: it would wait on itself.
let last: Promise<void> = Promise.resolve()

function inTurn(work: () => Promise<void>): Promise<void> {
  const done = last.then(work)
  last = done.catch(() => undefined)

  return done
}

// Its parts of the events several features watch, which `register.tsx` hooks once and calls before
// or after `next`, in the order written there.

/** As the session starts: find the box, say it is at the prompt, and start the heartbeat. */
export async function onStart($: EngineInterface, e: SessionStartInput): Promise<void> {
  // Interactive sessions only: see "One writer" above.
  if (!e.isInteractive) return
  heartbeat?.cancel()
  heartbeat = null

  let where: string[] = []
  try {
    const dir = (await $.env.get('CLAUDE_PROJECT_DIR')) || e.cwd
    const ran = await $.process.run(
      ['bash', '-c', WHERE, 'skein-attention', `${$.plugin.root}/probe/box-self.sh`, dir],
      { timeoutMs: 10_000 },
    )
    if (ran.exitCode === 0) where = ran.stdout.split('\n').filter(line => line !== '')
  } catch {
    // No bash, no helper, or it hung: not a box skein can file a signal for.
  }
  // Not a box skein can file a signal for, or the helper failed this once: what the session held
  // from before a reload is still written at each change, so it still has to beat.
  if (where.length !== 2) return keep($, 'session.start')
  const [box, reports] = where as [string, string]

  const version = await pluginVersion(() =>
    $.fs.read(`${$.plugin.root}/.claude-plugin/plugin.json`),
  )
  const now = await stamp($)
  const started: SkeinAttention = {
    file: `${reports}/mod.json`,
    box,
    version,
    session: await $.session.id(),
    // At the prompt: the session has started and no turn of it has (SKEIN-1580). `turn.start`
    // moves it on the moment one does, so a session started with a prompt reads working at once.
    state: 'waiting',
    at: now,
    detail: '',
    stop: '',
    prompt: '',
    asking: '',
    asked: null,
    limit: null,
    marks: {},
    watchers: [],
    workflows: 0,
    mail: null,
  }
  await inTurn(async () => {
    await update($, attention, () => started)
    arm($, 'session.start', '', Date.parse(now))
    await write($, started, now)
  })
}

// Starts this environment's heartbeat, in place of any it had. `by` is the event that did, and
// `why` is empty for a session's start, or what `keep` found.
function arm($: EngineInterface, by: string, why: SkeinAttentionHeart['why'], now: number): void {
  heartbeat?.cancel()
  tickedAt = now
  heart = { since: new Date(now).toISOString(), by, why, arms: (heart?.arms ?? 0) + 1 }
  heartbeat = $.clock.every(HEARTBEAT_MS, () => {
    void beat($)
  })
}

async function beat($: EngineInterface): Promise<void> {
  tickedAt = await $.clock.now()
  await inTurn(async () => {
    const held = await read($, attention)
    if (held !== null) await write($, held, await stamp($))
  })
}

// The heartbeat, kept: every event of the session ends here. With a state held and no heartbeat in
// this environment, or one that stopped ticking, it starts one and beats at once. A session that
// said it ended does not beat: the next turn of it, if its process went on, says `working` first.
// Nothing is awaited between reading the heartbeat and starting one, so two events at once start
// one between them.
//
// It also moves the file to the session bound now (SKEIN-1951). A /clear or a resume binds another
// session with no `session.start` (the types' `SessionEndInput`), so a file that kept the id the
// start read named the session the swap had ended. Every ask the box files is stamped with the
// session this file names (`live_session` in box-session.sh), and the host marks an answer late
// when the file names another (`transcript::session_ended`), so the file must follow the swap.
// It does at the swap's own `session.end` when the engine has bound the new id by then, and at the
// session's next event otherwise: an ask is filed in a turn, whose start comes first. Not by a
// `session.load` hook: the Claude Code skein pins (`src/claude-code.version`) has no such event.
async function keep($: EngineInterface, by: string): Promise<void> {
  const was = await read($, attention)
  if (was === null || was.state === 'ended') return
  const bound = await $.session.id().catch(() => was.session)
  if (bound !== '' && bound !== was.session) {
    await change($, held => (held.session === bound ? null : { ...held, session: bound }))
  }
  const now = await $.clock.now()
  const why = heartbeat === null ? 'unarmed' : now - tickedAt > SILENT_MS ? 'silent' : ''
  if (why === '') return
  arm($, by, why, now)
  await beat($)
}

/**
 * A turn of the main loop began, and with what: the first line of its prompt is what the cockpit
 * says the box is working on, rather than a terminal title read off the screen (SKEIN-1583). A subagent's turn is not the box's, and neither is its prompt.
 *
 * A turn begun by the notice that something in the background finished, or by a message from a
 * plugin or another agent, is still about what the person asked last, so their words stay
 * (SKEIN-2104, SKEIN-2108). The engine gives such a turn no other mark than its text, which is the
 * notice or the message in Claude Code's words and nothing else.
 */
export async function onTurnStart($: EngineInterface, e: TurnStartInput): Promise<void> {
  if (e.agentId === undefined) {
    const said = OTHERS.some(form => form.test(e.text)) ? {} : { prompt: firstLine(e.text) }
    await change($, was => moved(was, 'working', { detail: '', stop: '', ...said }))
  }
  await keep($, 'turn.start')
}

/**
 * A turn's text when the person did not begin it: that a background task or a subagent finished,
 * another agent's message, of this session or of another, and a plugin's. `prompt.submit` names
 * where a prompt came from, but a plugin does not hear its own, and skein's is the one that wakes a
 * box. A control the person pressed sends its words bare, as theirs.
 */
const OTHERS = [
  /^\s*<(task-notification|agent-message|cross-session-message)(?: [^>]*)?>[\s\S]*<\/\1>\s*$/,
  /^The .+ plugin sent a message:\n[\s\S]*\nThis is how Claude Code surfaces a prompt a plugin submits/,
]

/** The longest first line written, in characters: one line of a board's row, and the file is
 * rewritten on every heartbeat. */
export const PROMPT_LINE_MAX = 120

/** The first line of `text` that says anything, its runs of spaces made one, cut to
 * `PROMPT_LINE_MAX` with an ellipsis. Empty for a prompt of no words. */
export function firstLine(text: string): string {
  const line = text.split('\n').map(part => part.trim()).find(part => part !== '') ?? ''
  const chars = Array.from(line.replace(/\s+/g, ' '))

  return chars.length > PROMPT_LINE_MAX ? `${chars.slice(0, PROMPT_LINE_MAX).join('')}…` : chars.join('')
}

/**
 * A tool call returned, whoever answered it: the permission it was asked about, or the question
 * it put, is settled. Every other call changes nothing, and one this module made itself (the
 * tracker's `held` at a start, SKEIN-1400) settles nothing: no dialog was the box's (SKEIN-1402).
 */
export async function onToolCall($: EngineInterface, e: ToolCallInput, origin?: Origin): Promise<void> {
  if (origin !== undefined && ours($, origin)) return
  await keep($, 'tool.call')
  await change($, was => {
    // An MCP server's form names no call either. It is held by an MCP tool's, so another tool
    // returning beside it says nothing about it.
    const unnamed =
      was.state === 'permission' || (was.state === 'question' && String(e.tool).startsWith('mcp__'))
    const settles = was.asking === e.tool_use_id || (was.asking === '' && unnamed)
    if (was.state !== 'permission' && was.state !== 'question') return null

    return settles ? moved(was, 'working', { detail: '', asking: '' }) : null
  })
  await remember($, was => (was.asked?.id === e.tool_use_id ? { ...was, asked: null } : was))
}

/** A turn of the main loop ended, and why. */
export async function onTurnComplete($: EngineInterface, e: TurnCompleteInput): Promise<void> {
  if (e.agentId !== undefined) return keep($, 'turn.complete')
  const state: SkeinAttentionState =
    e.reason === 'answer'
      ? 'waiting'
      : e.reason === 'aborted'
        ? 'interrupted'
        : e.reason === 'refusal'
          ? 'refused'
          : 'error'
  // Before `keep`, which waits on the engine first: a turn that began meanwhile would be put back.
  await change($, was => moved(was, state, { stop: e.reason, asking: '', detail: '', asked: null }))
  await keep($, 'turn.complete')
}

/**
 * The main loop stopped, and the engine says what it still holds in the background. A subagent is
 * counted live at every write (`running`); a workflow is counted here, since the engine lists
 * none among its agents; everything else is a watcher. Written only when it differs.
 */
export async function onStop($: EngineInterface, e: ClassicHookInputs['Stop']): Promise<void> {
  const tasks = e.background_tasks ?? []
  const watchers: SkeinWatcher[] = tasks
    .filter(t => t.type !== 'subagent' && t.type !== 'workflow')
    .slice(0, WATCHERS_CAP)
    .map(t => ({ kind: words(t.type, 40), what: words(t.command ?? t.description, WATCHER_WORDS_CAP) }))
  const workflows = tasks.filter(t => t.type === 'workflow').length
  await change($, was =>
    was.workflows === workflows && JSON.stringify(was.watchers) === JSON.stringify(watchers)
      ? null
      : { ...was, watchers, workflows },
  )
}

/**
 * What a used-up limit holds from the box, as the wake finds it at each look (wake.ts), or null.
 * Written only when it differs, and never over a turn: a turn's start delivers what waits.
 */
export function onHeldMail($: EngineInterface, mail: SkeinHeldMail | null): Promise<void> {
  return change($, was => {
    const now = TURN_OVER.includes(was.state) ? mail : null

    return JSON.stringify(was.mail ?? null) === JSON.stringify(now) ? null : { ...was, mail: now }
  })
}

/** The session's usage moved: a rate-limit window that crossed a mark is written. */
export async function onMeasure($: EngineInterface, e: SessionMeasureInput): Promise<void> {
  await keep($, 'session.measure')
  if (!e.changed.includes('rateLimits')) return
  await change($, was => {
    const marks = { ...was.marks }
    let crossed: SkeinAttentionLimit | null = null
    for (const window of e.rateLimits) {
      const mark = highestMark(window.percentUsed)
      const had = marks[window.kind] ?? 0
      // A window that fell below its mark has reset: the next crossing is news again.
      if (mark < had) marks[window.kind] = mark
      if (mark > had) {
        marks[window.kind] = mark
        if (crossed === null || mark > crossed.mark) {
          crossed = {
            kind: window.kind,
            mark,
            percentUsed: window.percentUsed,
            resetsAt: window.resetsAt ?? '',
          }
        }
      }
    }
    const same = JSON.stringify(marks) === JSON.stringify(was.marks)
    if (crossed === null && same) return null

    return { ...was, marks, limit: crossed ?? was.limit }
  })
}

/**
 * The session ended. A /clear and a resume end the conversation and not the process: it goes on
 * under another session id with no `session.start` (the types' `SessionEndInput`), so the
 * heartbeat stays and the person is at a prompt, empty or the resumed conversation's.
 */
export async function onEnd($: EngineInterface, e: SessionEndInput): Promise<void> {
  if (e.reason === 'clear' || e.reason === 'resume') {
    await change($, was => moved(was, 'waiting', { detail: e.reason, stop: '', asking: '' }))
    await keep($, 'session.end')
    return
  }
  await change($, was => moved(was, 'ended', { detail: e.reason, stop: '', asking: '' }))
  heartbeat?.cancel()
  heartbeat = null
}

// The hooks that are this feature's alone, each under a matcher of its own.
export function register(on: On): void {
  // The conversation is being compacted: the box is busy and cannot take a prompt until it is done,
  // whether a turn was running (the engine at its threshold) or not (a person's `/compact`). A
  // `precompute` runs ahead of time, in the background, and changes nothing the person sees, and a
  // subagent's own compaction is not the box's. Once it is over, whether it worked or not, the
  // state it interrupted comes back, with the time that state was entered.
  on('session.compact', { trigger: ['manual', 'auto', 'plugin'] }, async ($, e, next) => {
    if (e.agentId !== undefined) return next(e)
    // What the compaction interrupted, and since when, read as it is replaced.
    const before: { state: SkeinAttentionState; at: string }[] = []
    await change($, held => {
      if (held.state === 'compacting') return null
      before.push({ state: held.state, at: held.at })
      return moved(held, 'compacting', {})
    })
    try {
      return await next(e)
    } finally {
      const was = before[0]
      if (was !== undefined) {
        await change($, held =>
          held.state === 'compacting' ? { ...held, state: was.state, at: was.at } : null,
        )
      }
    }
  })

  // A question put to the person opens as its call starts; `onToolCall` sees it answered.
  on('tool.call', { tool: 'AskUserQuestion' }, async ($, e, next) => {
    await change($, was =>
      moved(was, 'question', { detail: '', asking: e.tool_use_id }),
    )

    return next(e)
  })

  // The engine's verdict, read and handed up unchanged: this feature never decides a call. An ask
  // here is not yet the person's: auto mode's classifier, or a settings hook, may settle it before
  // any dialog opens, and writing it would flash "needs you" on a box nobody had to touch. So the
  // ask is only remembered, to name the call when the dialog is seen to open below.
  // A query (`$.tool.check`, the tracker's own at a start among them) has no call behind it and
  // opens no dialog, so its ask is not remembered (SKEIN-1402).
  on('tool.check', { approver: 'person' }, async ($, e, next) => {
    const verdict = await next(e)
    const isCall = e.tool_use_id !== undefined
    if (verdict.decision === 'ask' && e.tool !== 'AskUserQuestion' && isCall) {
      await remember($, was => ({
        ...was,
        asked: { id: e.tool_use_id ?? '', tool: e.tool },
      }))
    }

    return verdict
  })

  // The permission dialog opened in front of the person. The engine draws that dialog alone, with
  // no `ui.render` site (the types' RenderComponent), so this is the event that says it is shown:
  // the same notification `box-status.sh notify-blocked` is wired to. It names no call, so the ask
  // remembered above names it; `onToolCall` sees that call return. With nothing remembered, the
  // next call to return settles it.
  on('classic.Notification', { notification_type: 'permission_prompt' }, async ($, e, next) => {
    await change($, was =>
      moved(was, 'permission', {
        detail: was.asked?.tool ?? '',
        asking: was.asked?.id ?? '',
        asked: null,
      }),
    )

    return next(e)
  })

  // An MCP server's form, shown in front of the person in the middle of a tool call (SKEIN-2070),
  // which `box-status.sh notify-blocked` is wired to too. It is a question put to them, and like
  // the permission dialog the notification names no call. It is settled by the notification that it
  // was answered, or by the MCP call that held it returning (`onToolCall`).
  on('classic.Notification', { notification_type: 'elicitation_dialog' }, async ($, e, next) => {
    await change($, was => moved(was, 'question', { detail: '', asking: '' }))

    return next(e)
  })
  on(
    'classic.Notification',
    { notification_type: ['elicitation_response', 'elicitation_complete'] },
    async ($, e, next) => {
      await change($, was =>
        was.state === 'question' && was.asking === '' ? moved(was, 'working', {}) : null,
      )

      return next(e)
    },
  )
}

/** The highest mark `percent` has reached, or 0 for none. */
export function highestMark(percent: number): number {
  let reached = 0
  for (const mark of LIMIT_MARKS) if (percent >= mark) reached = mark

  return reached
}

function moved(
  was: SkeinAttention,
  state: SkeinAttentionState,
  fields: Partial<Pick<SkeinAttention, 'detail' | 'stop' | 'prompt' | 'asking' | 'asked'>>,
): SkeinAttention {
  return { ...was, ...fields, state, at: '', mail: TURN_OVER.includes(state) ? (was.mail ?? null) : null }
}

// Applies `fn` to what this session holds and writes the file when it changed anything. Nothing
// is held outside a box, or before `session.start` found one, and then nothing is written.
function change($: EngineInterface, fn: Change): Promise<void> {
  return inTurn(async () => {
    const held = await read($, attention)
    if (held === null) return
    const next = fn(held)
    if (next === null) return
    const now = await stamp($)
    const stamped: SkeinAttention = { ...next, at: next.at === '' ? now : next.at }
    await update($, attention, () => stamped)
    await write($, stamped, now)
  })
}

// Keeps what `fn` gives without writing the file: for what the session knows and the cockpit
// need not, yet.
function remember($: EngineInterface, fn: (was: SkeinAttention) => SkeinAttention): Promise<void> {
  return inTurn(async () => {
    const held = await read($, attention)
    if (held !== null) await update($, attention, () => fn(held))
  })
}

async function stamp($: EngineInterface): Promise<string> {
  return new Date(await $.clock.now()).toISOString()
}

// The file as the cockpit reads it (`signals::engine_signal`). A write that fails is dropped: the
// cockpit falls back to its own reading for a box whose file is missing or old, which is the point.
// Called in turn only (`inTurn`), with what was held as the turn began.
async function write($: EngineInterface, held: SkeinAttention, seen: string): Promise<void> {
  const body = {
    box: held.box,
    from: 'mod',
    shape: SIGNAL_SHAPE,
    version: held.version,
    session: held.session,
    state: held.state,
    at: held.at,
    seen,
    detail: held.detail,
    stop: held.stop,
    // Left out, not written empty, for what a session held from before this field: the host reads
    // its absence as a mod that does not report the prompt, and shows no task line from it.
    prompt: held.prompt,
    limit: held.limit,
    turn: {
      complete: TURN_OVER.includes(held.state),
      asks: held.state === 'permission' || held.state === 'question' ? 1 : 0,
      subagents: await running($, held.workflows),
    },
    watchers: held.watchers,
    mail: held.mail ?? null,
    // Which heartbeat this is, for whoever finds the file stale: when it was started, by which
    // event, and why if not by the session's start (`unarmed`: this environment had none;
    // `silent`: it had one that stopped). `arms` counts them in this environment. Nothing reads it.
    heart,
  }
  try {
    await $.fs.write(held.file, `${JSON.stringify(body)}\n`)
  } catch {
    // Read-only, gone, or full: see above.
  }
}

// The agents of this session whose loop has not ended and is not resting, with the workflows in
// flight at the last stop; null where the engine cannot say, which the cockpit reads as not knowing.
async function running($: EngineInterface, workflows: number): Promise<number | null> {
  try {
    const agents = await $.agent.list()

    return agents.filter(a => a.status === 'pending' || a.status === 'running' || a.status === 'waiting').length + workflows
  } catch {
    return null
  }
}

// One line of at most `cap` characters, with nothing in it a terminal or a prompt would act on.
function words(text: string, cap: number): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/[\x00-\x1f\x7f]+/g, ' ').trim().slice(0, cap)
}

/** Raised by this module itself, through its own `$`. */
function ours($: EngineInterface, origin: Origin): boolean {
  return origin.plugin === $.plugin.name
}
