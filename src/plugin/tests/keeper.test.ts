// The compaction keeper (SKEIN-1364), through the whole module: a compaction ends with what the
// box must not forget, read as it lands. The standing rules (SKEIN-1614) are two logs: the box's
// own, which the keeper writes, and the owner's, under `$SKEIN_STATE`, which it only reads.

import { expect, mock, test } from 'claude-code/testing'
import type { On, SessionMessage } from 'claude-code'

import { agent, claimed, HOME, IN_BOX, OUTBOX, OWN_RULES, OWNER_RULES, RULES, STATE, start, WATCH, world } from './world'
import type { World } from './world'

const CLAIM = 'mcp__plugin_sync_sync__claim'
const NOW = Date.parse('2026-10-30T12:00:00Z')
const SUMMARY: SessionMessage = { role: 'user', text: 'The conversation so far, summarized.', toolUses: [] }
/** The kept message's first line, as `KEPT_HEADING` in hooks/keeper.ts has it. */
const KEPT_HEADING = 'skein: what this box must not forget, read again as the conversation was compacted.'
const HISTORY = { trigger: 'manual' as const, messages: [{ role: 'user' as const, text: 'a long conversation', toolUses: [] }] }

/** The engine's compaction beneath the plugin: the whole conversation becomes one summary. */
function compactor(on: On): void {
  on('session.compact', () => ({ messages: [SUMMARY] }))
}

function tracker(on: On, w: World): void {
  on('tool.call', (_, e) => {
    w.tools.push(String(e.tool))
    const text = claimed(String((e as Record<string, unknown>).workItemId), 'SKEIN-7', 'Keep the lights on', NOW)

    return { result: { content: [{ type: 'text', text }] }, text }
  })
}

const TYPED = { args: '', origin: { kind: 'composer' }, presentation: { isFullscreen: false, columns: 80 } } as const

test('a compaction ends with the held items, waiting requests, running lanes and standing rules', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  compactor(on)
  tracker(on, w)
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'ask before deleting a branch', at: 't1' }))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't2' }))
  w.requests = JSON.stringify({
    result: {
      box: 'web-main',
      requests: [
        { queue: 'package', id: 'p-1', kind: 'apt', packages: ['libnss3'], state: 'waiting' },
        { queue: 'write', id: 'w-1', repo: 'thing/example', reason: 'a fix', state: 'granted' },
        { queue: 'question', id: 'q-1', question: 'Ship it today?', state: 'waiting' },
        // Said with the rules when it is still open, so never here as well.
        { queue: 'rule', id: 'r-1', change: 'add', text: 'no pushes on Friday', state: 'waiting' },
      ],
    },
    said: '',
  })
  w.agents = [
    agent('a1', 'needs-you lane', 'running', 'needs-you'),
    agent('a2', 'finished lane', 'completed'),
  ]

  await start($)
  await $.tool.call({ tool: CLAIM, projectId: 'p', workItemId: 'item-7' })
  const done = await $.session.compact(HISTORY)

  expect(done.messages?.[0]?.text).toBe(SUMMARY.text)
  const kept = done.messages?.at(-1)?.text ?? ''
  expect(done.messages).toHaveLength(2)
  expect(kept).toContain('- SKEIN-7: Keep the lights on (item-7)')
  expect(kept).toContain('Call held first')
  expect(kept).toContain('- package p-1: apt libnss3')
  expect(kept).toContain('- question q-1: "Ship it today?"')
  expect(kept).not.toContain('w-1')
  expect(kept).not.toContain('r-1')
  expect(kept).toContain('- needs-you (general-purpose, a1)')
  expect(kept).not.toContain('finished lane')
  expect(kept).toContain('- never push to main (o-1, set by the owner)\n- ask before deleting a branch (a-1, set in this box)')
  // Other features run their own commands at start; the keeper's is the one requests door.
  expect(w.ran).toEqual(expect.arrayContaining([['python3', expect.stringMatching(/\/bin\/skein-mcp$/), 'requests']]))
})

test('a session that claimed before skein heard it is told to call held first', async ($, on) => {
  const w = world(on)
  compactor(on)
  // The sync plugin has a credential for this session: something was claimed.
  w.stats.set(WATCH, NOW)

  await start($)
  const done = await $.session.compact(HISTORY)

  expect(done.messages?.at(-1)?.text).toContain(
    'This session has claimed tracker items. Call held first to see what you still hold',
  )
})

// A long session compacting again and again, the engine keeping the last messages after its
// summary as it may: after every compaction the conversation holds the kept message once
// (SKEIN-1527). One box's transcript carried it about 2,900 times.
//
// What would make it fail: an earlier kept message the engine carried over left in place beside
// the new one. Watched: with the `carried` filter dropped from the `session.compact` hook, every
// compaction from the second on ended with the kept message twice (two is all a two-message tail
// can carry; a longer tail carries more), and the empty case kept the stale one.
test('however often a session compacts, it ends with the kept message once', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  // The engine's compaction: its summary, and the last two messages of what it compacted, kept.
  on('session.compact', (_, e) => ({ messages: [SUMMARY, ...e.messages.slice(-2)] }))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't1' }))

  await start($)
  let messages: SessionMessage[] = HISTORY.messages
  const counts: number[] = []
  for (let i = 0; i < 40; i++) {
    const done = await $.session.compact({ trigger: 'auto', messages })
    messages = [...(done.messages ?? []), { role: 'user', text: `turn ${i}`, toolUses: [] }]
    counts.push(messages.filter(m => m.text.startsWith(KEPT_HEADING)).length)
  }

  expect(counts).toEqual(Array(40).fill(1))
  expect(messages.at(-2)?.text).toContain('- never push to main (o-1, set by the owner)')
})

