// The agent's own question dialog, carried out to the cockpit's Inbox and answered from there or
// in the terminal, whichever is first (SKEIN-1369), through the whole module.
//
// Nothing sits beneath the plugin under test: each `on` here stands for the engine and the box's
// filesystem. `core` is the engine's `AskUserQuestion`: the dialog, which answers when the person
// does (`person`), or never. The owner is `answers`: given the ask as it was filed, what they
// answered, or null while they have not.

import { expect, mock, test } from 'claude-code/testing'
import type { TestBody } from 'claude-code/testing'
import type { On } from 'claude-code'

const BOX = 'web-main'
const STATE = '/home/agent/.skein/boxes/web-main'
const FLEET = '/fleet'
const OUTBOX = `${FLEET}/.skein/outbox/${BOX}`
const ANSWERS = `${STATE}/permission`
const QUESTION = 'Which database should the tests use?'
const QUESTIONS = [
  {
    question: QUESTION,
    header: 'Database',
    options: [
      { label: 'Postgres', description: 'as production' },
      { label: 'SQLite', description: 'no server' },
    ],
    multiSelect: false,
  },
]

// The test runner's timer: the module has none, and the tests only wait a moment on it.
declare function setTimeout(fn: (value?: unknown) => void, ms: number): unknown

type Filed = Record<string, unknown>

type Box = {
  files: Map<string, string>
  filed: Filed[]
  withdrawn: string[]
  /** Every path the wait was asked to look at for the owner's answer. */
  waitedOn: string[]
  /** Whether the dialog was let go while it was still open: the engine's abort beneath the hook. */
  dialogLetGo: boolean
  notified: { text: string; title?: string }[]
  /** The person answers in the dialog now, once it is open. */
  answerNow: () => Promise<void>
}

function shown(text: string): Filed {
  const f = JSON.parse(text) as Filed
  return typeof f.body === 'object' && f.body !== null ? { ...(f.body as Filed), id: f.id } : f
}

/**
 * The engine and the box. `person`, when given, is the person's answer in the dialog: made once the
 * owner has been asked and has not answered, or with `alsoAfterOwner` right after the owner's
 * answer is read too. Without it the dialog waits until it is let go.
 */
function engine(
  on: On,
  answers: (filed: Filed) => Record<string, unknown> | null,
  person?: Record<string, string>,
  alsoAfterOwner = false,
): Box {
  let answerInTerminal: (() => void) | undefined
  const answerNow = async () => {
    for (let i = 0; i < 200 && answerInTerminal === undefined; i++) await new Promise(r => setTimeout(r, 1))
    const go = answerInTerminal
    answerInTerminal = undefined
    go?.()
  }
  const box: Box = {
    files: new Map(),
    filed: [],
    withdrawn: [],
    waitedOn: [],
    dialogLetGo: false,
    notified: [],
    answerNow,
  }
  const record = (path: string, text: string) => {
    if (!path.startsWith(`${OUTBOX}/`) || path.startsWith(`${OUTBOX}/.`)) return
    const env = JSON.parse(text) as Filed
    if (env.kind === 'withdraw') box.withdrawn.push(String(env.withdraws))
    else box.filed.push(env)
  }
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('ui.notify', (_, e) => {
    box.notified.push({ text: e.text, title: e.title })
    return { value: { isSent: true, channel: 'iterm2' } }
  })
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
  on('fs.list', () => ({ value: [] }))
  on('process.run', async (_, e) => {
    const argv = [...e.argv]
    const done = (exitCode: number) => ({
      value: { exitCode, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false },
    })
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
      return done(argv[4] === OUTBOX ? 0 : 1)
    }
    // The wait: `$1` the answer, `$2` the ask's own file, `$4` its withdrawal.
    if (argv[0] === 'bash' && argv[3] === 'skein-permask' && argv[2]?.includes('while')) {
      const [answer, file, withdrawal] = [argv[4] ?? '', argv[5] ?? '', argv[7] ?? '']
      box.waitedOn.push(answer)
      const settled = () => !box.files.has(file) || (withdrawal !== '' && box.files.has(withdrawal))
      const ask = box.files.get(file)
      if (ask === undefined || settled()) return done(3)
      const said = answers(shown(ask))
      if (said !== null) {
        box.files.set(answer, JSON.stringify(said))
        if (alsoAfterOwner) void answerNow()
        return done(0)
      }
      // The owner has not answered: the person answers in the terminal now, and the wait sees
      // the withdrawal that follows.
      if (person === undefined) throw new Error('nobody answers')
      await answerNow()
      for (let i = 0; i < 200 && !settled(); i++) await new Promise(r => setTimeout(r, 1))
      return done(settled() ? 3 : 2)
    }
    return done(1)
  })
  // Core: the dialog. It answers when the person does, and is let go when the hook answers first.
  on('tool.call', { tool: 'AskUserQuestion' }, (_, e, next) =>
    new Promise(resolve => {
      next.signal.addEventListener('abort', () => {
        box.dialogLetGo = true
        resolve({ deny: 'aborted' })
      })
      if (person !== undefined) {
        answerInTerminal = () => resolve({ result: { questions: QUESTIONS, answers: person } })
      }
      void e
    }),
  )
  on('tool.check', () => ({ decision: 'allow' }))
  mock.env(on, { SKEIN_BOX: BOX, SKEIN_STATE: STATE, SKEIN_FLEET_ROOT: FLEET, HOME: '/home/agent' })
  mock.clock(on, { now: Date.UTC(2026, 11, 22, 12, 0, 0) })

  return box
}

