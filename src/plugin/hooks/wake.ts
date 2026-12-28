// An idle agent is woken with the owner's answer to its question (SKEIN-1467), with mail another
// box sent it (SKEIN-1468), when CI finishes on a commit it pushed (ci.ts), and when the usage limit
// its last turn stopped on resets (limit.ts), each told in the prompt as what woke it (SKEIN-1368).
// A window near its limit holds the wakes nothing is waiting on, and a spent one every wake but the
// owner's own words once its reading is old (limit.ts, "Pacing"). What a
// subagent (a lane) reports needs nothing here: the engine delivers it and wakes the session with
// it, as the Stop hook's `background_tasks` says ("paused waiting for background work to wake it").
//
// The owner answers a `skein_ask_person` question in the cockpit, and skein puts one answer in the
// box's owner inbox (`mailbox::send_question_answer`). It is read by its fields (`answers`: the
// question's id, `answered` with the owner's words or `dismissed`, the question as quoted, and
// whether it came late), never by its sentence (SKEIN-1517). Every answer the agent is told quotes
// what it asked, and says when the turn or the session that asked had ended before it came
// (SKEIN-1566), so a restarted session is never handed a bare "1". Another box's
// mail goes into the shared mailbox. The
// turn-boundary hooks deliver both (`mailbox.sh inbox` on UserPromptSubmit, `mailbox.sh stop-check`
// on Stop), so a busy agent reads them at its next prompt or before it stops. An idle one reads them
// only once the owner types something, and whoever wrote is waiting on the agent. So, while the
// session is idle, this feature submits them as a prompt of its own, framed as the plugin's, which
// starts a turn.
//
// * **Only the owner inbox is told as the owner's.** It is `$SKEIN_STATE/inbox/`, which the
//   launcher binds read-only into the box (`src/box-session.sh`, "Where the host writes what only
//   the host may write"), so a file found there was put there by skein on the owner's behalf, and
//   nothing in a box, this one or another, can have written it. Of its lines, these wake: the
//   owner's answer to a question or to a disk ask (SKEIN-1914: an agent short of disk may be
//   waiting on it as on a question), and the outcome of a package or write request, which an agent
//   may wait on just the same (SKEIN-1918): `installed`, `not-installed` or `denied` for a package,
//   `granted` or `denied` for a write; a refusal of what the agent filed in its outbox, a question,
//   a disk ask, a write request, an envelope skein could not read or a withdrawal that came too
//   late (state
//   `refused`, with skein's reason, SKEIN-1907), since the agent may be waiting on a request that
//   will never be answered; the note
//   that a request's file was written again and the rewrite changes nothing (`asks::rewrite_note`,
//   kind `rewritten`), since the agent may be waiting on words the owner will never see; and the
//   note skein leaves a box it restarted onto a new version while it was idle, naming what the box
//   ran in the background (`fleet::versions::restarted_note`, kind `restarted`, SKEIN-1654): only
//   the agent can start those again, and nobody is about to type; and the owner's own words, typed
//   on the box's item in the Inbox (`mailbox::OWNER_WORDS_KIND`, SKEIN-2085). A package's `granted`, which its
//   install's own answer follows, a write's `revoked`, any other note, a refused permission prompt
//   or rule ask, which nothing waits on (design §2.7 of docs/designs/one-outbox.md), or an answer
//   that tells the agent only what it knows (`received`, `withdrawn`, `superseded`) asks nothing of
//   an idle agent that cannot wait for the next prompt.
// * **A restart to come wakes too** (SKEIN-1428): skein gives notice to a box with work running, and
//   work an idle session left in the background is lost with it. `signals/notice.json` is skein's
//   and read-only here, as the inbox is (`restartNotice`).
// * **Mail from the shared mailbox wakes too, but always as another box's unverified words.** Every
//   box writes that directory, so a message there may say anything and its sender's name is only
//   its own claim. Waking on it is no new exposure: Claude's own peer channel already lets any box
//   start a turn in this one (src/box-session.sh, the peer network). So it is told as `mail from
//   <box> (its own words, unverified)`, its lines quoted so none of them reads as one of the
//   plugin's, and never as the owner's.
// * **Only when idle.** A main-loop turn that started and has not completed is busy; then nothing is
//   done, and the turn-boundary hooks deliver as before. A turn's end is not looked at at once, but
//   at the next tick: `mailbox.sh stop-check` runs as the turn stops and may deliver first.
// * **Exactly once, whichever path is first.** The turn-boundary hooks remember what they delivered
//   from the owner's inbox in `$HOME/.skein-mail-seen`, one file name a line (the inbox itself
//   cannot be written from in here). This feature reads that record and skips what is in it, and
//   appends to it **before** it submits, the same way `mailbox.sh` does, so the hook that runs as
//   the woken turn starts finds it delivered. From just before it is
//   marked until a prompt carrying it is accepted it is also kept in `$.store` and retried, because
//   the engine can refuse a submit (SKEIN-1551) and the session can end in between (SKEIN-2074). An answer whose
//   mark cannot be appended is left to the
//   turn-boundary path, which delivers it once. What it wakes for is also kept in `$.store`, so a
//   reload, a resumed session or a lost `$HOME` record never wakes for it twice. Shared mail is
//   taken by `mailbox.sh wake`, which prints it and then marks `seenBy`, all under the mailbox lock
//   that `inbox` and `stop-check` take mail under, so whichever runs first has it and the others find
//   it seen, and a session that ends before the script has printed it leaves it unread (SKEIN-2092); that mark lives in the message itself, so a reload finds it too.
// * **What a used-up limit holds is said** (SKEIN-2191). After each look, `tellHeld` counts what the
//   limit is holding, takes and marks none of it, and gives the count to the attention signal, for the
//   cockpit to show: whose each message is and until when, never its words. CI is not in it: while
//   held it is not asked about, so whether a result waits is not known.
// * **One writer per box.** Only the box's interactive session wakes, as only it writes the
//   attention signal (attention.ts, "One writer"): a `claude -p` inside the box loads this plugin
//   too and must not start turns of its own. One poller per session, on the clock, and one look at
//   a time.
//
// A reload drops the old environment's timer, so the poller is started again as any main-loop turn
// starts or ends, as well as at the session's start.