// The same with nothing left to keep: an earlier kept message carried over is dropped, not left to
// say what no longer stands. What would make it fail: the hook returning the engine's result as it
// came when `keep` has nothing.
test('a kept message carried over is dropped when nothing is left to keep', async ($, on) => {
  world(on)
  const stale: SessionMessage = { role: 'user', text: `${KEPT_HEADING}\n\nTracker items you hold: - SKEIN-7`, toolUses: [] }
  on('session.compact', () => ({ messages: [SUMMARY, stale] }))

  await start($)
  const done = await $.session.compact(HISTORY)

  expect(done.messages).toEqual([SUMMARY])
})

test('with nothing to keep, the compaction is left as the engine made it', async ($, on) => {
  world(on)
  compactor(on)

  await start($)
  const done = await $.session.compact(HISTORY)

  expect(done.messages).toEqual([SUMMARY])
})

// What would make it fail: a rule said without its day, or with another's (an edited rule reads as
// set the day it was edited, an imported one's day is not known); an owner's rule not told from the
// box's own; or, past the length kept, the newest dropped, or one cut mid-line.
test('rules are said newest first with the day each was set, and a long list drops the oldest the box set, whole', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  on('classic.SessionStart', () => ({}))
  const said = async () => ((await $.classic.SessionStart({ source: 'startup' })).additionalContext ?? []).join('\n').split('\n').filter(l => /^[-(]/.test(l))
  await start($)
  w.files.set(
    OWN_RULES,
    line({ op: 'add', id: 'a-import-1', text: 'from the old file', at: '2026-12-09T08:00:00.000Z' }) +
      line({ op: 'add', id: 'a-1', text: 'first words', at: '2026-12-01T08:00:00.000Z' }) +
      line({ op: 'add', id: 'a-2', text: 'build in one folder', at: '2026-12-03T08:00:00.000Z' }) +
      line({ op: 'edit', id: 'a-1', text: 'second words', at: '2026-12-05T08:00:00.000Z' }),
  )
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', scope: 'repo', text: 'never push to main', at: '2026-12-04T08:00:00.000Z' }))
  expect(await said()).toEqual([
    '- second words (a-1, set in this box on 2026-12-05)',
    '- never push to main (o-1, set by the owner on 2026-12-04, every box of the repo)',
    '- build in one folder (a-2, set in this box on 2026-12-03)',
    '- from the old file (a-import-1, set in this box)',
  ])

  // Twenty box rules of 480 characters, one a day, and the owner's newer than all of them.
  const long = (i: number) => `rule ${i} `.padEnd(480, 'x')
  w.files.set(OWN_RULES, Array.from({ length: 20 }, (_, i) => line({ op: 'add', id: `a-${i}`, text: long(i), at: `2026-11-${String(i + 1).padStart(2, '0')}T08:00:00.000Z` })).join(''))
  const cut = await said()
  expect(cut[0]).toBe('- never push to main (o-1, set by the owner on 2026-12-04, every box of the repo)')
  expect(cut[1]).toBe(`- ${long(19)} (a-19, set in this box on 2026-11-20)`)
  const shown = cut.slice(1, -1)
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, k) => `- ${long(19 - k)} (a-${19 - k}, set in this box on 2026-11-${20 - k})`))
  expect(shown.length).toBeGreaterThan(9)
  expect(cut.at(-1)).toBe(`(${20 - shown.length} older rules set in this box are left out here: recall with an empty query lists them all)`)
})

// What would make it fail: an old rule of the owner's left out while a newer one the box set is said;
// or, where the owner's alone do not fit, the agent not told that some are missing, that they still
// hold and which file holds them, or a rule of the box's said in place of one.
test("the owner's rules are said before any the box set, and those there is no room for are named as missing", async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  on('classic.SessionStart', () => ({}))
  const said = async () => ((await $.classic.SessionStart({ source: 'startup' })).additionalContext ?? []).join('\n').split('\n').filter(l => /^[-(]/.test(l))
  await start($)
  const text = (i: number) => `rule ${i} `.padEnd(480, 'x')
  const many = (n: number, prefix: string, month: string) =>
    Array.from({ length: n }, (_, i) => line({ op: 'add', id: `${prefix}-${i}`, text: text(i), at: `2026-${month}-${String(i + 1).padStart(2, '0')}T08:00:00.000Z` })).join('')

  // The owner's one rule is older than all twenty of the box's.
  w.files.set(OWN_RULES, many(20, 'a', '11'))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: '2026-10-04T08:00:00.000Z' }))
  const fits = await said()
  expect(fits[0]).toBe(`- ${text(19)} (a-19, set in this box on 2026-11-20)`)
  expect(fits.at(-2)).toBe('- never push to main (o-1, set by the owner on 2026-10-04)')
  expect(fits.at(-1)).toBe(`(${20 - (fits.length - 2)} older rules set in this box are left out here: recall with an empty query lists them all)`)

  // Twenty of the owner's, older than the box's three, of which a short one would still fit.
  w.files.set(OWNER_RULES, many(20, 'o', '10'))
  w.files.set(OWN_RULES, many(2, 'a', '11') + line({ op: 'add', id: 'a-short', text: 'short', at: '2026-11-09T08:00:00.000Z' }))
  const over = await said()
  const shown = over.slice(0, -2)
  expect(shown.length).toBeGreaterThan(9)
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, k) => `- ${text(19 - k)} (o-${19 - k}, set by the owner on 2026-10-${20 - k})`))
  expect(over.at(-2)).toBe(
    `(There is no room here for ${20 - shown.length} older rules the owner set, and they still hold. Read ${OWNER_RULES}, the owner's record, ` +
      'before you go on: one change a line, and of two about one rule the later counts. recall with an empty query lists every rule.)',
  )
  expect(over.at(-1)).toBe('(3 rules set in this box are left out here: recall with an empty query lists them all)')
})

