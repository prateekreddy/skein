// The hooks, held to the one sample of the files skein and a box write for each other
// (`box-files.ts`, SKEIN-2132): what each reads of a file changes what it does, by the sample's
// names, and the `mod.json` the attention module writes has the sample's fields. The box's other
// tools and skein's own types are held to it by `tests/box_files.rs`.
//
// Each test is named for the file and the field, and fails when the hook reads another name than the
// sample's, whichever of the two moved.

import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'
import type { Engine, MockClock } from 'claude-code/testing'
import { BOX_FILES } from './box-files'

const NOW = Date.parse('2026-01-01T00:00:10Z')
const BOX = 'web-main'
const STATE = '/boxes/.skein/state/web-main'
const REPORTS = `/boxes/.skein/reports/${BOX}`
const HOME = '/home/agent'
const START = { cwd: '/', surface: 'terminal', isInteractive: true } as const

type Json = { [key: string]: unknown }

/** The sample's `file` without the field at `path`, `asks[].hold` for that of its first ask. */
function without(file: keyof typeof BOX_FILES, path = ''): Json {
  const whole = structuredClone(BOX_FILES[file]) as Json
  const steps = path.replaceAll('[]', '.0').split('.')
  const last = steps.pop() ?? ''
  let at = whole
  for (const step of steps) at = at[step] as Json
  if (path !== '' && !(last in at)) throw new Error(`the sample's ${file} has no ${path}`)
  delete at[last]

  return whole
}

type Box = { clock: MockClock; files: Map<string, string>; submitted: string[] }