import type { EngineInterface, SessionStartInput, Timer, TurnCompleteInput, TurnStartInput } from 'claude-code'

import { finished as ciFinished, onStart as ciStart, onTurnComplete as ciTurnComplete, onTurnStart as ciTurnStart } from './ci'
import {
  PACE_PERCENT,
  freshUntil,
  fullest,
  isFresh,
  onTurnComplete as limitTurnComplete,
  onTurnStart as limitTurnStart,
  reset as limitReset,
  spentUntil,
} from './limit'
import { onHeldMail } from './attention'

type Engine = EngineInterface

/** How often the owner's inbox and the shared mailbox are read while the session is idle. */
export const POLL_MS = 15_000

/** `$.store` key: the inbox files this feature woke the session for, by name. */
export const WOKEN_KEY = 'wake.woken'

/**
 * `$.store` key: lines taken, and marked delivered or about to be, that no accepted prompt has carried yet.
 * The engine can refuse a submit, as it does after the person stops a turn, and by then the
 * turn-boundary hooks will find these marked and say nothing, so this is the only copy (SKEIN-1551).
 */
export const UNTOLD_KEY = 'wake.untold'

/** The turn-boundary hooks' record of what they delivered from the owner's inbox, in `$HOME`. */
const SEEN_FILE = '.skein-mail-seen'

/** The woken-for names kept: far more than one box is ever asked. */
const KEEP = 200

/**
 * An answer's fields, as `mailbox::Answers` has them (SKEIN-1517). Only these are read: the body is
 * the same answer as a sentence for a person, and rewording it must change nothing here.
 */
export type Answers = {
  request: string
  queue: string
  state: string
  said?: string
  question?: string
  late?: boolean
  /** Why skein refused it, for a `refused` answer. */
  why?: string
}

/** The kind of the note a restarted box is left, as `fleet::versions::RESTARTED_KIND` has it. */
export const RESTARTED_KIND = 'restarted'

/** The kind of the note that a request's file was written again to no effect, as
 * `asks::REWRITTEN_KIND` has it (SKEIN-1907). */
export const REWRITTEN_KIND = 'rewritten'

/** The kind of a message the owner typed to this box in the Inbox, as `mailbox::OWNER_WORDS_KIND`
 * has it (SKEIN-2085). */