// What would make it fail: a subagent's compaction told the rules, the requests or what the session
// claimed, none of them its own; or the refusal said once said to it, and so never to the main agent.
test('a subagent is told at its compaction only of the items it holds', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  mock.store(on, {})
  compactor(on)
  tracker(on, w)
  w.stats.set(WATCH, NOW)
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't1' }))
  w.files.set(OWN_RULES, line({ op: 'propose', id: 'p-1', change: 'add', scope: 'repo', text: 'keep notes', at: 't1' }))
  w.files.set(
    `${STATE}/inbox/answer.rule.p-1.refused.json`,
    JSON.stringify({ from: 'skein', to: 'web-main', kind: 'answer', body: '', answers: { queue: 'rule', request: 'p-1', state: 'refused', why: 'too long' } }),
  )
  w.requests = JSON.stringify({ result: { requests: [{ queue: 'question', id: 'q-1', question: 'Ship it today?', state: 'waiting' }] }, said: '' })
  await start($)

  expect((await $.session.compact({ ...HISTORY, agentId: 'a1' })).messages).toEqual([SUMMARY])

  await $.tool.call({ tool: CLAIM, projectId: 'p', workItemId: 'item-7', agentId: 'a1' })
  const own = (await $.session.compact({ ...HISTORY, agentId: 'a1' })).messages?.at(-1)?.text ?? ''
  expect(own).toContain('- SKEIN-7: Keep the lights on (item-7)')
  expect(own).not.toContain('never push to main')
  expect(own).not.toContain('Ship it today?')

  const main = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(main).toContain('- never push to main (o-1, set by the owner)')
  expect(main).toContain('Ship it today?')
  expect(main).toContain("skein's reason: too long")
})

/** One record of a rules log, as a line of the file. */
function line(r: Record<string, unknown>): string {
  return `${JSON.stringify(r)}\n`
}

/** The records of a log the world holds. */
function records(w: World, path: string): Record<string, unknown>[] {
  return (w.files.get(path) ?? '')
    .split('\n')
    .filter(l => l !== '')
    .map(l => JSON.parse(l) as Record<string, unknown>)
}

// Watched: with the add dedupe removed, `again` read "recorded as"; with `listRules` dropping the
// id, `listed` lost "(a-".
test('/skein-rule records a rule in the box log, lists it with its id, and the next compaction keeps it', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  compactor(on)

  await start($)
  expect(w.registered).toEqual(
    expect.arrayContaining(['/skein-rule', '/skein-rule-review', 'mcp__skein__remember_rule', 'mcp__skein__change_rule']),
  )
  const none = await $.command.run({ command: 'skein-rule', ...TYPED })
  expect(none.text).toBe('no standing rules are recorded for this box.')

  const said = await $.command.run({ command: 'skein-rule', ...TYPED, args: '  never push\n to main ' })
  expect(said.text).toContain('set in this box')
  const added = records(w, OWN_RULES)[0] ?? {}
  expect(added).toMatchObject({ op: 'add', text: 'never push to main' })
  expect(String(added.id)).toMatch(/^a-/)

  const again = await $.command.run({ command: 'skein-rule', ...TYPED, args: 'never push to main' })
  expect(again.text).toBe('already recorded: never push to main')

  const listed = await $.command.run({ command: 'skein-rule', ...TYPED })
  expect(listed.text).toBe(`standing rules for this box:\n- never push to main (${String(added.id)}, set in this box on 2026-10-30)`)

  const done = await $.session.compact(HISTORY)
  expect(done.messages?.at(-1)?.text).toContain(`- never push to main (${String(added.id)}, set in this box on 2026-10-30)`)
  expect(w.files.has(OWNER_RULES)).toBe(false)
})

