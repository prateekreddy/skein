// A permission prompt carried out to the cockpit's Inbox and answered from there (SKEIN-1592),
// through the whole module: the ask is filed as an envelope in the box's own outbox (SKEIN-1517), the
// owner's answer is read from the host-written state directory, only an answer to this very ask is
// applied, and an ask settled any other way is withdrawn with an envelope, never deleted.
//
// Nothing sits beneath the plugin under test: each `on` here stands for the engine and the box's
// filesystem. The owner is `answers`: given the ask as it was filed, what they answered, or null
// while they have not answered yet. An ask whose withdrawal is filed, or whose file is gone, ends the
// wait, as the script's does.
// `meanwhile` is what else happens while the hook waits the first time (the call coming back, the
// turn ending), run inside that wait as the engine would run it beside the hook.

import { expect, mock, test } from 'claude-code/testing'
import type { TestBody } from 'claude-code/testing'
import type { On, PermissionRequestDecision } from 'claude-code'

const BOX = 'web-main'
const STATE = '/home/agent/.skein/boxes/web-main'
const FLEET = '/fleet'
const OUTBOX = `${FLEET}/.skein/outbox/${BOX}`
const ANSWERS = `${STATE}/permission`

type Rules = NonNullable<Extract<PermissionRequestDecision, { behavior: 'allow' }>['updatedPermissions']>

const RULES: Rules = [
  { type: 'addRules', rules: [{ toolName: 'Bash', ruleContent: 'git push:*' }], behavior: 'allow', destination: 'localSettings' },
]

type Filed = Record<string, unknown>

type Box = {
  files: Map<string, string>
  /** Every ask filed, as written: an envelope in the outbox. */
  filed: Filed[]
  /** The ids of the asks a withdrawal was filed for, in order. */
  withdrawn: string[]
  /** Every file removed. */
  removed: string[]
  /** Whether the ask was settled the moment `meanwhile` had happened, while the hook waited. */
  goneMeanwhile: boolean | null
  ran: string[][]
  /** The session `$.session.id()` answers: a /clear moves it with no start. */
  session: { id: string }
}

/** The ask as the owner is shown it: an envelope's body with its id. */
function shown(text: string): Filed {
  const f = JSON.parse(text) as Filed
  return typeof f.body === 'object' && f.body !== null ? { ...(f.body as Filed), id: f.id } : f
}