export const OWNER_WORDS_KIND = 'message'

/** The most boxes named in what is said to wait; the rest are counted. */
export const HELD_BOXES = 10

/** The most of one message's body `mailbox.sh wake` gives; it says when it cut one. */
export const MAIL_CAP = 2048

let poller: Timer | null = null
let isBusy = false
let isLooking = false
let isTelling = false
// Set at the session's start; a reload keeps the session it was, and `-p` never reloads.
let isWatched = false

// ------------------------------------------------------------------------------------------------
// The parts register.tsx calls
// ------------------------------------------------------------------------------------------------

export async function onStart($: Engine, e: SessionStartInput): Promise<void> {
  stop()
  isBusy = false
  isWatched = e.isInteractive
  await ciStart($, e.cwd)
  start($)
}

export async function onTurnStart($: Engine, e: TurnStartInput): Promise<void> {
  if (e.agentId !== undefined) return
  isBusy = true
  await ciTurnStart($)
  await limitTurnStart($)
  start($)
}

export async function onTurnComplete($: Engine, e: TurnCompleteInput): Promise<void> {
  await limitTurnComplete($)
  if (e.agentId !== undefined) return
  isBusy = false
  await ciTurnComplete($)
  start($)
}

// ------------------------------------------------------------------------------------------------
// The poll
// ------------------------------------------------------------------------------------------------

function start($: Engine): void {
  if (!isWatched || poller !== null) return
  poller = $.clock.every(POLL_MS, () => {
    void tick($)
      .catch(() => {})
      .then(() => tellHeld($))
      .catch(() => {})
  })
}

function stop(): void {
  poller?.cancel()
  poller = null
}

/** One look: while idle, wake for every answer and every message no path has delivered. */
export async function tick($: Engine): Promise<void> {
  if (!isWatched || isBusy || isLooking) return
  isLooking = true
  try {
    // A window at its limit holds every wake, and takes nothing: a woken turn would end on it at
    // once. Once that reading is old it no longer holds the owner's own words, and still holds the
    // rest. One near its limit holds CI's (limit.ts, "Pacing").
    const full = await fullest($)
    const isSpent = full >= 100
    if (isSpent && (await isFresh($))) return
    // What reset the limit is said first, as what the turn is for; the owner's answers last, after
    // the boxes' mail and CI, as `mailbox.sh inbox` tells them: last is where the eye ends.
    const before = await strings($, UNTOLD_KEY)
    const fresh: Record<'reset' | 'mail' | 'ci' | 'owner' | 'restart', string[]> = { reset: [], mail: [], ci: [], owner: [], restart: [] }
    const all = () => [...before, ...fresh.reset, ...fresh.mail, ...fresh.ci, ...fresh.owner, ...fresh.restart]
    // Kept until a prompt carrying them is accepted: they are marked delivered, so a refused or
    // failed submit would otherwise deliver them by neither path. The next idle tick tries again.
    // Each source's lines are kept as they are taken, since a later source can take a minute and the
    // session can end meanwhile. The owner's and the restart's are kept before they are marked: one
    // kept by a look that ended there is found again by the next, and not added twice.
    const keep = async (from: keyof typeof fresh, lines: string[]): Promise<void> => {
      if (lines.length === 0 && fresh[from].length === 0) return
      fresh[from] = lines
      await $.store.set(UNTOLD_KEY, all())
    }
    const unkept = (lines: string[]) => lines.filter(l => !before.includes(l))
    if (!isSpent) await keep('reset', await limitReset($))
    if (full < PACE_PERCENT) await keep('ci', await ciFinished($))
    await ownerAnswers($, isSpent, lines => keep('owner', unkept(lines)))
    if (!isSpent) {
      await restartNotice($, lines => keep('restart', unkept(lines)))
      await keep('mail', await mail($))
    }
    const said = all()
    if (said.length === 0) return
    // Submitted even if a turn began since the look above: a plugin's prompt waits for the session
    // to be idle, and it is marked delivered now, so returning here would deliver it by neither path.
    const entered = await $.prompt.submit({ text: said.join('\n') })
    if (!('drop' in entered)) await $.store.set(UNTOLD_KEY, [])
  } finally {
    isLooking = false
  }
}