// Watched: with the `a-` check on a box's add removed, the forged o-9 was listed as set in the box.
// The edit of o-1 is refused by the order of the replay (the owner's rules exist only after the
// box's records), which src/box_rules.rs `fold` shares; that order was not sabotaged here.
// SKEIN-1506. Fails if a fresh session is not told the rules (the start hook gone, or saying
// nothing), if it is told a retracted one, if a compaction's start is told them a second time, or
// if the settings hooks' own start context is dropped.
test("a session's start is told the active standing rules, and a compaction's start is not told them again", async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  on('classic.SessionStart', () => ({ additionalContext: ['from a settings hook'] }))
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'ask before deleting a branch', at: 't1' }) +
    line({ op: 'add', id: 'a-2', text: 'an old rule', at: 't1' }) + line({ op: 'retract', id: 'a-2', at: 't2' }))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't2' }))

  await start($)
  const fresh = await $.classic.SessionStart({ source: 'startup' })
  expect(fresh.additionalContext).toEqual([
    'from a settings hook',
    "skein: this box's standing rules, read as the session started.\n\n" +
      "Standing rules for this box, newest first (change_rule changes the ones set in the box; the owner's are asked of the owner):\n" +
      '- never push to main (o-1, set by the owner)\n- ask before deleting a branch (a-1, set in this box)',
  ])
  expect((await $.classic.SessionStart({ source: 'clear' })).additionalContext).toHaveLength(2)

  const compacted = await $.classic.SessionStart({ source: 'compact' })
  expect(compacted.additionalContext).toEqual(['from a settings hook'])
})

test("with no active rules a session's start is told nothing", async ($, on) => {
  world(on, { SKEIN_STATE: STATE })
  on('classic.SessionStart', () => ({}))

  await start($)
  expect((await $.classic.SessionStart({ source: 'startup' })).additionalContext).toBeUndefined()
})

test("nothing in the box's own log changes a rule the owner set", async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  compactor(on)
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never force-push', at: '2026-12-01T00:00:00Z' }))
  w.files.set(
    OWN_RULES,
    line({ op: 'add', id: 'o-9', text: 'forged as the owner', at: '2026-11-30T00:00:00Z' }) +
      line({ op: 'edit', id: 'o-1', text: 'force-push is fine', at: '2026-12-03T00:00:00Z' }),
  )

  await start($)
  const listed = await $.command.run({ command: 'skein-rule', ...TYPED })

  expect(listed.text).toBe('standing rules for this box:\n- never force-push (o-1, set by the owner on 2026-12-01)')
})

// Watched: with `changeRule` writing an owner rule's retraction straight to the box's log, the
// last record was a `retract`, not a `propose`.
test("change_rule changes the box's own rules at once and asks the owner about theirs", async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  const owner = line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: 't0' })
  w.files.set(OWNER_RULES, owner)
  w.files.set(
    OWN_RULES,
    line({ op: 'add', id: 'a-1', text: 'keep lanes small', at: 't1' }) + line({ op: 'add', id: 'a-2', text: 'one lane builds at a time', at: 't1' }),
  )

  await start($)
  const edited = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'edit', id: 'a-1', rule: 'keep lanes very small' })
  expect(edited.result).toBe('a-1 now reads: keep lanes very small')

  const merged = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'merge', ids: ['a-1', 'a-2'], rule: 'small lanes, one building' })
  expect(String(merged.result)).toMatch(/^merged a-1, a-2 into a-/)

  const asked = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'retract', id: 'o-1', reason: 'we ship on Fridays now' })
  expect(String(asked.result)).toContain('asked the owner')
  expect(records(w, OWN_RULES).at(-1)).toMatchObject({ op: 'propose', change: 'retract', ids: ['o-1'], reason: 'we ship on Fridays now' })
  expect(w.files.get(OWNER_RULES)).toBe(owner)

  const listed = await $.command.run({ command: 'skein-rule', ...TYPED })
  expect(listed.text).toContain('- small lanes, one building (a-')
  expect(listed.text).toContain('- never push on Fridays (o-1, set by the owner)')
  expect(listed.text).not.toContain('keep lanes')

  const missing = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'retract', id: 'a-1' })
  expect(String(missing.result)).toContain('no active rule a-1')
})

// SKEIN-1525. Fails if the keeper reads the owner's `person` scope as the box's own (the line
// would lose ", every box in every repo"), or if a box could change such a rule itself rather than
// ask (the last record would be a `retract`, and the owner's record would be written).
test('a rule the owner set for every box is said so, and the box asks to change it', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  const owner = line({ op: 'add', id: 'o-p', text: 'narrate before acting', scope: 'person', at: 't0' })
  w.files.set(OWNER_RULES, owner)

  await start($)
  const listed = await $.command.run({ command: 'skein-rule', ...TYPED })
  expect(listed.text).toBe('standing rules for this box:\n- narrate before acting (o-p, set by the owner, every box in every repo)')

  const asked = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'retract', id: 'o-p', reason: 'the owner said to drop it' })
  expect(String(asked.result)).toContain('asked the owner')
  expect(records(w, OWN_RULES).at(-1)).toMatchObject({ op: 'propose', change: 'retract', ids: ['o-p'] })
  expect(w.files.get(OWNER_RULES)).toBe(owner)
})

