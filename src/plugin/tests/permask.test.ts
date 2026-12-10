// A permission prompt carried out to the cockpit's Inbox and answered from there (SKEIN-1592),
// through the whole module: the ask is filed in the box's own drop-box, the owner's answer is read
// from the host-written state directory, and only an answer to this very ask is applied.
//
// Nothing sits beneath the plugin under test: each `on` here stands for the engine and the box's
// filesystem. The owner is `answers`: given the ask as it was filed, what they answered, or null
// while they have not answered yet. An ask whose file is gone ends the wait, as the script's does.
// `meanwhile` is what else happens while the hook waits the first time (the call coming back, the
// turn ending), run inside that wait as the engine would run it beside the hook.

import { expect, mock, test } from 'claude-code/testing'
import type { TestBody } from 'claude-code/testing'
import type { On, PermissionRequestDecision } from 'claude-code'

const BOX = 'web-main'
const STATE = '/home/agent/.skein/boxes/web-main'
const FLEET = '/fleet'
const ASKS = `${FLEET}/.skein/asks/requests/${BOX}/permission`
const ANSWERS = `${STATE}/permission`

type Rules = NonNullable<Extract<PermissionRequestDecision, { behavior: 'allow' }>['updatedPermissions']>

const RULES: Rules = [
  { type: 'addRules', rules: [{ toolName: 'Bash', ruleContent: 'git push:*' }], behavior: 'allow', destination: 'localSettings' },
]

type Filed = Record<string, unknown>

type Box = {
  files: Map<string, string>
  /** Every ask filed, as written. */
  filed: Filed[]
  /** Every file removed. */
  removed: string[]
  /** Whether the ask's file was gone the moment `meanwhile` had happened, while the hook waited. */
  goneMeanwhile: boolean | null
  ran: string[][]
}

function engine(
  on: On,
  answers: (filed: Filed) => Record<string, unknown> | null,
  meanwhile?: () => Promise<unknown>,
): Box {
  let then = meanwhile
  const box: Box = { files: new Map(), filed: [], removed: [], ran: [], goneMeanwhile: null }
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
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
    if (e.path.startsWith(`${ASKS}/`)) box.filed.push(JSON.parse(e.text) as Filed)
    return { value: undefined }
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
    // The wait: `$1` the answer, `$2` the ask's own file.
    if (argv[0] === 'bash' && argv[3] === 'skein-permask' && argv[2]?.includes('while')) {
      const [answer, file] = [argv[4] ?? '', argv[5] ?? '']
      const ask = box.files.get(file)
      if (ask === undefined) return done(3)
      const said = answers(JSON.parse(ask) as Filed)
      if (said === null) {
        const happen = then
        then = undefined
        if (happen === undefined) throw new Error('the owner never answers and nothing else happens')
        await happen()
        box.goneMeanwhile = !box.files.has(file)
        return done(box.goneMeanwhile ? 3 : 2)
      }
      box.files.set(answer, JSON.stringify(said))
      return done(0)
    }
    // The drop-box made at the start; box-self.sh and every other helper say "not here".
    return done(argv[0] === 'bash' && argv[3] === 'skein-permask' ? 0 : 1)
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
      shape: 'permask-1',
      id: 'toolu_1',
      session: 'session-1',
      tool: 'Bash',
      input: INPUT,
      rules: RULES,
      agent: '',
      asked: '2026-12-10T12:00:00.000Z',
    },
  ])
  // Waited on where only the host writes, and the ask removed once answered.
  expect(box.ran.some(argv => argv[4] === `${ANSWERS}/toolu_1.json`)).toBe(true)
  expect(box.removed).toContain(`${ASKS}/toolu_1.json`)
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
  // Settled by the event, while the hook was still waiting, and not by the hook giving up.
  expect(box.goneMeanwhile).toBe(true)
  expect(box.removed).toContain(`${ASKS}/toolu_1.json`)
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
  expect(box.removed).toContain(`${ASKS}/toolu_1.json`)
})

test('a session that is not interactive carries nothing out', async ($, on) => {
  const box = engine(on, filed => answer(filed, 'allow'))
  await $.session.start({ ...START, isInteractive: false })

  expect((await ask($)).decision).toBeUndefined()
  expect(box.filed).toEqual([])
})