/**
 * Tells the attention signal what a used-up limit holds from this idle box, or that it holds nothing.
 * Apart from the look, which never waits for it, and it takes nothing: when a message is delivered does
 * not depend on this. The owner's own are held only while the reading is fresh, so they are counted
 * only then, with when that ends if it is before the reset.
 */
async function tellHeld($: Engine): Promise<void> {
  if (isBusy || isTelling) return
  isTelling = true
  try {
    const until = await spentUntil($)
    if (until === null) return await onHeldMail($, null)
    const isHeld = await isFresh($)
    const own = await undelivered($)
    const yours = isHeld ? own.filter(m => m.isTheirs).length : 0
    const skein = own.filter(m => !m.isTheirs).length
    const by = new Map<string, number>()
    for (const name of await senders($)) by.set(name, (by.get(name) ?? 0) + 1)
    const boxes = [...by].map(([name, n]) => ({ name, n }))
    const others = boxes.splice(HELD_BOXES).reduce((sum, b) => sum + b.n, 0)
    const isTriedFirst = yours > 0 && (until === '' || freshUntil() < Date.parse(until))
    const tried = isTriedFirst ? new Date(freshUntil()).toISOString() : ''
    const isAny = yours + skein + boxes.length > 0
    await onHeldMail($, isAny ? { until, tried, yours, skein, boxes, others } : null)
  } finally {
    isTelling = false
  }
}

/** Who sent each unread message in the shared mailbox, as each names itself; none is marked. */
async function senders($: Engine): Promise<string[]> {
  const ran = await $.process.run(['bash', `${$.plugin.root}/probe/mailbox.sh`, 'senders'], { timeoutMs: 10_000 })

  return ran.exitCode === 0 ? ran.stdout.split('\n').filter(l => l !== '') : []
}

/**
 * The notice of a restart to come, or that one was called off (`signals/notice.json`,
 * `state::notice::Told`), recorded as told: an idle session is given one only while something runs in
 * its background. Its record is the command hooks' own (`bin/skein-resources`), so each of them and
 * this say it once between them; none if it cannot be recorded. `keep` as [`ownerAnswers`] has it.
 */
async function restartNotice($: Engine, keep: (lines: string[]) => Promise<void>): Promise<void> {
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  const home = (await $.env.get('HOME')) ?? ''
  const session = (await $.session.id()).replace(/[^\p{L}\p{N}_-]/gu, '')
  if (state === '' || home === '' || session === '') return
  let n: Record<string, unknown>
  try {
    n = JSON.parse(await $.fs.read(`${state}/signals/notice.json`)) as Record<string, unknown>
  } catch {
    return
  }
  if (n === null || typeof n.id !== 'string' || typeof n.text !== 'string' || n.going === true) return
  const dir = `${(await $.env.get('XDG_STATE_HOME')) || `${home}/.local/state`}/skein/shown`
  const told = await lines($, `${dir}/${session}`)
  if (told.includes(n.id) || (typeof n.calls_off === 'string' && !told.includes(n.calls_off))) return
  const secs = typeof n.due === 'string' ? (Date.parse(n.due) - (await $.clock.now())) / 1000 : 0
  await keep([n.text.replace('{left}', timeLeft(secs))])
  if (!(await markDelivered($, `${dir}/${session}`, [n.id]))) await keep([])
}

/** Seconds in words, as `bin/skein-resources` says them. */
export function timeLeft(secs: number): string {
  if (secs < 5) return 'a few seconds'
  if (secs < 90) return `${Math.floor(secs)} seconds`

  return `${Math.round(secs / 60)} minutes`
}

/** An owner inbox line that wakes: its file's name, what the agent is told, and whether the owner
 * answered or wrote it, and not skein. */
type Waiting = { name: string; line: string; isTheirs: boolean }

/** The inbox lines that wake (the head of this file) neither path has delivered; it marks none. */
async function undelivered($: Engine): Promise<Waiting[]> {
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  const home = (await $.env.get('HOME')) ?? ''
  if (state === '' || box === '' || home === '') return []

  const inbox = `${state}/inbox`
  let names: string[]
  try {
    names = (await $.fs.list(inbox)).filter(f => f.kind === 'file' && f.name.endsWith('.json')).map(f => f.name)
  } catch {
    return []
  }
  names.sort()
  const seen = new Set(await lines($, `${home}/${SEEN_FILE}`))
  const woken = new Set(await strings($, WOKEN_KEY))

  const found: Waiting[] = []
  for (const name of names) {
    if (seen.has(name) || woken.has(name)) continue
    const told = await answer($, `${inbox}/${name}`, box)
    if (told !== null) found.push({ name, ...told })
  }

  return found
}