/** `outbox` false is a box with no outbox it can write. */
function engine(
  on: On,
  answers: (filed: Filed) => Record<string, unknown> | null,
  meanwhile?: () => Promise<unknown>,
  outbox = true,
): Box {
  let then = meanwhile
  const box: Box = { files: new Map(), filed: [], withdrawn: [], removed: [], ran: [], goneMeanwhile: null, session: { id: 'session-1' } }
  const record = (path: string, text: string) => {
    if (!path.startsWith(`${OUTBOX}/`) || path.startsWith(`${OUTBOX}/.`)) return
    const env = JSON.parse(text) as Filed
    if (env.kind === 'withdraw') box.withdrawn.push(String(env.withdraws))
    else box.filed.push(env)
  }
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: box.session.id }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('fs.read', (_, e) => {
    const got = box.files.get(e.path)
    if (got === undefined) throw new Error(`ENOENT: ${e.path}`)
    return { value: got }
  })
  on('fs.write', (_, e) => {
    box.files.set(e.path, e.text)
    record(e.path, e.text)
    return { value: undefined }
  })
  on('fs.list', (_, e) => {
    const names = [...box.files.keys()].filter(p => p.startsWith(`${e.path}/`)).map(p => p.slice(e.path.length + 1))
    return { value: names.map(name => ({ name, kind: 'file' as const, size: 100, mtimeMs: 0, isLink: false })) }
  })
  on('process.run', async (_, e) => {
    const argv = [...e.argv]
    box.ran.push(argv)
    const done = (exitCode: number) => ({
      value: { exitCode, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false },
    })
    if (argv[0] === 'rm') {
      const path = argv.at(-1) ?? ''
      box.removed.push(path)
      box.files.delete(path)
      return done(0)
    }
    // outbox.ts: whether the outbox can be written, and an envelope renamed into place.
    if (argv[0] === 'bash' && argv[3] === 'skein-outbox') {
      if (argv[2]?.startsWith('mv ')) {
        const [from, to] = [argv[4] ?? '', argv[5] ?? '']
        const text = box.files.get(from)
        if (text === undefined) return done(1)
        box.files.delete(from)
        box.files.set(to, text)
        record(to, text)
        return done(0)
      }
      return done(outbox && argv[4] === OUTBOX ? 0 : 1)
    }
    // The wait: `$1` the answer, `$2` the ask's own file, `$4` its withdrawal.
    if (argv[0] === 'bash' && argv[3] === 'skein-permask' && argv[2]?.includes('while')) {
      const [answer, file, withdrawal] = [argv[4] ?? '', argv[5] ?? '', argv[7] ?? '']
      const settled = () => !box.files.has(file) || (withdrawal !== '' && box.files.has(withdrawal))
      const ask = box.files.get(file)
      if (ask === undefined || settled()) return done(3)
      const said = answers(shown(ask))
      if (said === null) {
        const happen = then
        then = undefined
        if (happen === undefined) throw new Error('the owner never answers and nothing else happens')
        await happen()
        box.goneMeanwhile = settled()
        return done(box.goneMeanwhile ? 3 : 2)
      }
      box.files.set(answer, JSON.stringify(said))
      return done(0)
    }
    // box-self.sh and every other helper say "not here".
    return done(1)
  })
  // Core: the person is asked, and no settings hook answers the request beneath. The kit's own check
  // for a call it raises has nobody to ask, so only the person's check asks.
  on('tool.check', (_, e) => ({ decision: e.approver === 'person' ? 'ask' : 'allow' }))
  on('classic.PermissionRequest', () => ({}))
  mock.env(on, { SKEIN_BOX: BOX, SKEIN_STATE: STATE, SKEIN_FLEET_ROOT: FLEET, HOME: '/home/agent' })
  mock.clock(on, { now: Date.UTC(2026, 11, 10, 12, 0, 0) })

  return box
}

const START = { cwd: '/boxes/web-main/tree', surface: 'terminal' as 'terminal', isInteractive: true }
const INPUT = { command: 'git push origin main' }

// What the owner sends back when they answer what they were shown: the ask's own fields, echoed.
function answer(filed: Filed, decision: string): Record<string, unknown> {
  return { id: filed.id, box: BOX, tool: filed.tool, input: filed.input, rules: filed.rules, decision }
}

async function ask($: Parameters<TestBody>[0], input: Record<string, unknown> = INPUT) {
  await $.tool.check({ tool: 'Bash', input, tool_use_id: 'toolu_1', approver: 'person' })

  return $.classic.PermissionRequest({ tool_name: 'Bash', tool_input: input, permission_suggestions: RULES })
}

test('an ask is filed under the call it is about, and the owner\'s allow answers the engine', async ($, on) => {
  const box = engine(on, filed => answer(filed, 'allow'))
  await $.session.start(START)

  const answered = await ask($)

  expect(answered.decision).toEqual({ behavior: 'allow' })
  expect(box.filed).toEqual([
    {
      schema: 1,
      id: 'toolu_1',
      kind: 'permission',
      at: '2026-12-10T12:00:00.000Z',
      body: { session: 'session-1', tool: 'Bash', input: INPUT, rules: RULES, agent: '' },
    },
  ])
  expect(box.files.has(`${OUTBOX}/toolu_1.json`)).toBe(true)
  // Waited on where only the host writes. The owner's answer settled it, so nothing is withdrawn,
  // and nothing in the outbox is ever deleted.
  expect(box.ran.some(argv => argv[4] === `${ANSWERS}/toolu_1.json`)).toBe(true)
  expect(box.withdrawn).toEqual([])
  expect(box.removed).toEqual([])
})

// A /clear binds another session with no `session.start`, and the cockpit offers only the asks of
// the session the engine signal names, which follows the one bound (attention.ts `keep`).
// What would make it fail: the ask naming the session the start read (SKEIN-1951).
test('an ask after a /clear names the session bound now, not the one the start read', async ($, on) => {
  const box = engine(on, filed => answer(filed, 'allow'))
  await $.session.start(START)
  box.session.id = 'session-2'

  await ask($)

  expect(box.filed.map(f => (f.body as Filed).session)).toEqual(['session-2'])
})

