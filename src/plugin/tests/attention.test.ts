// The attention signal, through the whole module: each event a box's person is needed on writes
// the state the cockpit reads (`signals::engine_signal` in skein's Rust), and nothing else does.
//
// Nothing sits beneath the plugin under test: each `on` here stands for the engine, the box's
// filesystem and `probe/box-self.sh` included. `writes` is every file the plugin wrote, in order.

import { expect, mock, test } from 'claude-code/testing'
import type { AgentInfo, On } from 'claude-code'
import type { MockClock } from 'claude-code/testing'

const MANIFEST = JSON.stringify({ name: 'skein', version: '9.8.7' })
const BOX = 'web-main'
const REPORTS = `/boxes/.skein/reports/${BOX}`
const FILE = `${REPORTS}/mod.json`

type Written = { path: string; signal: Record<string, unknown> }

type Box = {
  clock: MockClock
  /** The session's agents as the engine lists them; `null` is an engine that cannot say. `asked`
   * counts the askings, and the next one takes until `slow` is over. */
  agents: { list: AgentInfo[] | null; asked: number; slow?: Promise<void> }
  /** The session `$.session.id()` answers: a /clear moves it with no start. */
  session: { id: string }
  writes: Written[]
  ran: (readonly string[])[]
  /** The last signal written to the box's file, parsed. */
  last: () => Record<string, unknown>
  /** The states written, in order. */
  states: () => unknown[]
}

// An engine and a box: the manifest, the helper's answer (`where`, or a refusal), and a record of
// what was written. `null` for `where` is a session that is not in a box skein knows.
function engine(
  on: On,
  where: string | null = `${BOX}\n${REPORTS}\n`,
  clockOf: (on: On) => MockClock = on => mock.clock(on, { now: NOON }),
): Box {
  const writes: Written[] = []
  const ran: (readonly string[])[] = []
  const agents: Box['agents'] = { list: [], asked: 0 }
  on('agent.list', async () => {
    agents.asked += 1
    const { slow } = agents
    agents.slow = undefined
    await slow
    if (agents.list === null) throw new Error('the engine cannot list its agents')

    return { value: agents.list }
  })
  // No settings hook beneath the stop either.
  on('classic.Stop', () => ({}))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  const session: Box['session'] = { id: 'session-1' }
  on('session.id', () => ({ value: session.id }))
  on('fs.read', () => ({ value: MANIFEST }))
  on('fs.write', (_, e) => {
    writes.push({ path: e.path, signal: JSON.parse(e.text) as Record<string, unknown> })
    return { value: undefined }
  })
  on('process.run', (_, e) => {
    ran.push(e.argv)
    return {
      value: {
        exitCode: where === null ? 1 : 0,
        stdout: where ?? '',
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))
  on('session.measure', (_, e) => ({ changed: e.changed }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  // No settings hook beneath: the notification goes on with nothing added.
  on('classic.Notification', () => ({}))
  mock.env(on, { SKEIN_BOX: BOX })
  const clock = clockOf(on)
  const last = () => {
    const w = writes.at(-1)
    if (w === undefined) throw new Error('nothing was written')
    return w.signal
  }

  return { clock, agents, session, writes, ran, last, states: () => writes.map(w => w.signal.state) }
}

const NOON = Date.UTC(2026, 9, 30, 12, 0, 0)

const START = { cwd: '/boxes/web-main/tree', surface: 'terminal', isInteractive: true } as const

// The notification the engine raises as the permission dialog opens in front of the person.
const SHOWN = {
  message: 'Claude needs your permission to use Bash',
  notification_type: 'permission_prompt',
} as const

const TURN_END = { answer: '', durationMs: 5, isAborted: false, turnId: 't1' } as const

test('an interactive session in a box says it is at the prompt, with the mod\'s version', async ($, on) => {
  const box = engine(on)

  await $.session.start(START)

  // The one answer to "which store, which box" is box-self.sh's, so the plugin asks it.
  expect(box.ran.length).toBe(1)
  expect(box.ran[0]?.[0]).toBe('bash')
  expect(String(box.ran[0]?.[4]).endsWith('/probe/box-self.sh')).toBe(true)
  expect(box.ran[0]?.[5]).toBe('/boxes/web-main/tree')
  expect(box.writes.map(w => w.path)).toEqual([FILE])
  expect(box.last()).toEqual({
    box: BOX,
    from: 'mod',
    shape: 'attention-1',
    version: '9.8.7',
    session: 'session-1',
    // No turn has run: the person is at the prompt, and the cockpit reads that as waiting.
    state: 'waiting',
    at: '2026-10-30T12:00:00.000Z',
    seen: '2026-10-30T12:00:00.000Z',
    detail: '',
    stop: '',
    prompt: '',
    limit: null,
    // The facts an unattended restart is decided on: nothing runs, nothing is asked.
    turn: { complete: true, asks: 0, subagents: 0 },
    watchers: [],
    // No used-up limit holds a message.
    mail: null,
    // Which heartbeat the file beats on: the one this start began.
    heart: { since: '2026-10-30T12:00:00.000Z', by: 'session.start', why: '', arms: 1 },
  })
})

// What would make it fail: `onTurnStart` not carrying `e.text` into the signal (the cockpit's row
// for a box at work then has no words for the work, now that it does not read the terminal's
// title), the whole prompt written instead of its first line, or a subagent's prompt taking the
// place of the box's.
test('a turn says what it was started with: the first line of its prompt, cut to one row', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  expect(box.last().prompt).toBe('')

  await $.turn.start({ text: '\n  fix   the flaky\tboard test \nand then the rest of it', turnId: 't1' })
  expect(box.last().state).toBe('working')
  expect(box.last().prompt).toBe('fix the flaky board test')

  // A subagent's turn is not the box's: the box is still on what its person asked.
  await $.turn.start({ text: 'search the tests directory', turnId: 's1', agentId: 'a1' })
  expect(box.last().prompt).toBe('fix the flaky board test')

  // Kept through the heartbeat and the turn's end, and replaced by the next turn's.
  await box.clock.advance(30_000)
  expect(box.last().prompt).toBe('fix the flaky board test')
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  expect(box.last().prompt).toBe('fix the flaky board test')
  await $.turn.start({ text: 'x'.repeat(500), turnId: 't2' })
  expect(box.last().prompt).toBe(`${'x'.repeat(120)}…`)
})

// What would make it fail: the notice's first line, `<task-notification>`, written as what the box
// is working on; its turn not read as working; or words of the person's that name the tag not
// taken as theirs.
test('a turn begun by a finished subagent keeps the words the person began with', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'fix the flaky board test', turnId: 't1' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })

  const notice = '<task-notification>\n<task-id>a1</task-id>\n<status>completed</status>\n</task-notification>'
  await $.turn.start({ text: notice, turnId: 't2' })
  expect(box.last().state).toBe('working')
  expect(box.last().prompt).toBe('fix the flaky board test')

  await $.turn.start({ text: '<task-notification> is shown on the board, why?', turnId: 't3' })
  expect(box.last().prompt).toBe('<task-notification> is shown on the board, why?')
})