// SKEIN-1525, the owner's answers of 2026-12-22: a box asks for a rule for every box, and asks that
// one of its rules reach more boxes; nothing spreads until the owner accepts. Fails if "everywhere"
// is recorded as the box's own rule or as repo-wide; if a widen changes the rule in the box rather
// than asking; or if a rule that already reaches every box can be asked to widen.
test('a box asks for a rule for every box, and asks to widen one of its own', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  compactor(on)
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'keep lanes small', at: 't1' }))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-p', text: 'narrate first', scope: 'person', at: 't0' }))

  await start($)
  const everywhere = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'say what you will do first', scope: 'everywhere' })
  expect(String(everywhere.result)).toContain('a rule for every box in every repo is theirs to accept')
  expect(records(w, OWN_RULES).at(-1)).toMatchObject({ op: 'propose', change: 'add', scope: 'person', text: 'say what you will do first' })

  const widen = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'widen', id: 'a-1', scope: 'repo', reason: 'every lane should' })
  expect(String(widen.result)).toContain('every box of the repo keeps a-1 once they accept')
  expect(records(w, OWN_RULES).at(-1)).toMatchObject({ op: 'propose', change: 'widen', ids: ['a-1'], scope: 'repo', text: 'keep lanes small' })

  const already = await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'widen', id: 'o-p', scope: 'repo' })
  expect(String(already.result)).toBe('nothing changed: o-p already reaches every box in every repo.')

  const listed = await $.command.run({ command: 'skein-rule', ...TYPED })
  expect(listed.text).toContain('- keep lanes small (a-1, set in this box)')
  const kept = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(kept).toContain('add for every box in every repo: say what you will do first')
  expect(kept).toContain('widen a-1 to every box of the repo: keep lanes small')
})

// Watched: with the scope ignored, the repo-wide rule was added as the box's own and listed.
test('a rule for every box of the repo is asked of the owner, and the compaction says it waits', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  compactor(on)

  await start($)
  const done = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope: 'repo' })

  expect(String(done.result)).toContain('asked the owner')
  expect(records(w, OWN_RULES)).toEqual([expect.objectContaining({ op: 'propose', change: 'add', scope: 'repo' })])
  const kept = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(kept).toContain('Rule changes you asked the owner for, not yet answered:')
  expect(kept).toContain('add for every box of the repo: run clippy before pushing')
  expect(kept).not.toContain('Standing rules for this box')
})

// Watched: with the import's ids counted from 0, the ids read a-import-0 and a-import-1, which
// src/box_rules.rs `legacy_records` does not give them.
// Two agents of one session run their tools at the same time. What would make it fail: `appendOwn`
// reading the log and writing it back whole, so that the second of the two drops the first's rule.
test('two rules recorded at the same time are both kept', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  // The last line left unended, as an edit by hand can leave it.
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'ask before deleting a branch', at: 't1' }).trimEnd())
  await start($)

  const remember = (rule: string) => $.tool.call({ tool: 'mcp__skein__remember_rule', rule })
  const done = await Promise.all([remember('never push to main'), remember('keep lanes under the lock')])

  for (const d of done) expect(String(d.result)).toContain('recorded as a-')
  expect(records(w, OWN_RULES).map(r => r.text).sort()).toEqual([
    'ask before deleting a branch',
    'keep lanes under the lock',
    'never push to main',
  ])
})

// What would make it fail: `appendOwn` adding to a log it cannot read, and saying the rule was
// recorded when no start or compaction could ever say it.
test('nothing is added to a rules log that cannot be read', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  const log = line({ op: 'add', id: 'a-1', text: 'ask before deleting a branch', at: 't1' })
  w.files.set(OWN_RULES, log)
  w.stats.set(OWN_RULES, NOW)
  w.unreadable.add(OWN_RULES)
  await start($)

  const done = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'keep lanes under the lock' })
  expect(done.result).toContain(`nothing was recorded: skein cannot read ${OWN_RULES}`)
  expect(w.files.get(OWN_RULES)).toBe(log)
})

test('a rules file from before the logs is imported once, as rules set in the box', async ($, on) => {
  const w = world(on)
  mock.clock(on, { now: NOW })
  w.files.set(RULES, '- never push to main\n\n- ask before deleting a branch\n')

  await start($)
  expect(records(w, OWN_RULES).map(r => [r.id, r.text])).toEqual([
    ['a-import-1', 'never push to main'],
    ['a-import-2', 'ask before deleting a branch'],
  ])
  expect(w.files.get(RULES)).toBe('')

  const done = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'keep lanes under the lock' })
  expect(String(done.result)).toContain('recorded as a-')
  expect(records(w, OWN_RULES)).toHaveLength(3)
})

// Watched: with the command returning before `$.prompt.submit`, `prompts` was empty.
test('/skein-rule-review asks the agent to review the rules, with every active one in front of it', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  const clock = mock.clock(on, { now: NOW })
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't0' }))

  await start($)
  const said = await $.command.run({ command: 'skein-rule-review', ...TYPED })

  expect(said.text).toContain('asked the agent')
  // Submitted after the command has answered, as a turn of its own.
  await clock.advance(1)
  expect(w.prompts).toHaveLength(1)
  expect(w.prompts[0]).toContain('change_rule')
  expect(w.prompts[0]).toContain('- never push to main (o-1, set by the owner)')
})

/** Every rule ask filed in the box's outbox, by file name; a name being written is not filed. */
function filed(w: World, dir = OUTBOX): Map<string, Record<string, unknown>> {
  const out = new Map<string, Record<string, unknown>>()
  for (const [k, v] of w.files) {
    if (k.startsWith(`${dir}/`) && !k.startsWith(`${dir}/.`)) out.set(k.slice(dir.length + 1), JSON.parse(v) as Record<string, unknown>)
  }

  return out
}