/**
 * The lines of [`undelivered`], given to `keep` and then marked delivered; given up again (`keep`
 * with none) if they cannot be marked. Kept first, so that an ending between the two tells them twice
 * and never loses them. With `onlyTheirs`, only what the owner answered or wrote: skein's own
 * refusals and notes stay where they are.
 */
async function ownerAnswers($: Engine, onlyTheirs: boolean, keep: (lines: string[]) => Promise<void>): Promise<void> {
  const found = (await undelivered($)).filter(m => m.isTheirs || !onlyTheirs)
  if (found.length === 0) return

  // Marked delivered before the prompt is submitted: the woken turn's own UserPromptSubmit runs
  // `mailbox.sh inbox`, which must find it delivered. A mark that cannot be made wakes nothing.
  const ids = found.map(f => f.name)
  await keep(found.map(f => f.line))
  const seenFile = `${(await $.env.get('HOME')) ?? ''}/${SEEN_FILE}`
  if (!(await markDelivered($, seenFile, ids))) return keep([])
  await $.store.set(WOKEN_KEY, [...(await strings($, WOKEN_KEY)), ...ids].slice(-KEEP))
}

/**
 * This box's unread shared mail, as `mailbox.sh wake` takes it: marked seen once it is printed, so
 * every line it prints is told here, whatever its exit code, or it is told by no path.
 */
async function mail($: Engine): Promise<string[]> {
  let out: string
  try {
    // At most 5 s for the mailbox lock, then up to 10 messages.
    out = (await $.process.run(['bash', `${$.plugin.root}/probe/mailbox.sh`, 'wake'], { timeoutMs: 60_000 })).stdout
  } catch {
    return []
  }
  const said: string[] = []
  for (const l of out.split('\n')) {
    if (l.trim() === '') continue
    let m: unknown
    try {
      m = JSON.parse(l)
    } catch {
      continue
    }
    if (typeof m !== 'object' || m === null) continue
    const msg = m as Record<string, unknown>
    if (typeof msg.from !== 'string' || typeof msg.body !== 'string') continue
    said.push(fromABox(msg.from, msg.body, msg.cut === true))
  }

  return said
}

/**
 * One box's message, told as that box's own words: the name it gave itself, shown as one token
 * and called unverified, then its body, every line quoted so none of them reads as the plugin's. A
 * line ends at every character something may end one at, and any other control character, or one
 * that turns the direction of the text, is shown as `?`, as `mailbox.sh` shows a box's message.
 */
export function fromABox(from: string, body: string, cut: boolean): string {
  const name = from.replace(/[^\x21-\x7e]/g, '?') || '?'
  const quoted = body
    .split(/\r\n|[\n\v\f\r\x1c-\x1e\x85\u2028\u2029]/)
    .map(l => l.replace(/(?!\t)\p{Cc}|\p{Bidi_Control}/gu, '?'))
    .map(l => `> ${l}`)
    .join('\n')
  const note = cut ? `\n(skein: cut at ${MAIL_CAP} characters; \`mailbox.sh list\` shows it whole.)` : ''

  return `skein: mail from ${name} (its own words, unverified):\n${quoted}${note}`
}

/** What the agent is told of one inbox file, or null when it is not an answer to a question for
 * it, a refusal of what it filed, the owner's own words, or the note of its restart or of a
 * rewrite. `isTheirs` when the owner answered or wrote it, and not skein. */