// What would make it fail: such a message's first line written as what the box is working on; its
// turn not read as working; or words of the person's that only begin like one not taken as theirs.
test('a turn begun by a plugin or another agent keeps the words the person began with', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  const others = [
    '<agent-message from="a1">\nthe hinge squeaks\n</agent-message>',
    '<cross-session-message from="b2" from-name="next door">\nthe hinge squeaks\n</cross-session-message>',
    'The skein plugin sent a message:\nCI finished\n\nThis is how Claude Code surfaces a prompt a plugin submits between turns — it starts this turn in the user\'s place. Address the message above.',
  ]
  for (const text of others) {
    await $.turn.start({ text: 'fix the flaky board test', turnId: 't1' })
    await $.turn.complete({ ...TURN_END, reason: 'answer' })
    await $.turn.start({ text, turnId: 't2' })
    expect(box.last().state).toBe('working')
    expect(box.last().prompt).toBe('fix the flaky board test')
  }

  const theirs = ['<agent-message from="a1"> is on the board, why?', 'The skein plugin sent a message: what was it?']
  for (const text of theirs) {
    await $.turn.start({ text, turnId: 't3' })
    expect(box.last().prompt).toBe(text)
  }
})

test('a session that is not interactive writes nothing: one writer per box', async ($, on) => {
  const box = engine(on)

  await $.session.start({ ...START, isInteractive: false })
  await $.turn.start({ text: 'hi', turnId: 't1' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })

  expect(box.ran.length).toBe(0)
  expect(box.writes.length).toBe(0)
})

test('a session outside a box skein knows writes nothing', async ($, on) => {
  const box = engine(on, null)

  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  expect(box.writes.length).toBe(0)
})