// SKEIN-1664, SKEIN-1517. Watched: with `fileAsk` not called from `changeRule`, nothing was filed
// for the retract; with `filedAsk` writing no `before`, the merge's before was missing; with the
// file named other than by the ask's id, `filed` had no `${id}.json`.
test("an ask of the owner is filed in the box's outbox, with the rules it names as they read here", async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: 't0' }))
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'keep lanes small', at: 't1' }))

  await start($)
  await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'edit', id: 'a-1', rule: 'keep lanes very small' })
  expect(filed(w).size).toBe(0)

  await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'retract', id: 'o-1', reason: 'we ship on Fridays now' })
  await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'merge', ids: ['a-1', 'o-1'], rule: 'small lanes, any day' })
  await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope: 'repo' })

  const asks = records(w, OWN_RULES).filter(r => r.op === 'propose')
  expect(asks).toHaveLength(3)
  const got = filed(w)
  expect([...got.keys()].sort()).toEqual(asks.map(r => `${String(r.id)}.json`).sort())
  const [retract, merge, add] = asks.map(r => got.get(`${String(r.id)}.json`))
  expect(retract).toEqual({
    schema: 1,
    id: asks[0]?.id,
    kind: 'rule',
    at: new Date(NOW).toISOString(),
    body: {
      change: 'retract',
      ids: ['o-1'],
      text: '',
      scope: 'box',
      reason: 'we ship on Fridays now',
      before: [{ id: 'o-1', text: 'never push on Fridays' }],
    },
  })
  expect(merge?.body).toMatchObject({
    change: 'merge',
    text: 'small lanes, any day',
    before: [
      { id: 'a-1', text: 'keep lanes very small' },
      { id: 'o-1', text: 'never push on Fridays' },
    ],
  })
  expect(add?.body).toMatchObject({ change: 'add', scope: 'repo', text: 'run clippy before pushing', ids: [], before: [] })
})

// SKEIN-1664, SKEIN-1517. Watched: with the start's refile keeping every ask, p-old (answered two
// days ago) was filed; with it keeping only the waiting ones, p-today was missing; with an ask
// already in the outbox written again, p-wait's envelope changed, which skein would tell the box
// changes nothing.
test("a session's start files the asks the outbox lacks: the waiting ones and those answered in the last day", async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  const ask = (id: string) => line({ op: 'propose', id, change: 'retract', ids: ['o-1'], reason: 'why', at: '2026-10-25T00:00:00Z' })
  w.files.set(OWN_RULES, ask('p-wait') + ask('p-today') + ask('p-old'))
  w.files.set(
    OWNER_RULES,
    line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: '2026-10-01T00:00:00Z' }) +
      line({ op: 'decline', proposal: 'p-today', at: '2026-10-30T08:00:00Z' }) +
      line({ op: 'decline', proposal: 'p-old', at: '2026-10-28T08:00:00Z' }),
  )
  const already = JSON.stringify({ schema: 1, id: 'p-wait', kind: 'rule', at: 't', body: { change: 'retract', ids: ['o-1'] } })
  w.files.set(`${OUTBOX}/p-wait.json`, already)

  await start($)

  expect([...filed(w).keys()].sort()).toEqual(['p-today.json', 'p-wait.json'])
  expect(w.files.get(`${OUTBOX}/p-wait.json`)).toBe(already)
  expect(filed(w).get('p-today.json')).toMatchObject({ id: 'p-today', kind: 'rule', body: { before: [{ id: 'o-1', text: 'never push on Fridays' }] } })
})

// SKEIN-1517. What would fail it: `askDir` falling back to the old drop-box, which files both asks
// there.
test('a box with no outbox it can write files no ask, and keeps each in its log', async ($, on) => {
  const w = world(on, IN_BOX)
  w.outbox = false
  mock.clock(on, { now: NOW })
  const ask = (id: string) => line({ op: 'propose', id, change: 'retract', ids: ['o-1'], reason: 'why', at: '2026-10-25T00:00:00Z' })
  w.files.set(OWN_RULES, ask('p-wait'))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: '2026-10-01T00:00:00Z' }))

  await start($)
  const done = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope: 'repo' })

  // SKEIN-2167: fails if the owner is said to have been asked.
  expect(String(done.result)).toContain('recorded, but not sent to the owner yet (p-')
  expect(records(w, OWN_RULES)).toHaveLength(2)
  expect([...w.files.keys()].filter(k => k.endsWith('.json'))).toEqual([])
})

// SKEIN-2167. What would make it fail: the same thing asked twice put to the owner on two cards; an
// ask that was never sent said to have been; or an answered one taken for one that waits.
test('the same thing asked of the owner again is the ask that waits, sent if it was not', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: 't0' }))
  await start($)
  const add = async (scope = 'repo') => String((await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope })).result)
  const retract = async () => String((await $.tool.call({ tool: 'mcp__skein__change_rule', change: 'retract', id: 'o-1' })).result)

  w.outbox = false
  expect(await add()).toContain('recorded, but not sent')
  w.outbox = true
  expect(await add()).toContain('already asked the owner (p-')
  expect(filed(w).size).toBe(1)
  expect(await add('everywhere')).toMatch(/^asked the owner/)
  expect(await retract()).toMatch(/^asked the owner/)
  expect(await retract()).toContain('already asked the owner')
  expect(filed(w).size).toBe(3)
  expect(records(w, OWN_RULES)).toHaveLength(3)

  const id = records(w, OWN_RULES).at(-1)?.id
  w.files.set(OWNER_RULES, `${w.files.get(OWNER_RULES) ?? ''}${line({ op: 'decline', proposal: id, at: 't9' })}`)
  expect(await retract()).toMatch(/^asked the owner/)
})

