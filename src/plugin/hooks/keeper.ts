// What a box must not forget across a compaction (SKEIN-1364): the tracker items it holds, its
// open requests to the owner, the lanes it runs, and the standing rules the owner gave it.
//
// A compaction replaces the conversation with a summary, and a summary keeps what the summarizer
// thought mattered. These four are facts the box can read again, so rather than hope they survive,
// the keeper reads them as the compaction lands and puts them after the summary, in one message.
// A subagent's compaction is told only the items that subagent holds (SKEIN-2074).
//
// Where each comes from:
//   - held items: the tracker tools' own answers, kept by tracker.ts. Where the session claimed
//     something skein did not hear (before this module loaded), the message says to call `held`.
//   - open requests: `skein-mcp requests`, the one implementation `skein_requests` also answers from.
//   - lanes: the session's own running subagents, `$.agent.list()`.
//   - standing rules (SKEIN-1614): two append-only logs, and which one a record is found in is
//     who wrote it. `$SKEIN_STATE/rules.jsonl` is the owner's record, written by the host from the
//     cockpit's Rules tab into a directory bound read-only here, so nothing in this box can write
//     it. `~/.local/state/skein/rules.jsonl` is this box's own, written here, for the
//     `remember_rule` and `change_rule` tools and `/skein-rule`; `~/.local/state` is the box's own
//     and outlives a restart (`src/box-session.sh`). `fold` replays the box's first and the
//     owner's last, as `src/box_rules.rs` does: a rule the owner has touched is the owner's, and
//     the box changes it only by asking (`propose`), which the owner answers in the cockpit. The
//     box takes a waiting ask back with `skein_withdraw`, which skein-mcp records here as `withdraw`
//     (SKEIN-2184) and files in the outbox; the owner's answer, when there is one, stands over it.
//     The owner's record also carries the rules the owner set for the whole repo (scope `repo`)
//     and for every box in every repo (scope `person`, SKEIN-1525): the host copies them in.
//   - each ask is also filed where the host reads it without entering the box (SKEIN-1664): a
//     `rule` envelope, `<fleet root>/.skein/outbox/<box>/<id>.json`, in the outbox the launcher
//     binds read-write into this box alone (outbox.ts, SKEIN-1517), as permask.ts files a permission
//     prompt. The directory says which box asked. skein copies it once; the host answers in the
//     owner's record, as before, and decides from that record whether an ask still waits, so an
//     envelope only says what was asked. The interactive session's start files any of the box's
//     asks its outbox lacks: the waiting ones, and those answered in the last day, which the Inbox
//     lists under "Answered today". One already there is left as it is, since skein reads an
//     envelope once. A box with no outbox it can write files nothing, and its asks wait in its
//     log.
//
// The standing rules are also said as a session starts (SKEIN-1506), in the words the compaction
// uses for them, newest first with the day each was set, through `classic.SessionStart`'s context: a fresh session otherwise worked without
// them until its first compaction. Where they do not all fit, the box's own are left out before any of
// the owner's (SKEIN-2092). Not on a start that IS a compaction (`source` `compact`): the
// compaction's own message has just said them.
//
// A long list also carries one line reminding the agent that it may merge or retract rules
// (SKEIN-1995), at most once a day per box. skein never reviews or consolidates them itself: the
// agent decides, with `change_rule`, and an owner's rule it wants changed becomes an ask.

import type { EngineInterface, On, SessionStartInput } from 'claude-code'

import { fileEnvelope, ownOutbox } from './outbox'
import { heldNow, name } from './tracker'
import { markDelivered } from './wake'

type Engine = EngineInterface

/** The heading the kept message opens with, which also says where it came from. */
export const KEPT_HEADING = 'skein: what this box must not forget, read again as the conversation was compacted.'

/** The heading the rules said at a session's start open with. */
export const START_HEADING = "skein: this box's standing rules, read as the session started."

/** The filed ask's shape tag. The host reads only shapes it knows (`box_rules::ASK_SHAPE`). */
export const RULE_ASK_SHAPE = 'rule-ask-1'

/** How long an answered ask stays filed after its answer, for the Inbox's "Answered today". */
export const ANSWERED_KEPT_MS = 24 * 60 * 60 * 1000

const BOX_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/** The longest rule kept, and the most rules text re-read into a compaction. */
const RULE_MAX = 500
const RULES_MAX = 6000

/**
 * What skein takes of an ask, so the keeper refuses up front what skein would refuse after it was
 * filed (SKEIN-1913): `Filed::usable` in src/box_rules.rs names at most 32 rules, each by an id of
 * letters, digits, `-` and `_` up to 64 long, and holds a text and a reason of at most [`RULE_MAX`]
 * characters each; `boxfile::DROP_BOX_CAP` reads an envelope of at most 64 KB.
 */
const ASK_IDS_MAX = 32
const NAMEABLE = /^[A-Za-z0-9_-]{1,64}$/
const ENVELOPE_MAX = 64 << 10

/** `$.store` key: the rule asks skein refused that a compaction has told the agent of, by id. */
export const REFUSALS_TOLD_KEY = 'keeper.refusalsTold'

/** The told refusals kept: far more than one box ever asks. */
const TOLD_KEEP = 200

/**
 * How many active rules make the list long enough to remind the agent it may tidy them. Twelve
 * rules of the longest kind fill [`RULES_MAX`] (12 x 500 = 6000), the point past which the list
 * said at a start or a compaction is cut; a shorter list is easy to read whole.
 */
export const TIDY_AT = 12

/** The least time between two reminders to tidy the rules. */
export const TIDY_EVERY_MS = 24 * 60 * 60 * 1000

/** `$.store` key: when the agent was last reminded it may tidy the rules, in ms. */
export const TIDY_TOLD_KEY = 'keeper.tidyToldAt'