test('a turn is working, and its end says why it ended', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)

  await $.turn.start({ text: 'hi', turnId: 't1' })
  expect(box.last().state).toBe('working')

  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  expect(box.last().state).toBe('waiting')
  expect(box.last().stop).toBe('answer')

  await $.turn.start({ text: 'again', turnId: 't2' })
  await $.turn.complete({ ...TURN_END, turnId: 't2', isAborted: true, reason: 'aborted' })
  expect(box.last().state).toBe('interrupted')
  expect(box.last().stop).toBe('aborted')

  await $.turn.complete({ ...TURN_END, turnId: 't3', reason: 'error' })
  expect(box.last().state).toBe('error')

  await $.turn.complete({
    ...TURN_END,
    turnId: 't4',
    reason: 'refusal',
    refusal: { category: null, explanation: null },
  })
  expect(box.last().state).toBe('refused')
  expect(box.last().stop).toBe('refusal')
})

test("a subagent's turn is not the box's turn", async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  const before = box.writes.length

  await $.turn.start({ text: 'sub', turnId: 's1', agentId: 'a1' })
  await $.turn.complete({ ...TURN_END, turnId: 's1', agentId: 'a1', reason: 'answer' })

  expect(box.writes.length).toBe(before)
  expect(box.last().state).toBe('working')
})