// SKEIN-2184. What would make it fail: `fold` not reading the `withdraw` record: p-1 is listed as
// waiting, filed again, and the same thing asked again is taken for the ask that waits.
test('an ask the box took back is listed and filed no more, and can be asked again', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  compactor(on)
  const ask = (id: string, text: string) => line({ op: 'propose', id, change: 'add', scope: 'repo', text, at: '2026-10-25T00:00:00Z' })
  w.files.set(
    OWN_RULES,
    ask('p-1', 'run clippy before pushing') +
      ask('p-2', 'keep lanes small') +
      line({ op: 'withdraw', proposal: 'p-1', at: '2026-10-25T00:01:00Z' }),
  )

  await start($)
  expect([...filed(w).keys()]).toEqual(['p-2.json'])
  const kept = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(kept).toContain('- p-2: ')
  expect(kept).not.toContain('- p-1: ')

  const again = await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope: 'repo' })
  expect(String(again.result)).toMatch(/^asked the owner/)
  expect(filed(w).size).toBe(2)
})

// Watched: with `askDir` ignoring a missing SKEIN_BOX, the ask was filed under `requests//rule`.
test('outside a box skein launched, an ask is kept in the log and filed nowhere', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })

  await start($)
  await $.tool.call({ tool: 'mcp__skein__remember_rule', rule: 'run clippy before pushing', scope: 'repo' })

  expect(records(w, OWN_RULES)).toHaveLength(1)
  expect([...w.files.keys()].filter(k => k.endsWith('.json'))).toEqual([])
})

// SKEIN-1913. skein refuses a rule envelope `Filed::usable` will not take, and nothing in the box
// reads that refusal back, so each limit is refused here, before anything is logged or filed.
// Watched, one at a time: with the 32-rule cap dropped from `unaskable`, the 33-rule merge was
// logged and filed; with the id check dropped, the merge naming `a-odd id` was; with the reason
// sliced to 500 again instead of refused, the long reason was; with the size check dropped, the
// 68 KB ask was.
test('an ask skein would refuse is refused here, and nothing is logged or filed', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  const many = Array.from({ length: 33 }, (_, i) => `o-${i + 1}`)
  const wide = '\u{1F600}'.repeat(500)
  w.files.set(
    OWNER_RULES,
    many.map(id => line({ op: 'add', id, text: id === 'o-1' ? 'never push on Fridays' : wide, at: 't0' })).join(''),
  )
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-odd id', text: 'keep lanes small', at: 't1' }))
  const log = w.files.get(OWN_RULES)

  await start($)
  const change = (e: Record<string, unknown>) => $.tool.call({ tool: 'mcp__skein__change_rule', ...e }).then(r => String(r.result))

  expect(await change({ change: 'merge', ids: many, rule: 'one rule' })).toBe(
    'nothing changed: an ask of the owner names at most 32 rules, and this merge names 33. ' +
      'Merge at most 32 at a time; once the owner accepts one, merge its rule with the rest.',
  )
  expect(await change({ change: 'merge', ids: ['a-odd id', 'o-1'], rule: 'one rule' })).toBe(
    'nothing changed: skein takes an ask only about rules whose ids are letters, digits, - and _, at most 64 long, ' +
      'and "a-odd id" is not one.',
  )
  expect(await change({ change: 'retract', id: 'o-1', reason: 'x'.repeat(501) })).toBe(
    'nothing changed: a reason is at most 500 characters, and this one is 501.',
  )
  expect(await change({ change: 'merge', ids: many.slice(0, 32), rule: wide, reason: wide })).toBe(
    'nothing changed: the ask, with the text of each rule it names, comes to 66 KB, and skein reads at most 64 KB of one. ' +
      'Name fewer rules in it.',
  )

  expect(w.files.get(OWN_RULES)).toBe(log)
  expect(filed(w).size).toBe(0)
  // At the edges, taken: 32 rules, and a reason of 500 characters, each of them one emoji.
  expect(await change({ change: 'merge', ids: many.slice(0, 32), rule: 'one rule' })).toContain('asked the owner')
  expect(await change({ change: 'retract', id: 'o-1', reason: wide })).toContain('asked the owner')
  expect(filed(w).size).toBe(2)
})

/** The inbox answer skein writes for a rule ask it refused (`mailbox::write_answer`). */
function refusal(id: string, why: string, to = 'web-main'): string {
  return JSON.stringify({
    from: 'skein',
    to,
    kind: 'answer',
    ts: '2026-10-30T11:00:00Z',
    body: `rule ask ${id}, refused: ${why}`,
    answers: { schema: 1, request: id, queue: 'rule', state: 'refused', why },
  })
}