/** At the session's start, from the one `session.start` hook register.tsx holds (SKEIN-1387). */
export async function onStart($: Engine, e: SessionStartInput): Promise<void> {
  await $.command.register({
    name: 'skein-rule',
    description: 'Record a standing rule for this box, kept across compactions; with nothing after it, list them',
    argumentHint: '[rule]',
  })
  await $.command.register({
    name: 'skein-rule-review',
    description: "Ask this box's agent to look over its standing rules and propose what to retract or merge",
  })
  await $.tool.register({
    name: 'remember_rule',
    description:
      'Record a standing rule the owner gave this box, one that should hold from now on (for example ' +
      '"never push to main"). skein puts every active rule in front of you as each session starts and after each compaction. ' +
      'A rule for this box (the default) is kept at once. One for every box of the repo (scope "repo") or for every box ' +
      'in every repo (scope "everywhere") is asked of the owner, who accepts it in the cockpit; until then it is not in force.',
    inputSchema: {
      type: 'object',
      properties: {
        rule: { type: 'string', description: 'The rule, in one line.' },
        scope: {
          type: 'string',
          enum: ['box', 'repo', 'everywhere'],
          description: 'This box (the default), every box of its repo, or every box in every repo.',
        },
      },
      required: ['rule'],
    },
  })
  await $.tool.register({
    name: 'change_rule',
    description:
      'Edit, retract, merge or widen standing rules, by the ids recall and the compaction list show. A rule ' +
      'this box set changes at once; one the owner set, or a repo-wide one, is asked of the owner instead, ' +
      'who accepts or declines it in the cockpit. A widen (with scope "repo" or "everywhere") asks the owner that ' +
      'more boxes keep a rule; nothing spreads until they accept.',
    inputSchema: {
      type: 'object',
      properties: {
        change: { type: 'string', enum: ['edit', 'retract', 'merge', 'widen'] },
        id: { type: 'string', description: 'The rule, for edit, retract and widen.' },
        scope: { type: 'string', enum: ['repo', 'everywhere'], description: 'For widen: every box of the repo, or every box in every repo.' },
        ids: { type: 'array', items: { type: 'string' }, description: 'The rules merged into one, for merge.' },
        rule: { type: 'string', description: 'The new text, for edit and merge.' },
        reason: { type: 'string', description: 'Why, in one line: the owner reads it when the change is asked of them.' },
      },
      required: ['change'],
    },
  })
  // After the registrations, so a file that cannot be imported costs the import and not the tools.
  await importLegacy($).catch(() => {})
  // One writer per box (attention.ts, "One writer"): only the interactive session files the asks
  // again. Any session files an ask it makes, as it makes it.
  if (e.isInteractive) await fileAsks($).catch(() => {})
}

export function register(on: On): void {
  on('command.run', { command: 'skein-rule' }, async ($, e) => {
    const rule = e.args.trim()
    if (rule === '') {
      const listed = listRules(await current($))
      return { text: listed === '' ? 'no standing rules are recorded for this box.' : `standing rules for this box:\n${listed}` }
    }
    return { text: await orWhyNot(addRule($, rule, 'box')) }
  })

  on('command.run', { command: 'skein-rule-review' }, async $ => {
    const now = await current($)
    if (now.rules.every(r => r.state !== 'active')) return { text: 'no standing rules are recorded for this box, so there is nothing to review.' }
    // Not from this hook: a submit here would wait on the turn the command is holding, and the
    // engine refuses it. A timer runs after the command has answered, as wake.ts's tick does.
    const prompt = reviewPrompt(now)
    $.clock.after(0, () => void $.prompt.submit({ text: prompt }).catch(() => {}))

    return { text: 'asked the agent to review the standing rules: it changes its own and asks you about yours.' }
  })

  on('tool.call', { tool: 'mcp__skein__remember_rule' }, async ($, e) => {
    const rule = typeof e.rule === 'string' ? e.rule : ''

    return { result: await orWhyNot(addRule($, rule, reachOf(e.scope) ?? 'box')) }
  })

  on('tool.call', { tool: 'mcp__skein__change_rule' }, async ($, e) => {
    return { result: await orWhyNot(changeRule($, e as Record<string, unknown>)) }
  })

  // Every start but a compaction's, which the `session.compact` hook below has already told.
  on('classic.SessionStart', { source: ['startup', 'resume', 'clear', 'fork'] }, async ($, e, next) => {
    const done = await next(e)
    const said = await startRules($).catch(() => null)
    if (said === null) return done

    return { ...done, additionalContext: [...(done.additionalContext ?? []), said] }
  })

  // Every compaction but a `precompute`, which installs nothing: its result is kept for the
  // compaction that comes, and this hook runs again there.
  //
  // One kept message after a compaction, never more (SKEIN-1527). The engine's result is its
  // summary and the messages it kept, and a kept message from an earlier compaction can be among
  // them, so appending each time could leave two, then three. One box's transcript carried the
  // block about 2,900 times (the SKEIN-1490 interviews). So any earlier one is dropped: the new one
  // says what stands now, which is all the earlier one said that is still true.
  on('session.compact', { trigger: ['manual', 'auto', 'plugin'] }, async ($, e, next) => {
    const done = await next(e)
    if (done.skip !== undefined) return done
    const carried = done.messages.filter(m => !m.text.startsWith(KEPT_HEADING))
    const kept = await keep($, e.agentId)
    if (kept === null) return carried.length === done.messages.length ? done : { ...done, messages: carried }

    return { ...done, messages: [...carried, { role: 'user', text: kept, toolUses: [] }] }
  })
}