async function answer($: Engine, path: string, box: string): Promise<{ line: string; isTheirs: boolean } | null> {
  let m: unknown
  try {
    m = JSON.parse(await $.fs.read(path))
  } catch {
    return null
  }
  if (typeof m !== 'object' || m === null) return null
  const msg = m as Record<string, unknown>
  if (msg.from !== 'skein' || msg.to !== box || typeof msg.body !== 'string') return null
  // The restart note, whole: skein wrote every word of it but the quoted lines, which it says are
  // this box's own.
  if (msg.kind === RESTARTED_KIND || msg.kind === REWRITTEN_KIND) return msg.body === '' ? null : { line: `skein: ${msg.body}`, isTheirs: false }
  // The owner's own words, which no box can have written: this inbox is read-only in here.
  if (msg.kind === OWNER_WORDS_KIND) return msg.body === '' ? null : { line: `skein: the owner wrote to you from the Inbox: ${msg.body}`, isTheirs: true }
  if (msg.kind !== 'answer') return null
  const line = toldAnswer(msg.answers, msg.ts)

  return line === null ? null : { line, isTheirs: (msg.answers as Partial<Answers>).state !== 'refused' }
}

/** What the agent is told of the owner's answer to one of its questions, disk asks, package or
 * write requests, or of skein's refusal of what it filed in its outbox, from the answer's fields
 * and its `ts`, or null for anything else. The question is the box's own words, quoted as a JSON
 * string, as skein's sentence quotes it. */
export function toldAnswer(fields: unknown, ts?: unknown): string | null {
  if (typeof fields !== 'object' || fields === null) return null
  const a = fields as Partial<Answers>
  if (typeof a.request !== 'string' || a.request === '') return null
  if (a.state === 'refused') return toldRefusal(a)
  const told = QUEUES.get(a.queue ?? '')?.told?.(a, ts) ?? null

  return told === null || a.late !== true || a.state === 'dismissed' ? told : `${told}${LATE}`
}

/** What the agent is told of each queue's answers, one entry each: `what` it filed, for a refusal,
 * and `told`, an outcome, for a queue that has one. The box's own table, since the plugin runs in
 * the box and skein's records of the kinds (`request::KINDS`) are the server's. An
 * answer in any other queue (a permission prompt's, a rule's, a restart's) wakes nobody. */
const QUEUES = new Map<string, { what: (id: string, a: Partial<Answers>) => string; told?: (a: Partial<Answers>, ts: unknown) => string | null }>([
  ['question', { what: (id, a) => `your question ${id}${quoted(a.question)}`, told: toldQuestion }],
  ['disk', { what: id => `your disk ask ${id}`, told: (a, ts) => toldDisk(a.request ?? '', a.state, ts, quoted(a.question)) }],
  ['package', { what: id => `your package request ${id}`, told: a => toldPackage(a.request ?? '', a.state, a.why, quoted(a.question)) }],
  ['write', { what: id => `your write request ${id}`, told: a => toldWrite(a.request ?? '', a.state, a.why, quoted(a.question)) }],
  ['envelope', { what: id => `your request ${id}` }],
  ['withdraw', { what: id => `your withdrawal ${id}` }],
])

/** What a late answer adds (SKEIN-1566): the turn or the session that asked had ended when it
 * came, so the agent reading it may not be the one that asked, or may have gone on without it. */
export const LATE = ' It came after the turn or session that asked it had ended: check it still applies before acting on it.'

/** What the request asked, as skein's answer quotes it, as a JSON string after a comma; nothing
 * when the answer quotes nothing (one written before answers quoted their ask). */
function quoted(q: unknown): string {
  return typeof q === 'string' ? `, ${JSON.stringify(q)}` : ''
}

/** What the agent is told of the owner's answer to one of its questions, or of its dismissal. */
function toldQuestion(a: Partial<Answers>): string | null {
  const asked = `your question ${a.request}${quoted(a.question)}`
  if (a.state === 'dismissed') return `skein: the owner dismissed ${asked}${typeof a.question === 'string' ? ',' : ''} without an answer.`
  if (a.state !== 'answered' || typeof a.said !== 'string') return null
  return `skein: the owner answered ${asked}: "${a.said}".`
}

/** What the agent is told of the owner's answer to its disk ask (`diskask::decide`), or null for
 * any other state. It says what the press did when it was made, never what the allowance is now
 * (SKEIN-1917): approve raises the allowance to the size asked before the answer is written, and
 * refuses a size that would not raise it, but the answer may be read long after, by a session that
 * was not running when it came, and the allowance may have changed since. The answer carries no
 * size, so the time of the press, its `ts` (`diskask::decide` and `diskask::recorded_answers` both
 * stamp it with the decision's own time), is what anchors it. */