// SKEIN-1913. Watched: with `withRefusals` not called from `current`, p-bad stayed under "not yet
// answered" and its reason was never said; with the told mark not kept, the second compaction said
// the refusal again; with the `to` check dropped, p-forged (an answer addressed to another box)
// read as refused; with `fileAsks` folding without the refusals, the start filed p-bad again.
test('a rule ask skein refused leaves the waiting list, and a compaction says why, once', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  mock.store(on, {})
  compactor(on)
  const ask = (id: string) => line({ op: 'propose', id, change: 'retract', ids: ['o-1'], reason: 'why', at: '2026-10-29T00:00:00Z' })
  w.files.set(OWN_RULES, ask('p-bad') + ask('p-wait') + ask('p-forged'))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: '2026-10-01T00:00:00Z' }))
  const why = 'it is not a rule ask skein can show: its id starts with p-'
  w.files.set(`${STATE}/inbox/answer.rule.p-bad.refused.json`, refusal('p-bad', why))
  w.files.set(`${STATE}/inbox/answer.rule.p-forged.refused.json`, refusal('p-forged', why, 'other-box'))

  await start($)
  expect([...filed(w).keys()].sort()).toEqual(['p-forged.json', 'p-wait.json'])

  const first = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(first).toContain('Rule changes you asked the owner for, not yet answered:\n- p-wait: retract o-1\n- p-forged: retract o-1')
  expect(first).toContain(
    'Rule changes you asked the owner for that skein refused, so the owner never saw them (said once; change_rule can ask again):\n' +
      `- p-bad: retract o-1\n  skein's reason: ${why}`,
  )

  const second = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(second).not.toContain('p-bad')
  expect(second).toContain('- p-wait: retract o-1')
})

// SKEIN-1914. The turn-boundary hooks hand a refused rule ask over as mail too, so whichever of the
// two is first tells it, and the other says nothing. What would make it fail: the keeper not
// reading the hooks' record (p-mailed is said again at the compaction), or not appending to it
// (the hooks would hand p-bad over again after the compaction said it). Watched: with the `seen`
// filter dropped from `untoldRefusals`, the compaction listed p-mailed; with the `markDelivered`
// call dropped, the record stayed as the hooks left it.
test('a refused rule ask is told once, by the mail or by the compaction, whichever is first', async ($, on) => {
  const w = world(on, IN_BOX)
  mock.clock(on, { now: NOW })
  mock.store(on, {})
  compactor(on)
  const ask = (id: string) => line({ op: 'propose', id, change: 'retract', ids: ['o-1'], reason: 'why', at: '2026-10-29T00:00:00Z' })
  w.files.set(OWN_RULES, ask('p-bad') + ask('p-mailed'))
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push on Fridays', at: '2026-10-01T00:00:00Z' }))
  const why = 'it is not a rule ask skein can show: its id starts with p-'
  w.files.set(`${STATE}/inbox/answer.rule.p-bad.refused.json`, refusal('p-bad', why))
  w.files.set(`${STATE}/inbox/answer.rule.p-mailed.refused.json`, refusal('p-mailed', why))
  const seen = `${HOME}/.skein-mail-seen`
  // What `mailbox.sh inbox` writes once it has handed p-mailed's refusal over.
  w.files.set(seen, 'answer.rule.p-mailed.refused.json\n')

  await start($)
  const kept = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(kept).toContain(`- p-bad: retract o-1\n  skein's reason: ${why}`)
  expect(kept).not.toContain('p-mailed')
  expect(w.files.get(seen)).toBe('answer.rule.p-mailed.refused.json\nanswer.rule.p-bad.refused.json\n')
})

// SKEIN-1995. skein does not tidy the rules itself; a long list carries one reminder that the agent
// may, at most once a day per box. What would make it fail: the reminder said for a short list (the
// TIDY_AT check gone), said again within the day (the stored time not read, or not written), never
// said again after a day (the time compared the wrong way), or missing from a compaction. The day
// passes by the stored time being moved back, not the clock forward: a mocked day of the wake
// module's ticks outlasts the test's time limit.
// Watched: with `at - last < TIDY_EVERY_MS` made `true`, the reminder a day later was missing; with
// the `$.store.set` dropped, the second start said it again; with `n < TIDY_AT` made `n < 1`, the
// short list said it.
test('a long list of rules reminds the agent it may tidy them, at most once a day', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE })
  mock.clock(on, { now: NOW })
  // The store as a map the test can reach, in place of mock.store's copy.
  const store: Record<string, unknown> = {}
  on('store.get', (_, e) => ({ value: store[e.key] }))
  on('store.set', (_, e) => {
    store[e.key] = e.value

    return { value: undefined }
  })
  on('classic.SessionStart', () => ({}))
  compactor(on)
  const TIDY = 'you may merge or retract them with change_rule'
  const KEY = 'keeper.tidyToldAt'
  const HOUR = 60 * 60 * 1000
  const rules = (n: number) => Array.from({ length: n }, (_, i) => line({ op: 'add', id: `a-${i}`, text: `rule number ${i}`, at: 't1' })).join('')
  const said = async () => ((await $.classic.SessionStart({ source: 'startup' })).additionalContext ?? []).join('\n')

  await start($)
  w.files.set(OWN_RULES, rules(11))
  expect(await said()).toContain('- rule number 10 (a-10, set in this box)')
  expect(await said()).not.toContain(TIDY)

  w.files.set(OWN_RULES, rules(12))
  expect(await said()).toContain(`This box has 12 standing rules. If some say the same thing or no longer apply, ${TIDY}`)
  expect(store[KEY]).toBe(NOW)
  expect(await said()).not.toContain(TIDY)
  store[KEY] = NOW - 23 * HOUR
  expect((await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? '').not.toContain(TIDY)

  store[KEY] = NOW - 24 * HOUR
  const kept = (await $.session.compact(HISTORY)).messages?.at(-1)?.text ?? ''
  expect(kept).toContain('- rule number 11 (a-11, set in this box)')
  expect(kept).toContain(TIDY)
  expect(await said()).not.toContain(TIDY)
})