function engine(on: On): Box {
  const b: Box = { clock: mock.clock(on, { now: NOW }), files: new Map(), submitted: [] }
  mock.env(on, { HOME, SKEIN_BOX: BOX, SKEIN_STATE: STATE })
  mock.store(on, {})
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('session.measure', (_, e) => ({ changed: e.changed }))
  on('agent.list', () => ({ value: [] }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', () => ({ text: '' }))
  on('classic.Stop', () => ({}))
  on('ui.render', ($, e) => {
    const { Text } = $.ui.resolve(e)

    return <Text>engine</Text>
  })
  on('fs.read', (_, e) => {
    if (e.path.endsWith('/.claude-plugin/plugin.json')) return { value: '{"name":"skein","version":"9.8.7"}' }
    const got = b.files.get(e.path)
    if (got === undefined) throw new Error(`ENOENT: ${e.path}`)

    return { value: got }
  })
  on('fs.write', (_, e) => {
    b.files.set(e.path, e.text)

    return { value: undefined }
  })
  on('fs.list', (_, e) => {
    throw new Error(`ENOENT: ${e.path}`)
  })
  on('process.run', (_, e) => {
    const argv = [...e.argv]
    let stdout = ''
    if (argv[0] === 'sh' && argv[3] === 'skein-wake') {
      const file = argv[4] ?? ''
      b.files.set(file, (b.files.get(file) ?? '') + argv.slice(5).map(id => `${id}\n`).join(''))
    } else if (argv[1]?.endsWith('/bin/skein-mcp')) stdout = JSON.stringify({ result: { requests: [] }, said: '' })
    else if (argv[2] === 'senders') stdout = 'api-auth\n'
    else if (argv.some(a => a.includes('box-self.sh'))) stdout = `${BOX}\n${REPORTS}\n`

    return { value: { exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('prompt.submit', (_, e) => {
    b.submitted.push(e.text)

    return { text: e.text }
  })

  return b
}

const BAND = {
  plugin: 'skein',
  component: 'AbovePrompt',
  requestId: 'above-prompt',
  surface: 'terminal',
  props: { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10, bodyColumns: 100, scroll: { offset: 0, bodyRows: 9 }, view: {} },
} as const

const signal = (b: Box, file: Json) => b.files.set(`${STATE}/signals/resources.json`, JSON.stringify(file))

/** The band above the prompt once it has looked at `file`. */
async function band($: Engine, b: Box, file: Json): Promise<unknown> {
  signal(b, { ...file, ...('at' in file && { at: new Date(b.clock.now() + 60_000).toISOString() }) })
  await b.clock.advance(60_000)
  const ui = await $.ui.mount(BAND)
  const text = (await ui.find({ type: 'Text' }))?.text
  await ui.unmount()

  return text
}

/** What a stop is held with while skein's file is `file`. */
async function stop($: Engine, b: Box, file: Json): Promise<unknown> {
  signal(b, file)

  return (await $.classic.Stop({ stop_hook_active: false, background_tasks: [] } as never)).block
}

/** What an idle session told of `told` is woken with while `file` is skein's notice. */
async function woken(b: Box, file: Json, told: string): Promise<unknown> {
  b.files.set(`${HOME}/.local/state/skein/shown/session-1`, `${told}\n`)
  b.files.set(`${STATE}/signals/notice.json`, JSON.stringify(file))
  const before = b.submitted.length
  await b.clock.advance(15_000)

  return b.submitted.slice(before).join('\n')
}

test('the hooks say what the sample holds', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  expect(await band($, b, without('resources.json'))).toBe('⚑ 2 waiting on you: open the cockpit (free 1.2G, a restart)')
  expect(await stop($, b, without('resources.json'))).toBe(BOX_FILES['resources.json'].housekeeping)
  expect(await woken(b, without('notice.json', 'going'), 'restart-r1')).toMatch(/^skein will restart this box in \d+ (seconds|minutes): save\.$/)
})

// Each test asks once with the field and once without it: the same answer is a hook that does not
// read it, by that name.
for (const field of ['at', 'asks', 'asks[].kind', 'asks[].crossing_id', 'asks[].hold', 'asks[].amount', 'updates', 'updates[].component', 'updates[].new', 'updates[].restart_requested']) {
  test(`resources.json ${field}: the band above the prompt reads it`, async ($, on) => {
    const b = engine(on)
    await $.session.start(START)
    // Said of a restart that was asked for, which is not waiting.
    const asked = (file: Json) => {
      const [update] = (file.updates ?? []) as Json[]
      if (field.endsWith('.restart_requested') && update && 'restart_requested' in update) update.restart_requested = true

      return file
    }
    const whole = await band($, b, asked(without('resources.json')))
    expect(await band($, b, asked(without('resources.json', field)))).not.toBe(whole)
  })
}

for (const field of ['at', 'housekeeping']) {
  test(`resources.json ${field}: a stop reads it`, async ($, on) => {
    const b = engine(on)
    const whole = await stop($, b, without('resources.json'))
    expect(await stop($, b, without('resources.json', field))).not.toBe(whole)
  })
}

// The sample calls another notice off, and is of a restart under way, which is told to nobody.
for (const [field, told] of [['id', 'restart-r1'], ['text', 'restart-r1'], ['due', 'restart-r1'], ['calls_off', 'another'], ['going', 'restart-r1']] as const) {
  test(`notice.json ${field}: an idle session reads it`, async ($, on) => {
    const b = engine(on)
    await $.session.start(START)
    const notice = (dropped: string) => {
      const file = without('notice.json', dropped)
      if (field !== 'going') delete file.going

      return file
    }
    const whole = await woken(b, notice(''), told)
    expect(await woken(b, notice(field), told)).not.toBe(whole)
  })
}

/** Every field of `v` with its type: `turn.asks: number`. */
function shape(v: unknown, at: string): string[] {
  if (Array.isArray(v)) return [...new Set(v.flatMap(x => shape(x, `${at}[]`)))]
  if (typeof v !== 'object' || v === null) return [`${at}: ${v === null ? 'null' : typeof v}`]

  return Object.entries(v).flatMap(([k, x]) => shape(x, at.endsWith(' ') ? `${at}${k}` : `${at}.${k}`)).sort()
}

// What would make it fail: a field of `write` in attention.ts renamed, retyped, dropped or added
// without the sample's, which is what skein's `EngineSignal` is held to.
test('mod.json: the attention module writes the fields of the sample, and no others', async ($, on) => {
  const b = engine(on)
  on('session.usage', () => ({ value: { startedAt: NOW, context: {}, rateLimits: [{ kind: 'five_hour', percentUsed: 100, resetsAt: '2026-01-01T02:00:00.000Z' }] } as never }))
  await $.session.start(START)
  await $.turn.start({ text: 'fix the flaky board test', turnId: 't1' })
  await $.session.measure({
    changed: ['rateLimits'],
    context: { usedTokens: 1, windowTokens: 100, percentUsed: 1 },
    cost: { totalUsd: 0 },
    rateLimits: [{ kind: 'five_hour', percentUsed: 82, resetsAt: '2026-01-01T02:00:00.000Z' }],
  } as never)
  await $.turn.complete({ answer: '', durationMs: 5, isAborted: false, turnId: 't1', reason: 'answer' })
  await $.classic.Stop({
    stop_hook_active: true,
    background_tasks: [{ id: 'b1', type: 'shell', status: 'running', description: 'the dev server', command: 'npm run dev' }],
  } as never)
  // The limit is used up by now, and holds a message.
  await b.clock.advance(15_000)

  const wrote = shape(JSON.parse(b.files.get(`${REPORTS}/mod.json`) ?? 'null'), 'mod.json ')
  const sample = shape(BOX_FILES['mod.json'], 'mod.json ')
  expect(sample.filter(f => !wrote.includes(f))).toEqual([])
  expect(wrote.filter(f => !sample.includes(f))).toEqual([])
})