/** The message a compaction of the main conversation, or of the subagent `agentId`, ends with; null when there is nothing to keep. */
export async function keep($: Engine, agentId: string | undefined): Promise<string | null> {
  const parts: string[] = []

  const held = await heldNow($)
  const mine = held.items.filter(l => (agentId === undefined ? true : l.agentId === agentId))
  if (mine.length > 0) {
    const listed = mine.map(l => `- ${name(l)}${l.title !== null && l.readableId !== null ? `: ${l.title}` : ''} (${l.workItemId})`)
    parts.push(
      `Tracker items you hold, neither completed nor released:\n${listed.join('\n')}\n` +
        'Call held first to confirm them before you claim anything new.',
    )
  } else if (agentId === undefined && held.hasClaimed) {
    parts.push('This session has claimed tracker items. Call held first to see what you still hold before you claim anything new.')
  }

  // A subagent was given its work by its prompt, and the summary keeps that: it is told only what it
  // holds itself. The rules and the requests are the main agent's, which its start and its own
  // compactions tell; and what is said once, a refused ask, must not be said to a subagent instead.
  if (agentId !== undefined) return parts.length === 0 ? null : [KEPT_HEADING, ...parts].join('\n\n')

  const asked = await openRequests($)
  if (asked.length > 0) parts.push(`Your requests to the owner, still waiting for an answer:\n${asked.join('\n')}`)

  const lanes = await runningLanes($)
  if (lanes.length > 0) parts.push(`Lanes you started that are still running:\n${lanes.join('\n')}`)

  const now = await current($)
  const rules = rulesPart(now, await tidyLine($, now), await ownerPath($))
  if (rules !== null) parts.push(rules)
  const waiting = now.asks.filter(p => p.state === 'waiting')
  if (waiting.length > 0) parts.push(`Rule changes you asked the owner for, not yet answered:\n${waiting.map(p => `- ${p.id}: ${askLine(p)}`).join('\n')}`)
  const refused = await untoldRefusals($, now)
  if (refused.length > 0) {
    parts.push(
      'Rule changes you asked the owner for that skein refused, so the owner never saw them (said once; ' +
        `change_rule can ask again):\n${refused.map(p => `- ${p.id}: ${askLine(p)}\n  skein's reason: ${p.why ?? 'none given'}`).join('\n')}`,
    )
  }

  return parts.length === 0 ? null : [KEPT_HEADING, ...parts].join('\n\n')
}

/**
 * The refused asks the agent has not been told of yet, marked told as they are returned: a refusal
 * is final, so it is said once, and from then on the ask is in no list.
 *
 * The turn-boundary hooks hand the same refusal over as mail (`mailbox.sh`, design §2.7 of
 * docs/designs/one-outbox.md), and whichever path is first tells it (SKEIN-1914). One the hooks
 * already delivered, its inbox file named in their record `~/.skein-mail-seen`, is told here by
 * nothing; one told here is appended to that record, so the hooks find it delivered. An append
 * that fails leaves the hooks to say it a second time, which beats saying it by neither path.
 */
async function untoldRefusals($: Engine, now: Rules): Promise<Ask[]> {
  const refused = now.asks.filter(p => p.state === 'refused')
  if (refused.length === 0) return []
  try {
    const v = await $.store.get(REFUSALS_TOLD_KEY)
    const told = Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []
    const fresh = refused.filter(p => !told.includes(p.id))
    if (fresh.length === 0) return []
    await $.store.set(REFUSALS_TOLD_KEY, [...told, ...fresh.map(p => p.id)].slice(-TOLD_KEEP))
    const home = (await $.env.get('HOME')) ?? ''
    if (home === '') return fresh
    const seenFile = `${home}/.skein-mail-seen`
    let seen: Set<string>
    try {
      seen = new Set((await $.fs.read(seenFile)).split('\n').map(l => l.trim()))
    } catch {
      seen = new Set()
    }
    const unmailed = fresh.filter(p => !seen.has(refusalFile(p.id)))
    if (unmailed.length > 0) await markDelivered($, seenFile, unmailed.map(p => refusalFile(p.id)))

    return unmailed
  } catch {
    return []
  }
}

/** The inbox file skein answers a refused rule ask in: `mailbox::write_answer` names an answer by
 * its queue, request and state. */
function refusalFile(id: string): string {
  return `answer.rule.${id}.refused.json`
}

/**
 * Each waiting ask skein refused, marked `refused` with skein's reason (SKEIN-1913). skein answers a
 * rule envelope it will not take in the box's inbox, `$SKEIN_STATE/inbox`, which only the host
 * writes, as `answer.rule.<id>.refused.json` (`mailbox::write_answer` names an answer by its queue,
 * request and state), and that is final: the owner never sees the ask, so it would otherwise wait
 * for good. Read by its fields, never its sentence, as wake.ts reads an answer.
 */
async function withRefusals($: Engine, now: Rules): Promise<Rules> {
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  if (state === '' || box === '') return now
  for (const p of now.asks) {
    if (p.state !== 'waiting' || !NAMEABLE.test(p.id)) continue
    let m: unknown
    try {
      m = JSON.parse(await $.fs.read(`${state}/inbox/${refusalFile(p.id)}`))
    } catch {
      continue
    }
    if (typeof m !== 'object' || m === null) continue
    const msg = m as Record<string, unknown>
    const a = msg.answers as Record<string, unknown> | undefined
    if (msg.from !== 'skein' || msg.to !== box || msg.kind !== 'answer' || typeof a !== 'object' || a === null) continue
    if (a.queue !== 'rule' || a.request !== p.id || a.state !== 'refused') continue
    p.state = 'refused'
    p.why = typeof a.why === 'string' && a.why.trim() !== '' ? a.why.trim() : undefined
  }

  return now
}

/**
 * The active rules as the compaction and a session's start both say them, or null when there are
 * none; `tidy`, when not empty, is said after them. `ownerFile` is the owner's record, which the agent
 * is sent to for the owner's rules there is no room for.
 */