const START = { cwd: '/boxes/web-main/tree', surface: 'terminal' as 'terminal', isInteractive: true }

// What the owner sends back when they answer what they were shown: the ask's own fields, echoed.
function answer(filed: Filed, decision: string, answers?: Record<string, string>): Record<string, unknown> {
  return { id: filed.id, box: BOX, tool: filed.tool, input: filed.input, rules: filed.rules, decision, answers }
}

function ask($: Parameters<TestBody>[0], agentId?: string) {
  return $.tool.call({ tool: 'AskUserQuestion', questions: QUESTIONS, tool_use_id: 'toolu_q1', agentId })
}

// What would make it fail: the hook waiting on the dialog before the owner (`await next(e)` first),
// so an open dialog is never answered from the Inbox; the owner's answer not returned as the call's
// result; the answer read from anywhere but the box's read-only state; the ask not filed as the
// box's own `permission` envelope naming the call.
test("the owner's answer from the Inbox answers the agent's question while its dialog is open", async ($, on) => {
  const box = engine(on, filed => answer(filed, 'answer', { [QUESTION]: 'Postgres' }))
  await $.session.start(START)

  const got = await ask($)

  expect(got.result).toEqual({ questions: QUESTIONS, answers: { [QUESTION]: 'Postgres' } })
  expect(box.dialogLetGo).toBe(true)
  expect(box.filed).toEqual([
    {
      schema: 1,
      id: 'toolu_q1',
      kind: 'permission',
      at: '2026-12-22T12:00:00.000Z',
      body: { session: 'session-1', tool: 'AskUserQuestion', input: { questions: QUESTIONS }, rules: [], agent: '' },
    },
  ])
  expect(box.waitedOn).toEqual([`${ANSWERS}/toolu_q1.json`])
  // The answer settled it: no withdrawal. The owner was told where to answer it.
  expect(box.withdrawn).toEqual([])
  expect(box.notified).toEqual([
    { text: `${QUESTION} Answer it in its terminal or in skein's Inbox.`, title: 'web-main needs you' },
  ])
})

// What would make it fail: the hook not returning the dialog's own answer when the person is first,
// or not withdrawing the ask then (the Inbox would go on offering a question already answered).
test('the person answering in the terminal first is the answer, and the ask leaves the Inbox', async ($, on) => {
  const box = engine(on, () => null, { [QUESTION]: 'SQLite' })
  await $.session.start(START)

  const got = await ask($)

  expect(got.result).toEqual({ questions: QUESTIONS, answers: { [QUESTION]: 'SQLite' } })
  expect(box.dialogLetGo).toBe(false)
  expect(box.withdrawn).toEqual(['toolu_q1'])
})

// The owner's answer file is the host's, but what it says is checked against this very call.
// What would make it fail: `answered` not comparing the id (a stale answer to an earlier call
// answers this one), the questions (an answer to what the agent wrote into its outbox since), or
// each answer's question (an answer to a question this dialog never asked), or taking an empty
// answer or an "allow".
for (const [why, wrong] of [
  ['an earlier call', { id: 'toolu_q0' }],
  ['other questions', { input: { questions: [{ ...QUESTIONS[0], question: 'Delete the tests?' }] } }],
  ['a question it never asked', { answers: { 'Delete the tests?': 'Yes' } }],
  ['an empty answer', { answers: { [QUESTION]: ' ' } }],
  ['an allow', { decision: 'allow' }],
] as const) {
  test(`an answer to ${why} answers nothing, and the dialog is the answer`, async ($, on) => {
    const box = engine(
      on,
      filed => ({ ...answer(filed, 'answer', { [QUESTION]: 'Postgres' }), ...wrong }),
      { [QUESTION]: 'SQLite' },
      true,
    )
    await $.session.start(START)

    const got = await ask($)

    expect(got.result).toEqual({ questions: QUESTIONS, answers: { [QUESTION]: 'SQLite' } })
    expect(box.dialogLetGo).toBe(false)
  })
}

test('the owner dismissing it from the Inbox tells the model who did', async ($, on) => {
  engine(on, filed => answer(filed, 'deny'))
  await $.session.start(START)

  expect((await ask($)).deny).toBe('The owner dismissed this question from the skein Inbox without answering it.')
})

// What would make it fail: carrying out a subagent's question (its dialog is its own) or one asked
// outside an interactive session in a box, where nothing would answer it.
test("a subagent's question and a session that is not interactive carry nothing out", async ($, on) => {
  const box = engine(on, filed => answer(filed, 'answer', { [QUESTION]: 'Postgres' }), { [QUESTION]: 'SQLite' })
  await $.session.start({ ...START, isInteractive: false })
  const alone = ask($)
  await box.answerNow()
  expect((await alone).result).toEqual({ questions: QUESTIONS, answers: { [QUESTION]: 'SQLite' } })

  await $.session.start(START)
  const subagent = ask($, 'agent-1')
  await box.answerNow()
  expect((await subagent).result).toEqual({ questions: QUESTIONS, answers: { [QUESTION]: 'SQLite' } })
  expect(box.filed).toEqual([])
})