function toldDisk(id: string, state: string | undefined, ts: unknown, asked: string): string | null {
  const stamp = typeof ts === 'string' && STAMP.test(ts) ? ` at ${ts}` : ''
  const at = asked === '' ? stamp : `${asked},${stamp}`
  if (state === 'approved') return `skein: the owner approved your disk ask ${id}${at}, which raised this box's disk allowance to the size you asked for.`
  if (state === 'denied') return `skein: the owner denied your disk ask ${id}${at}, which left this box's disk allowance as it was.`

  return null
}

/** An answer's `ts`, as `mailbox::stamp_of` writes it. */
const STAMP = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/

/** What the agent is told of the outcome of its package request (`substrate::decide` and
 * `substrate::install`), or null for `granted` (SKEIN-1918): a grant is followed by the install's
 * own answer, `installed` or `not-installed`, which is what the agent can act on, so a grant is
 * mail and wakes nothing. `why` is one line (`mailbox::send_answer`): the owner's reason for a
 * denial, the install's last line for a failure. */
function toldPackage(id: string, state: string | undefined, why: string | undefined, asked: string): string | null {
  const reason = typeof why === 'string' && why.trim() !== '' ? `: ${why.trim().replace(/\.$/, '')}.` : '.'
  if (state === 'installed') return `skein: skein installed what your package request ${id} asked for${asked === '' ? '' : `:${asked.slice(1)}`}.`
  if (state === 'not-installed') return `skein: the owner approved your package request ${id}${asked}, but it did not install${reason}`
  if (state === 'denied') return `skein: the owner denied your package request ${id}${asked}${reason}`

  return null
}

/** What the agent is told of the owner's answer to its write request (`gitgate::decide`), or null
 * for `revoked`, which ends a grant and is not waited on (SKEIN-1918). `why` on a grant is what it
 * is for where that is not what was asked: reading only, or pushing too. */
function toldWrite(id: string, state: string | undefined, why: string | undefined, asked: string): string | null {
  const given = typeof why === 'string' && why.trim() !== '' ? `: ${why.trim()}` : ''
  if (state === 'granted') return `skein: the owner granted your write request ${id}${asked}${given}.`
  if (state === 'denied') return `skein: the owner denied your write request ${id}${asked}.`

  return null
}

/** What the agent is told of skein's refusal of a question, a disk ask, a package or write
 * request, an envelope or a withdrawal it filed: what it was, skein's reason, and, for a request,
 * that the owner never saw it. A refused restart or measure ask is null: the agent waits on
 * neither (one-outbox.md §2.7). */
function toldRefusal(a: Partial<Answers>): string | null {
  const id = a.request ?? ''
  const what = QUEUES.get(a.queue ?? '')?.what(id, a)
  if (what === undefined) return null
  const why = typeof a.why === 'string' && a.why.trim() !== '' ? `: ${a.why.trim().replace(/\.$/, '')}.` : '.'
  const unseen = a.queue === 'withdraw' ? '' : ' The owner never saw it.'

  return `skein: skein refused ${what}${why}${unseen}`
}

/** The lines of a file; none when it cannot be read. */
async function lines($: Engine, path: string): Promise<string[]> {
  try {
    return (await $.fs.read(path)).split('\n').map(l => l.trim()).filter(l => l !== '')
  } catch {
    return []
  }
}

/**
 * Appends each name to the turn-boundary hooks' record, as `mailbox.sh` itself does (`>>`, never
 * a rewrite, so a line it appends meanwhile is not lost). False when the append failed. The
 * compaction keeper marks a refused rule ask it tells through here too (keeper.ts).
 */
export async function markDelivered($: Engine, seenFile: string, ids: string[]): Promise<boolean> {
  try {
    const ran = await $.process.run(['sh', '-c', 'f="$1"; shift; mkdir -p "$(dirname "$f")"; printf "%s\\n" "$@" >> "$f"', 'skein-wake', seenFile, ...ids], {
      timeoutMs: 5_000,
    })

    return ran.exitCode === 0
  } catch {
    return false
  }
}

async function strings($: Engine, key: string): Promise<string[]> {
  const v = await $.store.get(key)

  return Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []
}