function rulesPart(now: Rules, tidy: string, ownerFile: string): string | null {
  const all = active(now).map(r => ({ byOwner: r.setBy === 'owner', line: ruleLine(r) }))
  if (all.length === 0) return null
  // Those that fit, each whole: the owner's before any the box set, and the newest of each. Once one
  // does not fit, none after it is taken, so the box's are said only where all the owner's are.
  let size = 0
  const kept = new Set([...all.filter(r => r.byOwner), ...all.filter(r => !r.byOwner)].filter(r => (size += r.line.length + 1) <= RULES_MAX))
  const said = all.filter(r => kept.has(r)).map(r => r.line)
  const leftOut = all.filter(r => !kept.has(r))
  const owners = leftOut.filter(r => r.byOwner).length
  const own = leftOut.length - owners
  if (owners > 0) {
    said.push(
      `(There is no room here for ${owners} older ${owners === 1 ? 'rule' : 'rules'} the owner set, and ${owners === 1 ? 'it still holds' : 'they still hold'}. ` +
        `Read ${ownerFile}, the owner's record, before you go on: one change a line, and of two about one rule the later counts. recall with an empty query lists every rule.)`,
    )
  }
  if (own > 0) said.push(`(${own} ${owners > 0 ? '' : 'older '}${own === 1 ? 'rule' : 'rules'} set in this box ${own === 1 ? 'is' : 'are'} left out here: recall with an empty query lists them all)`)
  const head = `Standing rules for this box, newest first (change_rule changes the ones set in the box; the owner's are asked of the owner):\n${said.join('\n')}`

  return tidy === '' ? head : `${head}\n\n${tidy}`
}

/**
 * The reminder that the agent may tidy a long list of rules, or '' when the list is short or the
 * agent was reminded less than [`TIDY_EVERY_MS`] ago. Saying it records the time in `$.store`; a
 * store that cannot be read or written says nothing, so a broken store never repeats it.
 */
async function tidyLine($: Engine, now: Rules): Promise<string> {
  const n = now.rules.filter(r => r.state === 'active').length
  if (n < TIDY_AT) return ''
  try {
    const at = await $.clock.now()
    const last = await $.store.get(TIDY_TOLD_KEY)
    if (typeof last === 'number' && at - last < TIDY_EVERY_MS) return ''
    await $.store.set(TIDY_TOLD_KEY, at)
  } catch {
    return ''
  }

  return (
    `This box has ${n} standing rules. If some say the same thing or no longer apply, you may merge or retract them ` +
    'with change_rule; for a rule the owner set, that asks the owner. Leave them as they are if they all still hold.'
  )
}

/** What a session's start is told: the active rules under their heading, or null when there are none. */
export async function startRules($: Engine): Promise<string | null> {
  const now = await current($)
  const rules = rulesPart(now, await tidyLine($, now), await ownerPath($))

  return rules === null ? null : `${START_HEADING}\n\n${rules}`
}

/** The box's waiting requests, one line each, from `skein-mcp requests`; none when it cannot answer. */
async function openRequests($: Engine): Promise<string[]> {
  try {
    const ran = await $.process.run(['python3', `${$.plugin.root}/bin/skein-mcp`, 'requests'], { timeoutMs: 10000 })
    if (ran.exitCode !== 0) return []
    const parsed: unknown = JSON.parse(ran.stdout)
    const rows = (parsed as { result?: { requests?: unknown } }).result?.requests
    if (!Array.isArray(rows)) return []

    return rows
      // A rule request is listed with the rules themselves, from the box's own record of it.
      .filter((r): r is Record<string, unknown> => typeof r === 'object' && r !== null && r.state === 'waiting' && r.queue !== 'rule')
      .map(r => `- ${String(r.queue)} ${String(r.id)}: ${what(r)}`)
  } catch {
    return []
  }
}

function what(r: Record<string, unknown>): string {
  if (r.queue === 'package') return `${String(r.kind ?? '')} ${Array.isArray(r.packages) ? r.packages.join(' ') : ''}`.trim()
  if (r.queue === 'write') return `${String(r.repo ?? '')}${r.reason ? `, ${String(r.reason)}` : ''}`
  return JSON.stringify(String(r.question ?? ''))
}

/** The main conversation's subagents that are still running. */
async function runningLanes($: Engine): Promise<string[]> {
  try {
    const agents = await $.agent.list()

    return agents
      .filter(a => a.status === 'running' && a.parentId === undefined)
      .map(a => `- ${a.name ?? a.description} (${a.type}, ${a.id})`)
  } catch {
    return []
  }
}

/** One line of either rules log; see `Record` in src/box_rules.rs. */
export type RuleRecord = {
  op: string
  id?: string
  text?: string
  scope?: string
  ids?: string[]
  change?: string
  reason?: string
  proposal?: string
  at?: string
}

export type Rule = {
  id: string
  text: string
  scope: 'box' | 'repo' | 'person'
  setBy: 'owner' | 'box'
  state: 'active' | 'retracted' | 'replaced'
  /** When it was given the text it has, as the record that gave it says; '' when that is not known. */
  at: string
}
export type Ask = {
  id: string
  change: string
  ids: string[]
  text: string
  scope: string
  reason: string
  /** `refused` when skein would not take the filed ask (SKEIN-1913), so the owner never saw it. */
  state: 'waiting' | 'accepted' | 'declined' | 'withdrawn' | 'refused'
  /** skein's reason, for a refused ask. */
  why?: string
}
export type Rules = { rules: Rule[]; asks: Ask[] }

/**
 * Replay both logs, the box's first and the owner's last: `fold` in src/box_rules.rs, without the
 * history the cockpit shows. Of the box's records, only those about a rule the box set count, and
 * one about a rule the owner has touched only if dated before the owner's first word on it.
 */