test('a permission wait is written when its dialog opens, not when the verdict asks', async ($, on) => {
  const box = engine(on)
  on('tool.check', () => ({ decision: 'ask', reason: 'not allowed yet' }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  const verdict = await $.tool.check({
    tool: 'Bash',
    input: { command: 'rm -rf build' },
    tool_use_id: 'u1',
    approver: 'person',
  })

  // Handed up unchanged, and not yet the person's: a classifier may still settle it.
  expect(verdict.decision).toBe('ask')
  expect(verdict.reason).toBe('not allowed yet')
  expect(box.states()).toEqual(['waiting', 'working'])

  await $.classic.Notification(SHOWN)
  expect(box.last().state).toBe('permission')
  expect(box.last().detail).toBe('Bash')
})

test('an ask that auto mode settles before any dialog opens never reads as a wait', async ($, on) => {
  const box = engine(on)
  // The person's check asks; the mode settles it (here, as a background loop does) and the tool
  // runs with no dialog, so no permission notification is raised.
  on('tool.check', (_, e) => ({ decision: e.approver === 'person' ? 'ask' : 'allow' }))
  on('tool.call', async (_, e) => {
    await $.tool.check({
      tool: 'Bash',
      input: { command: 'make' },
      tool_use_id: e.tool_use_id,
      approver: 'person',
    })
    return { result: { stdout: 'ok', stderr: '', interrupted: false } }
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.call({ tool: 'Bash', command: 'make' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })

  expect(box.states()).toEqual(['waiting', 'working', 'waiting'])
})

test('a dialog shown with no ask remembered is still a wait, settled by the next call back', async ($, on) => {
  const box = engine(on)
  on('tool.call', () => ({ result: { stdout: 'ok', stderr: '', interrupted: false } }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.classic.Notification(SHOWN)
  expect(box.last().state).toBe('permission')
  expect(box.last().detail).toBe('')

  await $.tool.call({ tool: 'Bash', command: 'make' })
  expect(box.last().state).toBe('working')
})

test('an ask nobody but a host answers, or an allow, is not a wait on the person', async ($, on) => {
  const box = engine(on)
  let decision: 'ask' | 'allow' = 'ask'
  on('tool.check', () => ({ decision }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.check({ tool: 'Bash', input: { command: 'ls' }, tool_use_id: 'u1', approver: 'host' })
  await $.tool.check({ tool: 'Bash', input: { command: 'ls' }, tool_use_id: 'u2' })
  decision = 'allow'
  await $.tool.check({ tool: 'Bash', input: { command: 'ls' }, tool_use_id: 'u3', approver: 'person' })

  expect(box.states()).toEqual(['waiting', 'working'])
})

test('a permission wait ends when the call it asked about returns', async ($, on) => {
  const box = engine(on)
  // The kit raises a check of its own for the call, as a background loop does, with nobody to ask:
  // an ask there would refuse the call before it ran. Only the person's check asks.
  on('tool.check', (_, e) => ({ decision: e.approver === 'person' ? 'ask' : 'allow' }))
  // Core, for the call: the person is asked (the check, as a session raises it inside the call),
  // then the tool runs.
  on('tool.call', async (_, e) => {
    await $.tool.check({
      tool: 'Bash',
      input: { command: 'make' },
      tool_use_id: e.tool_use_id,
      approver: 'person',
    })
    await $.classic.Notification(SHOWN)
    return { result: { stdout: 'ok', stderr: '', interrupted: false } }
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.call({ tool: 'Bash', command: 'make' })

  expect(box.states()).toEqual(['waiting', 'working', 'permission', 'working'])
  expect(box.writes[2]?.signal.detail).toBe('Bash')
})

test('an AskUserQuestion is a question while it is open, and working once answered', async ($, on) => {
  const box = engine(on)
  let during: unknown = null
  on('tool.call', { tool: 'AskUserQuestion' }, () => {
    during = box.last().state
    return { result: { answers: {} } }
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.call({
    tool: 'AskUserQuestion',
    questions: [
      {
        question: 'Which one?',
        header: 'Pick',
        options: [
          { label: 'a', description: 'the first' },
          { label: 'b', description: 'the second' },
        ],
        multiSelect: false,
      },
    ],
  })

  expect(during).toBe('question')
  expect(box.last().state).toBe('working')
})

// What would make it fail: the form's notification not matched, as it was not (the box read
// `working` until somebody answered a form nobody was told of); one of the two that say it was
// answered left out; or any tool's return taken for the form's.
test("an MCP server's form is a question until it is answered or the call that held it returns", async ($, on) => {
  const box = engine(on)
  on('tool.call', () => ({ result: { content: [] }, text: '' }))
  const form = { message: 'Claude Code needs your input', notification_type: 'elicitation_dialog' }
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  for (const answered of ['elicitation_response', 'elicitation_complete']) {
    await $.classic.Notification(form)
    expect(box.last().state).toBe('question')
    expect(box.last().turn).toEqual({ complete: false, asks: 1, subagents: 0 })
    await $.classic.Notification({ message: 'answered', notification_type: answered })
    expect(box.last().state).toBe('working')
  }

  await $.classic.Notification(form)
  await $.tool.call({ tool: 'Bash', input: { command: 'true' }, tool_use_id: 'u1' } as never)
  expect(box.last().state).toBe('question')
  await $.tool.call({ tool: 'mcp__forms__book', input: {}, tool_use_id: 'u2' } as never)
  expect(box.last().state).toBe('working')

  // Told of an answer with no form open: a turn that is over stays over.
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  await $.classic.Notification({ message: 'answered', notification_type: 'elicitation_response' })
  expect(box.last().state).toBe('waiting')
})

test('a rate-limit window crossing a mark is written once, and again after it resets', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  const measure = (percentUsed: number) =>
    $.session.measure({
      context: { window: 200000 },
      rateLimits: [{ kind: 'five_hour', percentUsed, resetsAt: '2026-10-30T15:00:00Z' }],
      changed: ['rateLimits'],
    })

  await measure(40)
  expect(box.writes.length).toBe(1)

  await measure(91)
  expect(box.last().limit).toEqual({
    kind: 'five_hour',
    mark: 90,
    percentUsed: 91,
    resetsAt: '2026-10-30T15:00:00Z',
  })
  expect(box.last().state).toBe('waiting')
  const crossed = box.writes.length

  await measure(93)
  expect(box.writes.length).toBe(crossed)

  // The window reset: below every mark, so the next crossing is news again.
  await measure(5)
  await measure(80)
  expect(box.last().limit).toEqual({
    kind: 'five_hour',
    mark: 75,
    percentUsed: 80,
    resetsAt: '2026-10-30T15:00:00Z',
  })
})

test('the heartbeat rewrites the file with a new seen and the same state', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  const settled = box.writes.length

  await box.clock.advance(30_000)

  expect(box.writes.length).toBe(settled + 1)
  expect(box.last().state).toBe('waiting')
  expect(box.last().at).toBe('2026-10-30T12:00:00.000Z')
  expect(box.last().seen).toBe('2026-10-30T12:00:30.000Z')
})

// One of the session's agents, as `$.agent.list()` gives it, at `status`.
function agent(id: string, status: AgentInfo['status']): AgentInfo {
  return {
    id,
    description: 'look into it',
    type: 'general-purpose',
    status,
    kind: 'local_agent',
    taskStatus: status === 'completed' ? 'completed' : 'running',
    label: 'look into it',
    startTime: NOON,
    cwd: '/boxes/web-main/tree',
    tokenCount: 0,
  } as AgentInfo
}

test('a subagent still running after the turn ended is said, and so is its end, by the next beat', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  expect(box.last().turn).toEqual({ complete: false, asks: 0, subagents: 0 })

  // The main loop answers while an agent it sent to the background works on: the state reads
  // waiting, and only the count says the box is not idle.
  box.agents.list = [agent('a1', 'running'), agent('a2', 'completed'), agent('a3', 'idle')]
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  expect(box.last().state).toBe('waiting')
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: 1 })

  // It ends with no event of the main loop's: the heartbeat asks again.
  box.agents.list = [agent('a1', 'completed'), agent('a2', 'completed'), agent('a3', 'idle')]
  await box.clock.advance(30_000)
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: 0 })
})

test('an agent held or not yet started counts as running, and an engine that cannot list is not read as none', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)

  box.agents.list = [agent('a1', 'waiting'), agent('a2', 'pending'), agent('a3', 'failed'), agent('a4', 'killed')]
  await box.clock.advance(30_000)
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: 2 })

  box.agents.list = null
  await box.clock.advance(30_000)
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: null })
})