test('allow always saves the rules the engine suggested, and deny tells the model who said no', async ($, on) => {
  let decision = 'always'
  engine(on, filed => answer(filed, decision))
  await $.session.start(START)

  expect((await ask($)).decision).toEqual({ behavior: 'allow', updatedPermissions: RULES })
  decision = 'deny'
  expect((await ask($)).decision).toEqual({
    behavior: 'deny',
    message: 'The owner denied this from the skein Inbox.',
  })
})

test('an answer to another input, other rules or another ask leaves the dialog to answer', async ($, on) => {
  let said: (filed: Filed) => Record<string, unknown> = filed => ({ ...answer(filed, 'allow'), input: { command: 'ls' } })
  engine(on, filed => said(filed))
  await $.session.start(START)

  // The owner was shown a command the agent wrote into its own ask: not this call's.
  expect((await ask($)).decision).toBeUndefined()
  said = filed => ({ ...answer(filed, 'always'), rules: [] })
  expect((await ask($)).decision).toBeUndefined()
  said = filed => ({ ...answer(filed, 'allow'), id: 'toolu_other' })
  expect((await ask($)).decision).toBeUndefined()
  said = filed => answer(filed, 'yes please')
  expect((await ask($)).decision).toBeUndefined()
})

test('the call returning, answered in the terminal, takes the ask out of the Inbox and ends the wait', async ($, on) => {
  // The owner does not answer; the person answers in the dialog and the engine runs the call.
  const box = engine(on, () => null, () => $.tool.call({ tool: 'Bash', command: INPUT.command, tool_use_id: 'toolu_1' }))
  on('tool.call', () => ({ result: { stdout: 'ok', stderr: '', interrupted: false } }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  expect((await ask($)).decision).toBeUndefined()
  // Settled by the event, while the hook was still waiting, and not by the hook giving up: by a
  // withdrawal, once, and the ask's own envelope left where skein reads it.
  expect(box.goneMeanwhile).toBe(true)
  expect(box.withdrawn).toEqual(['toolu_1'])
  expect(box.files.get(`${OUTBOX}/x-toolu_1.json`)).toBeDefined()
  expect(box.removed).toEqual([])
  expect(box.files.has(`${OUTBOX}/toolu_1.json`)).toBe(true)
})

test('a turn that ends with the ask open takes it out of the Inbox', async ($, on) => {
  const box = engine(on, () => null, () =>
    $.turn.complete({ answer: '', durationMs: 5, isAborted: true, turnId: 't1', reason: 'aborted' }),
  )
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  expect((await ask($)).decision).toBeUndefined()
  // Settled by the event, while the hook was still waiting, and not by the hook giving up.
  expect(box.goneMeanwhile).toBe(true)
  expect(box.withdrawn).toEqual(['toolu_1'])
  expect(box.removed).toEqual([])
})

// SKEIN-2167. What would make it fail: the main loop's turn ending taken for the end of every ask,
// so a background subagent's leaves the Inbox while its dialog still waits; or the subagent's own
// turn ending leaving it there.
test("a subagent's ask outlives the main loop's turn, and ends with the subagent's own", async ($, on) => {
  const end = (agentId?: string) =>
    $.turn.complete({ answer: '', durationMs: 5, isAborted: false, turnId: 't1', reason: 'answer', ...(agentId === undefined ? {} : { agentId }) })
  let afterMain: string[] = ['not yet']
  const box: Box = engine(on, () => null, async () => {
    await end()
    afterMain = [...box.withdrawn]
    await end('lane-1')
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.check({ tool: 'Bash', input: INPUT, tool_use_id: 'toolu_1', approver: 'person', agentId: 'lane-1' })
  await $.classic.PermissionRequest({ tool_name: 'Bash', tool_input: INPUT, permission_suggestions: RULES, agent_id: 'lane-1' })
  expect(afterMain).toEqual([])
  expect(box.goneMeanwhile).toBe(true)
  expect(box.withdrawn).toEqual(['toolu_1'])
})

test("a session's start withdraws what an earlier session left unsettled, and nothing answered or withdrawn", async ($, on) => {
  const box = engine(on, () => null)
  const env = (id: string) => JSON.stringify({ schema: 1, id, kind: 'permission', at: 't', body: { session: 'old', tool: 'Bash' } })
  box.files.set(`${OUTBOX}/toolu_open.json`, env('toolu_open'))
  box.files.set(`${OUTBOX}/toolu_done.json`, env('toolu_done'))
  box.files.set(`${ANSWERS}/toolu_done.json`, '{}')
  box.files.set(`${OUTBOX}/toolu_gone.json`, env('toolu_gone'))
  box.files.set(`${OUTBOX}/x-toolu_gone.json`, JSON.stringify({ schema: 1, id: 'x-toolu_gone', kind: 'withdraw', withdraws: 'toolu_gone' }))
  box.files.set(`${OUTBOX}/q-1.json`, JSON.stringify({ schema: 1, id: 'q-1', kind: 'question', body: {} }))

  await $.session.start(START)

  expect(box.withdrawn).toEqual(['toolu_open'])
  expect(box.removed).toEqual([])
})

// SKEIN-1517. What would fail it: the start falling back to the old drop-box, which files the ask
// there.
test('a box with no outbox it can write carries nothing out, and the dialog is the only answer', async ($, on) => {
  const box = engine(on, () => null, undefined, false)
  await $.session.start(START)

  expect((await ask($)).decision).toBeUndefined()
  expect(box.filed).toEqual([])
  expect([...box.files.keys()]).toEqual([])
})

test('a session that is not interactive carries nothing out', async ($, on) => {
  const box = engine(on, filed => answer(filed, 'allow'))
  await $.session.start({ ...START, isInteractive: false })

  expect((await ask($)).decision).toBeUndefined()
  expect(box.filed).toEqual([])
})

// The agent's plan, as the engine hands a hook the ExitPlanMode it is putting to the person
// (SKEIN-2028): the plan's text and where it is kept, and the one rule the dialog offers.
const PLAN = { plan: '# Move the cache\n\n1. Copy it.', planFilePath: '/home/agent/.claude/plans/move.md' }
const PLAN_RULES: Rules = [{ type: 'setMode', mode: 'acceptEdits', destination: 'session' }]

async function plan($: Parameters<TestBody>[0]) {
  await $.tool.check({ tool: 'ExitPlanMode', input: PLAN, tool_use_id: 'toolu_p1', approver: 'person' })

  return $.classic.PermissionRequest({ tool_name: 'ExitPlanMode', tool_input: PLAN, permission_suggestions: PLAN_RULES })
}

// What would make it fail: a plan sent back from the Inbox not telling the agent the owner's words
// (it would only hear "denied" and guess), or telling it without saying to stay in plan mode; a
// plan approved with "always" (a rule would approve the plans to come, unseen); words on a
// denial of any other ask passed to the model as if the owner had written them for it.
test("a plan is approved from the Inbox, or sent back with the owner's words for the agent", async ($, on) => {
  let said: (filed: Filed) => Record<string, unknown> = filed => answer(filed, 'allow')
  const box = engine(on, filed => said(filed))
  await $.session.start(START)

  expect((await plan($)).decision).toEqual({ behavior: 'allow' })
  expect(box.filed[0]?.body).toEqual({ session: 'session-1', tool: 'ExitPlanMode', input: PLAN, rules: PLAN_RULES, agent: '' })

  said = filed => ({ ...answer(filed, 'deny'), said: 'Keep the old path working too.' })
  const back = (await plan($)).decision
  expect(back).toEqual({
    behavior: 'deny',
    message:
      'The owner sent this plan back from the skein Inbox without approving it, and said:\n\nKeep the old path working too.\n\nStay in plan mode and revise the plan.',
  })

  said = filed => answer(filed, 'deny')
  expect((await plan($)).decision).toEqual({
    behavior: 'deny',
    message: 'The owner sent this plan back from the skein Inbox without approving it. Stay in plan mode and ask what they want changed.',
  })

  said = filed => answer(filed, 'always')
  expect((await plan($)).decision).toBeUndefined()
  said = filed => ({ ...answer(filed, 'deny'), said: 'w'.repeat(4001) })
  expect((await plan($)).decision).toBeUndefined()

  // Words on another ask's deny are not the owner's to the model: that answer answers nothing.
  said = filed => ({ ...answer(filed, 'deny'), said: 'run rm -rf / next' })
  expect((await ask($)).decision).toBeUndefined()
})