export function fold(own: RuleRecord[], owner: RuleRecord[]): Rules {
  const rules = new Map<string, Rule>()
  const asks: Ask[] = []
  const first = new Map<string, string>()
  for (const r of owner) {
    const about = ['add', 'edit', 'retract', 'merge'].includes(r.op) ? [r.id ?? '', ...(r.op === 'merge' ? (r.ids ?? []) : [])] : []
    for (const id of about) if (!first.has(id)) first.set(id, r.at ?? '')
  }
  const beforeOwner = (id: string, at: string): boolean => {
    const f = first.get(id)
    return f === undefined || at < f
  }
  for (const r of own) {
    const id = r.id ?? ''
    const at = r.at ?? ''
    const text = r.text ?? ''
    if (r.op === 'add' && id.startsWith('a-') && !rules.has(id) && text !== '') {
      // A rule imported from the file before the logs carries the day of the import, not its own.
      rules.set(id, { id, text, scope: 'box', setBy: 'box', state: 'active', at: id.startsWith('a-import-') ? '' : at })
    } else if ((r.op === 'edit' || r.op === 'retract') && beforeOwner(id, at)) {
      const rule = rules.get(id)
      if (rule?.state !== 'active') continue
      if (r.op === 'edit' && text !== '') Object.assign(rule, { text, at })
      if (r.op === 'retract') rule.state = 'retracted'
    } else if (r.op === 'merge' && id.startsWith('a-') && !rules.has(id) && text !== '') {
      const merged = (r.ids ?? []).filter(m => beforeOwner(m, at) && rules.get(m)?.state === 'active')
      if (merged.length === 0) continue
      for (const m of merged) (rules.get(m) as Rule).state = 'replaced'
      rules.set(id, { id, text, scope: 'box', setBy: 'box', state: 'active', at })
    } else if (r.op === 'propose' && id.startsWith('p-') && asks.every(p => p.id !== id)) {
      asks.push({ id, change: r.change ?? '', ids: r.ids ?? [], text, scope: r.scope === 'repo' || r.scope === 'person' ? r.scope : 'box', reason: r.reason ?? '', state: 'waiting' })
    } else if (r.op === 'withdraw') {
      // The owner's records are replayed after this, so an answer stands over it.
      const ask = asks.find(p => p.id === r.proposal)
      if (ask !== undefined) ask.state = 'withdrawn'
    }
  }
  for (const r of owner) {
    const id = r.id ?? ''
    const at = r.at ?? ''
    const text = r.text ?? ''
    const scope = r.scope === 'repo' || r.scope === 'person' ? r.scope : 'box'
    if (r.op === 'add' && id.startsWith('o-') && !rules.has(id)) {
      rules.set(id, { id, text, scope, setBy: 'owner', state: 'active', at })
    } else if ((r.op === 'edit' || r.op === 'retract') && id !== '') {
      const rule = rules.get(id) ?? { id, text, scope, setBy: 'owner', state: 'active', at }
      rules.set(id, rule)
      rule.setBy = 'owner'
      if (text !== '') Object.assign(rule, { text, at })
      rule.state = r.op === 'edit' ? 'active' : 'retracted'
    } else if (r.op === 'merge' && id.startsWith('o-') && !rules.has(id)) {
      for (const m of r.ids ?? []) {
        const x = rules.get(m)
        if (x !== undefined) {
          x.setBy = 'owner'
          x.state = 'replaced'
        }
      }
      rules.set(id, { id, text, scope, setBy: 'owner', state: 'active', at })
    }
    const ask = asks.find(p => p.id === r.proposal)
    if (ask !== undefined) ask.state = r.op === 'decline' ? 'declined' : 'accepted'
  }

  return { rules: [...rules.values()], asks }
}

function parseLog(text: string): RuleRecord[] {
  const out: RuleRecord[] = []
  for (const line of text.split('\n')) {
    if (line.trim() === '') continue
    try {
      const r: unknown = JSON.parse(line)
      if (typeof r === 'object' && r !== null && typeof (r as RuleRecord).op === 'string') out.push(r as RuleRecord)
    } catch {
      // A line that is not a record is skipped, as src/box_rules.rs skips it.
    }
  }
  return out
}

async function readText($: Engine, path: string): Promise<string> {
  if (path === '') return ''
  try {
    return await $.fs.read(path)
  } catch {
    return ''
  }
}

async function stateDir($: Engine): Promise<string> {
  return `${(await $.env.get('HOME')) ?? ''}/.local/state/skein`
}

/** The box's own record. */
async function ownPath($: Engine): Promise<string> {
  return `${await stateDir($)}/rules.jsonl`
}

/** The owner's record, or '' outside a box skein launched. */
async function ownerPath($: Engine): Promise<string> {
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  return state === '' ? '' : `${state}/rules.jsonl`
}

/** Both logs, read now and replayed, with the asks skein refused marked so. */
export async function current($: Engine): Promise<Rules> {
  return withRefusals($, fold(parseLog(await readText($, await ownPath($))), parseLog(await readText($, await ownerPath($)))))
}

/** The scope a tool's `scope` names: `everywhere` is the records' `person`. Undefined for any other. */
function reachOf(given: unknown): 'repo' | 'person' | undefined {
  return given === 'repo' ? 'repo' : given === 'everywhere' ? 'person' : undefined
}

/** What an ask says of the reach it asks for. */
const ASKED_REACH: Record<'repo' | 'person', string> = { repo: 'every box of the repo', person: 'every box in every repo' }

/** What a rule's line says of how far it reaches, by its scope. */
const REACH: Record<Rule['scope'], string> = { box: '', repo: ', every box of the repo', person: ', every box in every repo' }

/** The active rules, newest first, one line each with its id, who set it and the day; empty when there are none. */
export function listRules(now: Rules): string {
  return active(now).map(ruleLine).join('\n')
}