test('a question or a permission prompt is an open ask, and the turn is not over', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.classic.Notification(SHOWN)

  expect(box.last().state).toBe('permission')
  expect(box.last().turn).toEqual({ complete: false, asks: 1, subagents: 0 })
})

test('what the engine holds in the background at a stop is written: watchers named, workflows counted as work', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  const settled = box.writes.length

  await $.classic.Stop({
    stop_hook_active: false,
    background_tasks: [
      { id: 'b1', type: 'shell', status: 'running', description: 'the dev server', command: 'npm run dev\n-- --port 4174' },
      { id: 'b2', type: 'monitor', status: 'running', description: 'errors in the log' },
      { id: 'b3', type: 'subagent', status: 'running', description: 'look into it', agent_type: 'Explore' },
      { id: 'b4', type: 'workflow', status: 'running', description: 'review', name: 'review' },
    ],
  } as never)

  expect(box.writes.length).toBe(settled + 1)
  // A shell by its command, on one line; a monitor by its description. The subagent is counted
  // live from the engine's list (none here), and the workflow, which that list leaves out, here.
  expect(box.last().watchers).toEqual([
    { kind: 'shell', what: 'npm run dev -- --port 4174' },
    { kind: 'monitor', what: 'errors in the log' },
  ])
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: 1 })

  // The same again writes nothing; a stop with nothing in flight clears both.
  await $.classic.Stop({ stop_hook_active: false, background_tasks: [
    { id: 'b1', type: 'shell', status: 'running', description: 'the dev server', command: 'npm run dev\n-- --port 4174' },
    { id: 'b2', type: 'monitor', status: 'running', description: 'errors in the log' },
    { id: 'b3', type: 'subagent', status: 'running', description: 'look into it', agent_type: 'Explore' },
    { id: 'b4', type: 'workflow', status: 'running', description: 'review', name: 'review' },
  ] } as never)
  expect(box.writes.length).toBe(settled + 1)
  await $.classic.Stop({ stop_hook_active: false, background_tasks: [] } as never)
  expect(box.last().watchers).toEqual([])
  expect(box.last().turn).toEqual({ complete: true, asks: 0, subagents: 0 })
})

test('a /clear leaves the person at a prompt, and any other end is the end', async ($, on) => {
  const box = engine(on)
  const resume = { sessionId: 'session-1', command: 'claude --resume session-1' }
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.session.end({ reason: 'clear', sessionId: 'session-1', resume } as never)
  expect(box.last().state).toBe('waiting')
  expect(box.last().detail).toBe('clear')

  await $.session.end({ reason: 'prompt_input_exit', sessionId: 'session-1', resume } as never)
  expect(box.last().state).toBe('ended')
  expect(box.last().detail).toBe('prompt_input_exit')
})

// A /clear as the engine does it: the process goes on, `$.session.id()` answers another session,
// and no `session.start` follows (the types' `SessionEndInput`). Every ask the box files is stamped
// with the session this file names, and the host marks an answer late once it names another, so
// the file must follow the swap (SKEIN-1951).
//
// What would make it fail: `keep` not reading the session bound now, so the file names the session
// the start read for as long as the process lives.
test('a /clear moves the file to the session it binds, with no start', async ($, on) => {
  const box = engine(on)
  const resume = { sessionId: 'session-1', command: 'claude --resume session-1' }
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  expect(box.last().session).toBe('session-1')

  box.session.id = 'session-2'
  await $.session.end({ reason: 'clear', sessionId: 'session-1', resume } as never)
  expect(box.last().session).toBe('session-2')
  expect(box.last().state).toBe('waiting')

  await $.turn.start({ text: 'again', turnId: 't2' })
  expect(box.last().session).toBe('session-2')
  expect(box.last().state).toBe('working')
})

// skein's own asks (SKEIN-1402): the tracker's `held` at a start is a query and then a call the
// module makes itself, and neither is the box's person being asked anything.

const HELD = 'mcp__plugin_sync_sync__held'