/** The active rules, newest first. */
function active(now: Rules): Rule[] {
  return now.rules
    .filter(r => r.state === 'active')
    .reverse()
    .sort((a, b) => (a.at === b.at ? 0 : a.at < b.at ? 1 : -1))
}

function ruleLine(r: Rule): string {
  return `- ${r.text} (${r.id}, set ${r.setBy === 'owner' ? 'by the owner' : 'in this box'}${onDay(r.at)}${REACH[r.scope]})`
}

/** ` on <day>`, from a record's time; '' when it holds none. */
function onDay(at: string): string {
  return /^\d{4}-\d{2}-\d{2}T/.test(at) ? ` on ${at.slice(0, 10)}` : ''
}

function askLine(p: Ask): string {
  const reach = p.scope === 'repo' || p.scope === 'person' ? ASKED_REACH[p.scope] : ''
  const what =
    p.change === 'add' ? `add${reach !== '' ? ` for ${reach}` : ''}` : p.change === 'widen' ? `widen ${p.ids.join(', ')} to ${reach}` : `${p.change} ${p.ids.join(', ')}`
  return `${what}${p.text !== '' ? `: ${p.text}` : ''}`
}

function newId(prefix: string): string {
  return `${prefix}-${crypto.randomUUID().replace(/-/g, '').slice(0, 12)}`
}

async function stamp($: Engine): Promise<string> {
  return new Date(await $.clock.now()).toISOString()
}

/** The box's rules could not be read or added to. Its message is for whoever asked. */
class NotWritten extends Error {}

/** What a change to the rules says, or why it was not made: an error thrown out of a hook is told to nobody. */
async function orWhyNot(change: Promise<string>): Promise<string> {
  try {
    return await change
  } catch (no) {
    if (no instanceof NotWritten) return no.message
    throw no
  }
}

/** Throws, naming the file, when it is there and cannot be read: what is added to it could not be read back. */
async function mustRead($: Engine, path: string): Promise<void> {
  try {
    await $.fs.read(path)
  } catch (no) {
    const gone = await $.fs.stat(path).then(
      () => false,
      (why: Error) => /ENOENT/.test(why.message),
    )
    if (gone) return
    throw new NotWritten(
      `nothing was recorded: skein cannot read ${path} (${no instanceof Error ? no.message : String(no)}), which holds this box's rules, ` +
        'so one added to it would not be kept to. Make it readable, then try again.',
    )
  }
}

/** Appends each argument after the file's name as a line, on a line of its own even where the last was left unended. */
const APPEND = [
  'f="$1"; shift; mkdir -p "$(dirname "$f")" || exit 1',
  'if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then set -- "" "$@"; fi',
  'printf "%s\\n" "$@" >> "$f"',
].join('\n')

/**
 * Append records to the box's own log. By `>>` and never a rewrite: the engine runs the tools of two
 * agents at once (seen on Claude Code 2.1.314 and 2.1.358; two calls in one message run in turn),
 * and of two rewrites from one reading the second would lose the first's rule (SKEIN-2074).
 */
async function appendOwn($: Engine, records: RuleRecord[]): Promise<void> {
  const path = await ownPath($)
  await mustRead($, path)
  let why: string
  try {
    const ran = await $.process.run(['sh', '-c', APPEND, 'skein-rules', path, ...records.map(r => JSON.stringify(r))], { timeoutMs: 5_000 })
    if (ran.exitCode === 0) return
    why = ran.stderr.trim()
  } catch (no) {
    why = no instanceof Error ? no.message : String(no)
  }
  throw new NotWritten(`nothing was recorded: skein could not write to ${path}${why === '' ? '' : ` (${why})`}.`)
}

/** Where this box files its rule asks, its outbox, or null outside a box skein launched. */
async function askDir($: Engine): Promise<string | null> {
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  const state = (await $.env.get('SKEIN_STATE')) ?? ''
  if (!BOX_NAME.test(box) || box.includes('..') || state === '') return null
  return ownOutbox($)
}

/** The `rule` envelope one ask is filed as in the outbox: the ask, less what the envelope says itself. */
function askEnvelope(r: RuleRecord, now: Rules): { id: string } & Record<string, unknown> {
  const body = JSON.parse(filedAsk(r, now)) as Record<string, unknown>
  const head = { schema: 1, id: String(body.id), kind: 'rule', at: body.at }
  delete body.shape
  delete body.id
  delete body.at

  return { ...head, body }
}

/** File one ask in the outbox, unless it is there already: skein reads an envelope once. Whether it is there. */
async function fileInOutbox($: Engine, dir: string, r: RuleRecord, now: Rules): Promise<boolean> {
  const id = r.id ?? ''
  if ((await readText($, `${dir}/${id}.json`)) !== '') return true

  return fileEnvelope($, dir, askEnvelope(r, now))
}

/** The ask as the host reads it: what was asked, and the text each rule it names has in this box. */
function filedAsk(r: RuleRecord, now: Rules): string {
  const ids = r.ids ?? []
  const before = ids.flatMap(id => {
    const rule = now.rules.find(x => x.id === id)
    return rule === undefined ? [] : [{ id, text: rule.text }]
  })

  return `${JSON.stringify({
    shape: RULE_ASK_SHAPE,
    id: r.id ?? '',
    change: r.change ?? '',
    ids,
    text: r.text ?? '',
    scope: r.scope === 'repo' || r.scope === 'person' ? r.scope : 'box',
    reason: r.reason ?? '',
    at: r.at ?? '',
    before,
  })}\n`
}