test('a permission query, with no call behind it, is not remembered as the ask a dialog names', async ($, on) => {
  const box = engine(on)
  on('tool.check', () => ({ decision: 'ask' }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.tool.check({ tool: HELD, input: {}, approver: 'person' })
  await $.classic.Notification(SHOWN)

  expect(box.last().state).toBe('permission')
  expect(box.last().detail).toBe('')
})

test("the module's own tool call does not settle a permission wait", async ($, on) => {
  const box = engine(on)
  const listed: string[] = []
  const called: string[] = []
  on('tool.list', () => ({ value: listed.map(name => ({ name, description: '', mcp: true })) }))
  on('tool.check', () => ({ decision: 'allow' }))
  on('tool.call', (_, e) => {
    called.push(String(e.tool))
    const text = '{"leases":[]}'
    return { result: { content: [{ type: 'text', text }] }, text }
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  await $.classic.Notification(SHOWN)
  expect(box.last().state).toBe('permission')

  // A fresh load of the module (a reload: a second start, here one that writes no signal) finds
  // the tracker listed and asks it, while the dialog is still open.
  listed.push(HELD)
  await $.session.start({ ...START, isInteractive: false })

  expect(called).toEqual([HELD])
  expect(box.last().state).toBe('permission')
})

// Compaction (SKEIN-1580): the box cannot take a prompt while it runs, so the cockpit is told.

const LONG = [{ role: 'user' as const, text: 'long', toolUses: [] }]

test('a compaction is compacting while it runs, and the state it interrupted comes back', async ($, on) => {
  const box = engine(on)
  let during: unknown = null
  on('session.compact', () => {
    during = box.last().state
    return { messages: [{ role: 'user', text: 'summary', toolUses: [] }] }
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  const entered = box.last().at

  // The engine at its threshold, mid-turn.
  await box.clock.advance(5_000)
  await $.session.compact({ trigger: 'auto', messages: LONG })
  expect(during).toBe('compacting')
  expect(box.last().state).toBe('working')
  expect(box.last().at).toBe(entered)

  // A person's `/compact` between turns: at the prompt again afterwards.
  await $.turn.complete({ ...TURN_END, reason: 'answer' })
  await $.session.compact({ trigger: 'manual', messages: LONG })
  expect(during).toBe('compacting')
  expect(box.last().state).toBe('waiting')
})

test('a compaction that fails still gives the state back', async ($, on) => {
  const box = engine(on)
  on('session.compact', () => {
    throw new Error('the summarizer failed')
  })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.session.compact({ trigger: 'auto', messages: LONG }).catch(() => undefined)

  expect(box.states()).toEqual(['waiting', 'working', 'compacting', 'working'])
})

test("a precompute, or a subagent's own compaction, is not the box compacting", async ($, on) => {
  const box = engine(on)
  on('session.compact', () => ({ messages: [{ role: 'user', text: 'summary', toolUses: [] }] }))
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  await $.session.compact({ trigger: 'precompute', messages: LONG })
  await $.session.compact({ trigger: 'auto', agentId: 'a1', messages: LONG })

  expect(box.states()).toEqual(['waiting', 'working'])
})

// The heartbeat that stopped while the session went on (SKEIN-1677). On the live fleet one box's
// file was written at each turn's start and never between: `seen` equal to `at` and minutes old,
// while the box worked. Three ways the code got there, each with the atom still held and so each
// change still written; every one of them is healed by the next event of the session.

/** Every beat written across `ms` of quiet, as the age of the file at each 30 s: all under 90 s. */
async function quiet(box: Box, ms: number): Promise<void> {
  for (let passed = 0; passed < ms; passed += 30_000) {
    await box.clock.advance(30_000)
    const age = box.clock.now() - Date.parse(String(box.last().seen))
    if (age > 60_000) throw new Error(`the file is ${age / 1000}s old, ${passed / 1000 + 30}s in`)
  }
}

// A clock whose intervals can be lost, which `mock.clock` cannot say: the engine ends an interval
// at a refused period (`$.clock.every`'s doc) and drops every one of an environment at a reload.
// Each `clock.every` dispatch is one period, held until the clock passes it; `drop` refuses every
// period held, once, so the plugin's timers end with no `session.start` to start them again.
function losing(on: On): { clock: MockClock; drop: () => void } {
  type Held = { due: number; pass: () => void; refuse: () => void }
  let now = NOON
  let held: Held[] = []
  // The test runner's own timer, which the kit's types leave out: a turn of the real event loop,
  // for the dispatches a resolved period sets going.
  const later = (globalThis as unknown as { setTimeout: (fn: () => void, ms: number) => void }).setTimeout
  const settle = async (): Promise<void> => {
    for (let turn = 0; turn < 20; turn += 1) await new Promise<void>(done => later(done, 0))
  }
  on('clock.now', () => ({ value: now }))
  on(
    'clock.every',
    (_, e) =>
      new Promise<{ value: undefined }>((pass, refuse) => {
        held.push({ due: now + e.ms, pass: () => pass({ value: undefined }), refuse: () => refuse(new Error('the interval is gone')) })
      }),
  )
  const set = async (to: number): Promise<void> => {
    for (;;) {
      const next = held.filter(w => w.due <= to).sort((a, b) => a.due - b.due)[0]
      if (next === undefined) break
      held = held.filter(w => w !== next)
      now = next.due
      next.pass()
      await settle()
    }
    now = to
    await settle()
  }
  const clock: MockClock = {
    now: () => now,
    advance: ms => set(now + ms),
    set,
    settle,
    sleep: () => Promise.reject(new Error('not held by this clock')),
  }

  return {
    clock,
    drop: () => {
      for (const w of held) w.refuse()
      held = []
    },
  }
}

// What would make it fail: `keep` not called from `onTurnStart` (the heartbeat armed in `onStart`
// alone, as it was), or `keep` reading only `heartbeat === null` and not how long ago it ticked.
test('a heartbeat whose timer the engine dropped is started again by the next event', async ($, on) => {
  const lossy = losing(on)
  const box = engine(on, undefined, () => lossy.clock)
  await $.session.start(START)
  await quiet(box, 120_000)

  lossy.drop()
  await box.clock.advance(120_000)
  // Nothing beats: the timer is gone, and no event has come.
  expect(box.last().seen).toBe('2026-10-30T12:02:00.000Z')

  await $.turn.start({ text: 'a long turn', turnId: 't1' })
  expect(box.last().state).toBe('working')
  await quiet(box, 300_000)
  expect(box.last().state).toBe('working')
  expect(box.last().at).toBe('2026-10-30T12:04:00.000Z')
  // The file says who started the heartbeat it is beating on, and why.
  expect(box.last().heart).toEqual({ since: '2026-10-30T12:04:00.000Z', by: 'turn.start', why: 'silent', arms: 2 })
})

// What would make it fail: `keep` left out of `onToolCall`, so a turn already running when the
// timer went is stale until it ends.
test('a tool call returning in the middle of a turn starts a dropped heartbeat again', async ($, on) => {
  const lossy = losing(on)
  const box = engine(on, undefined, () => lossy.clock)
  on('tool.call', () => ({ result: { content: [] }, text: '' }))
  await $.session.start(START)
  await $.turn.start({ text: 'a long turn', turnId: 't1' })
  lossy.drop()
  await box.clock.advance(120_000)
  expect(box.last().seen).toBe('2026-10-30T12:00:00.000Z')

  await $.tool.call({ tool: 'Bash', input: { command: 'true' }, tool_use_id: 'tu-9' } as never)
  expect(box.last().seen).toBe('2026-10-30T12:02:00.000Z')
  expect(box.last().at).toBe('2026-10-30T12:00:00.000Z')
  await quiet(box, 300_000)
  expect((box.last().heart as { by: string }).by).toBe('tool.call')
})

// What would make it fail: `onStart` returning on a failed lookup without `keep`, after it has
// cancelled the heartbeat: the session keeps what it held and writes each change, unbeaten.
test('a later start that cannot find the box keeps the heartbeat of what the session holds', async ($, on) => {
  const writes: Written[] = []
  let found = true
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('fs.read', () => ({ value: MANIFEST }))
  on('fs.write', (_, e) => {
    writes.push({ path: e.path, signal: JSON.parse(e.text) as Record<string, unknown> })
    return { value: undefined }
  })
  on('process.run', () => ({
    value: { exitCode: found ? 0 : 1, stdout: found ? `${BOX}\n${REPORTS}\n` : '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false },
  }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  mock.env(on, { SKEIN_BOX: BOX })
  const clock = mock.clock(on, { now: NOON })
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })

  // A reload's start, with the helper timing out under load.
  found = false
  await $.session.start(START)
  const held = writes.length
  await clock.advance(90_000)

  expect(writes.length).toBe(held + 3)
  expect(writes.at(-1)?.signal.state).toBe('working')
  expect(writes.at(-1)?.signal.seen).toBe('2026-10-30T12:01:30.000Z')
})

// What would make it fail: a resume treated as the process ending (`ended`, heartbeat cancelled):
// no `session.start` follows a resume, so every later turn of that process was written unbeaten.
test('a resume leaves the person at a prompt with the heartbeat running, as a /clear does', async ($, on) => {
  const box = engine(on)
  const resume = { sessionId: 'session-1', command: 'claude --resume session-1' }
  await $.session.start(START)
  await $.turn.start({ text: 'hi', turnId: 't1' })
  await $.turn.complete({ ...TURN_END, reason: 'answer' })

  await $.session.end({ reason: 'resume', sessionId: 'session-1', resume } as never)
  expect(box.last().state).toBe('waiting')
  expect(box.last().detail).toBe('resume')
  await quiet(box, 120_000)

  await $.turn.start({ text: 'on with it', turnId: 't2' })
  await quiet(box, 300_000)
  expect(box.last().state).toBe('working')
})

// What would make it fail: `keep` beating for a session that said it ended (the cockpit reads a
// fresh `ended` and a stale one alike, but a beat would say the process lives), or not starting
// the heartbeat again when a turn shows that it does.
test('an ended session does not beat, and one that then runs a turn beats again', async ($, on) => {
  const box = engine(on)
  const resume = { sessionId: 'session-1', command: 'claude --resume session-1' }
  on('tool.call', () => ({ result: { content: [] }, text: '' }))
  await $.session.start(START)
  await $.session.end({ reason: 'prompt_input_exit', sessionId: 'session-1', resume } as never)
  const ended = box.writes.length

  await box.clock.advance(120_000)
  await $.tool.call({ tool: 'Bash', input: { command: 'true' }, tool_use_id: 'tu-1' } as never)
  await box.clock.advance(120_000)
  expect(box.writes.length).toBe(ended)

  await $.turn.start({ text: 'still here', turnId: 't1' })
  await quiet(box, 300_000)
  expect(box.last().state).toBe('working')
})

// Two events at once (SKEIN-2070): the engine raises one while another is still being handled, and
// each reads what is held, waits, and writes.

/** A promise to wait on and the function that ends the wait. */
function gate(): { held: Promise<void>; open: () => void } {
  let open = (): void => undefined
  const held = new Promise<void>(done => {
    open = done
  })

  return { held, open }
}

/** Turns of the real event loop, for what was set going to run as far as it can. */
async function settled(): Promise<void> {
  const later = (globalThis as unknown as { setTimeout: (fn: () => void, ms: number) => void }).setTimeout
  for (let turn = 0; turn < 20; turn += 1) await new Promise<void>(done => later(done, 0))
}

// What would make it fail: a heartbeat that writes what it read before it waited on the engine for
// the agents: `waiting`, with a fresh `seen`, over the `working` of the turn that began meanwhile.
test('a slow heartbeat does not write the state before a turn over the turn', async ($, on) => {
  const box = engine(on)
  await $.session.start(START)
  const list = gate()
  const asked = box.agents.asked
  box.agents.slow = list.held

  const beating = box.clock.advance(30_000)
  await settled()
  // The premise: the heartbeat is waiting on the engine.
  expect(box.agents.asked).toBe(asked + 1)
  const turn = $.turn.start({ text: 'hi', turnId: 't1' })
  await settled()
  list.open()
  await Promise.all([beating, turn])
  await settled()

  expect(box.last().state).toBe('working')
  expect(box.states()).toEqual(['waiting', 'waiting', 'working'])
})

// What would make it fail: a change stored from what it read before it waited, over what another
// stored meanwhile. The box then reads `waiting` with its turn complete for the whole of a turn,
// which is what lets skein restart it unattended (`fleet::idle`).
test('a slow usage measure does not undo the turn that began meanwhile', async ($, on) => {
  const clock = gate()
  let asked = 0
  let slow = 0
  const box = engine(on, undefined, on => {
    on('clock.now', async () => {
      asked += 1
      if (asked === slow) await clock.held

      return { value: NOON }
    })
    on('clock.every', () => new Promise<{ value: undefined }>(() => undefined))

    return { now: () => NOON } as unknown as MockClock
  })
  await $.session.start(START)

  // The measure's second look at the clock stamps its change; the first is the heartbeat's.
  slow = asked + 2
  const measure = $.session.measure({
    context: { window: 200000 },
    rateLimits: [{ kind: 'five_hour', percentUsed: 91, resetsAt: '2026-10-30T15:00:00Z' }],
    changed: ['rateLimits'],
  })
  await settled()
  expect(asked).toBe(slow)
  const turn = $.turn.start({ text: 'hi', turnId: 't1' })
  await settled()
  clock.open()
  await Promise.all([measure, turn])

  expect(box.last().state).toBe('working')
  expect(box.last().turn).toEqual({ complete: false, asks: 0, subagents: 0 })
  expect((box.last().limit as { mark: number }).mark).toBe(90)
})