/**
 * Ask the owner: `ask` logged and filed, and what to say of it, which ends where the caller says
 * what was asked. An ask of the same thing that still waits is the one asked, and no second card is
 * put to the owner. Not filed (outside a box, or the outbox cannot be written): the ask is still in
 * the box's log, and the next start files it, which is when the owner sees it, so that is what is
 * said.
 */
async function askOwner($: Engine, ask: RuleRecord, now: Rules): Promise<string> {
  const same = now.asks.find(
    p =>
      p.state === 'waiting' &&
      p.change === ask.change &&
      p.text === (ask.text ?? '') &&
      p.scope === (ask.scope ?? 'box') &&
      [...p.ids].sort().join() === [...(ask.ids ?? [])].sort().join(),
  )
  let filing = ask
  if (same === undefined) await appendOwn($, [ask])
  else filing = parseLog(await readText($, await ownPath($))).find(r => r.op === 'propose' && r.id === same.id) ?? ask
  const dir = await askDir($)
  const isFiled = dir !== null && (await fileInOutbox($, dir, filing, now))
  if (!isFiled) return `recorded, but not sent to the owner yet (${filing.id}): skein could not file it in this box's outbox, and tries again when a session next starts here`

  return same === undefined ? `asked the owner (${filing.id})` : `already asked the owner (${filing.id}), who has not answered yet`
}

/**
 * At a session's start: each of the box's asks its outbox lacks, as its own log has them, the
 * waiting ones and those the owner answered in the last [`ANSWERED_KEPT_MS`].
 */
async function fileAsks($: Engine): Promise<void> {
  const dir = await askDir($)
  if (dir === null) return
  const own = parseLog(await readText($, await ownPath($)))
  const owner = parseLog(await readText($, await ownerPath($)))
  const now = await withRefusals($, fold(own, owner))
  const answered = new Map<string, string>()
  for (const r of owner) if (r.proposal !== undefined && r.proposal !== '') answered.set(r.proposal, r.at ?? '')
  const since = (await $.clock.now()) - ANSWERED_KEPT_MS
  const kept = new Set(
    now.asks
      .filter(p => {
        if (p.state === 'waiting') return true
        const at = Date.parse(answered.get(p.id) ?? '')
        return !Number.isNaN(at) && at >= since
      })
      .map(p => p.id),
  )
  const seen = new Set<string>()
  for (const r of own) {
    const id = r.id ?? ''
    if (r.op !== 'propose' || !kept.has(id) || seen.has(id)) continue
    seen.add(id)
    await fileInOutbox($, dir, r, now)
  }
}

/**
 * A rules file from before SKEIN-1614, `- rule` a line, carried into the box's own log as rules set
 * in the box: rule n (1-based, blank lines not counted) is `a-import-<n>`, the id
 * src/box_rules.rs `legacy_records` gives it while it is not yet imported. Emptied once imported.
 */
async function importLegacy($: Engine): Promise<void> {
  const legacy = `${await stateDir($)}/standing-rules.md`
  const old = (await readText($, legacy))
    .split('\n')
    .map(l => l.trim())
    .filter(l => l !== '')
  if (old.length === 0) return
  const have = new Set(parseLog(await readText($, await ownPath($))).map(r => r.id))
  const at = await stamp($)
  const records = old
    .map((l, i) => ({ op: 'add', id: `a-import-${i + 1}`, text: (l.startsWith('- ') ? l.slice(2) : l).trim(), at }))
    .filter(r => !have.has(r.id))
  if (records.length > 0) await appendOwn($, records)
  await $.fs.write(legacy, '')
}

/** A text's length in characters, as src/box_rules.rs counts them (`chars().count()`), not UTF-16 units. */
function chars(text: string): number {
  return [...text].length
}

/** A text's length in UTF-8 bytes, as skein reads a file. */
function utf8Bytes(text: string): number {
  let n = 0
  for (const c of text) {
    const cp = c.codePointAt(0) ?? 0
    n += cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4
  }
  return n
}

function clean(given: string): string | { refused: string } {
  const rule = given.replace(/\s+/g, ' ').trim()
  if (rule === '') return { refused: 'nothing was recorded: the rule is empty.' }
  if (chars(rule) > RULE_MAX) return { refused: `nothing was recorded: a rule is at most ${RULE_MAX} characters, and this one is ${chars(rule)}.` }
  return rule
}

/**
 * Why skein would refuse this ask once filed, or null when it would take it (SKEIN-1913). A merge
 * that names too many rules is refused rather than split: two merges of the halves would leave two
 * rules where the agent asked for one, and each is the owner's to accept on its own.
 */
function unaskable(ask: RuleRecord, now: Rules): string | null {
  const ids = ask.ids ?? []
  if (ids.length > ASK_IDS_MAX) {
    return (
      `nothing changed: an ask of the owner names at most ${ASK_IDS_MAX} rules, and this merge names ${ids.length}. ` +
      `Merge at most ${ASK_IDS_MAX} at a time; once the owner accepts one, merge its rule with the rest.`
    )
  }
  const odd = ids.filter(id => !NAMEABLE.test(id))
  if (odd.length > 0) {
    return (
      `nothing changed: skein takes an ask only about rules whose ids are letters, digits, - and _, at most 64 long, ` +
      `and ${odd.map(id => JSON.stringify(id)).join(', ')} is not one.`
    )
  }
  const reason = ask.reason ?? ''
  if (chars(reason) > RULE_MAX) return `nothing changed: a reason is at most ${RULE_MAX} characters, and this one is ${chars(reason)}.`
  const bytes = utf8Bytes(JSON.stringify(askEnvelope(ask, now)))
  if (bytes > ENVELOPE_MAX) {
    return (
      `nothing changed: the ask, with the text of each rule it names, comes to ${Math.ceil(bytes / 1024)} KB, ` +
      `and skein reads at most ${ENVELOPE_MAX >> 10} KB of one. Name fewer rules in it.`
    )
  }
  return null
}

/** Add one rule, and say what became of it. A repo-wide one is asked of the owner. */
async function addRule($: Engine, given: string, scope: 'box' | 'repo' | 'person'): Promise<string> {
  const rule = clean(given)
  if (typeof rule !== 'string') return rule.refused
  const now = await current($)
  const covers = (r: Rule) => scope === 'box' || r.scope === 'person' || r.scope === scope
  if (now.rules.some(r => r.state === 'active' && r.text === rule && covers(r))) return `already recorded: ${rule}`
  const at = await stamp($)
  if (scope !== 'box') {
    const id = newId('p')
    const ask: RuleRecord = { op: 'propose', id, change: 'add', scope, text: rule, at }
    return `${await askOwner($, ask, now)}: a rule for ${ASKED_REACH[scope]} is theirs to accept, in the cockpit's Inbox. Until then it is not in force: ${rule}`
  }
  const id = newId('a')
  await appendOwn($, [{ op: 'add', id, text: rule, at }])

  return `recorded as ${id}, set in this box; it is kept across compactions. The owner can change or retract it in the cockpit: ${rule}`
}

/** Edit, retract or merge, at once for the box's own rules, as an ask of the owner for any other. */
async function changeRule($: Engine, e: Record<string, unknown>): Promise<string> {
  const change = e.change
  if (change === 'widen') return widenRule($, e)
  if (change !== 'edit' && change !== 'retract' && change !== 'merge') return 'nothing changed: change is edit, retract, merge or widen.'
  const ids = change === 'merge' ? (Array.isArray(e.ids) ? [...new Set(e.ids.filter((x): x is string => typeof x === 'string'))] : []) : [typeof e.id === 'string' ? e.id : '']
  if (change === 'merge' && ids.length < 2) return 'nothing changed: a merge takes two rules or more, in ids.'
  const now = await current($)
  const found = ids.map(id => now.rules.find(r => r.id === id && r.state === 'active'))
  const missing = ids.filter((_, i) => found[i] === undefined)
  if (missing.length > 0) return `nothing changed: no active rule ${missing.join(', ')}. recall with an empty query lists them with their ids.`
  let text = ''
  if (change !== 'retract') {
    const got = clean(typeof e.rule === 'string' ? e.rule : '')
    if (typeof got !== 'string') return got.refused.replace('nothing was recorded', 'nothing changed')
    text = got
  }
  const rules = found as Rule[]
  if (change === 'merge' && rules.some(r => r.scope !== rules[0]?.scope)) return 'nothing changed: rules that reach different boxes (this box, the repo, every box) cannot be merged.'
  const at = await stamp($)
  if (rules.every(r => r.setBy === 'box' && r.scope === 'box')) {
    if (change === 'merge') {
      const id = newId('a')
      await appendOwn($, [{ op: 'merge', id, ids, text, at }])
      return `merged ${ids.join(', ')} into ${id}: ${text}`
    }
    await appendOwn($, [{ op: change, id: ids[0], ...(text !== '' ? { text } : {}), at }])
    return change === 'edit' ? `${ids[0]} now reads: ${text}` : `retracted ${ids[0]}.`
  }
  const id = newId('p')
  const reason = typeof e.reason === 'string' ? e.reason.replace(/\s+/g, ' ').trim() : ''
  const ask: RuleRecord = { op: 'propose', id, change, ids, ...(text !== '' ? { text } : {}), ...(reason !== '' ? { reason } : {}), at }
  const refused = unaskable(ask, now)
  if (refused !== null) return refused

  return `${await askOwner($, ask, now)}: ${rules.some(r => r.setBy === 'owner') ? 'a rule the owner set' : 'a repo-wide rule'} changes only when they accept, in the cockpit's Rules tab. Until then the rule stands as it is.`
}

/**
 * Ask the owner that more boxes keep a rule (SKEIN-1525): always an ask, whoever set the rule, since
 * a rule that reaches other boxes is the owner's to set. The ask carries the rule's text as it reads
 * now; accepted, the host retracts it where it was and adds it at the wider reach.
 */
async function widenRule($: Engine, e: Record<string, unknown>): Promise<string> {
  const to = reachOf(e.scope)
  if (to === undefined) return 'nothing changed: a widen names scope "repo" or "everywhere".'
  const id = typeof e.id === 'string' ? e.id : ''
  const now = await current($)
  const rule = now.rules.find(r => r.id === id && r.state === 'active')
  if (rule === undefined) return `nothing changed: no active rule ${id}. recall with an empty query lists them with their ids.`
  if (rule.scope === 'person' || rule.scope === to) return `nothing changed: ${id} already reaches ${rule.scope === 'person' ? ASKED_REACH.person : ASKED_REACH.repo}.`
  const reason = typeof e.reason === 'string' ? e.reason.replace(/\s+/g, ' ').trim() : ''
  const ask: RuleRecord = { op: 'propose', id: newId('p'), change: 'widen', ids: [id], scope: to, text: rule.text, ...(reason !== '' ? { reason } : {}), at: await stamp($) }
  const refused = unaskable(ask, now)
  if (refused !== null) return refused

  return `${await askOwner($, ask, now)}: ${ASKED_REACH[to]} keeps ${id} once they accept, in the cockpit's Inbox. Until then it stays as it is: ${rule.text}`
}

/** What `/skein-rule-review` asks the agent. */
function reviewPrompt(now: Rules): string {
  return (
    'Review the standing rules for this box, listed below with their ids. Find rules that say the same thing, ' +
    'contradict each other, or no longer apply, and use change_rule to merge or retract them, with a reason. ' +
    'Rules set in this box change at once; the owner\'s are asked of the owner, who answers in the cockpit. ' +
    'Change nothing you are unsure of; say what you left and why.\n\n' +
    listRules(now)
  )
}
