// A wall says why (SKEIN-1620), through the whole module: a failed tool result naming one of
// skein's walls gets one line after it saying which wall and what to ask for, and anything else is
// passed through untouched. The error texts are the ones a covered box really gives
// (`tests/isolation_bwrap/walls.rs` reads them from inside one).

import { expect, test } from 'claude-code/testing'
import type { On, ToolCallInput, ToolCallResult } from 'claude-code'

import { start, world } from './world'

const ENV = { SKEIN_BOX: 'web-main', SKEIN_FLEET_ROOT: '/boxes', SKEIN_STATE: '/var/skein/boxes/web-main' }

/** The tool beneath the plugin: every call fails with `text`, or succeeds with it when `ok`. */
function answers(on: On, text: string, ok = false): void {
  on('tool.call', () => (ok ? { result: { stdout: text }, text } : { result: { stdout: text }, text, isError: true }))
}

/** One call of `tool`, and the lines the plugin added after its result. */
async function run(
  $: { tool: { call: (e: ToolCallInput) => Promise<ToolCallResult> } },
  tool = 'Bash',
): Promise<readonly string[] | undefined> {
  const got = await $.tool.call({ tool, command: 'touch x', file_path: '/work/x' } as unknown as ToolCallInput)

  return got.deny === undefined && got.context !== undefined && got.context.length > 0 ? got.context : undefined
}

test('a write refused under .skein names it as skein’s own and the tools to ask with', async ($, on) => {
  world(on, ENV)
  answers(on, "Exit code 1\ntouch: cannot touch '/boxes/.skein/x': Read-only file system")

  await start($)
  const context = await run($)
  expect(context).toHaveLength(1)
  expect(context?.[0]).toContain("/boxes/.skein, which is skein's own and read-only")
  expect(context?.[0]).toContain('skein_request_package')
  expect(context?.[0]).toContain('skein_ask_person')
})

test('another box’s checkout or state, hidden from this one, is named as another box’s', async ($, on) => {
  world(on, ENV)
  answers(on, "ls: cannot access '/boxes/other-main/tree': No such file or directory")
  await start($)
  const checkout = await run($)
  expect(checkout).toHaveLength(1)
  expect(checkout?.[0]).toContain("/boxes/other-main is another box's")
  expect(checkout?.[0]).toContain('skein_ask_person')
})

test('another box’s state is named the same way, from the state directory’s parent', async ($, on) => {
  world(on, ENV)
  answers(on, "cat: /var/skein/boxes/other-main/conversation.jsonl: No such file or directory")
  await start($)
  const state = await run($, 'Read')
  expect(state?.[0]).toContain("/var/skein/boxes/other-main is another box's")
})

test('the store’s skein part refusing a write is named as skein’s', async ($, on) => {
  world(on, ENV)
  answers(on, "bash: /work/repos/web/store/data/skein/sync/gateway: Permission denied")
  await start($)
  const context = await run($, 'Write')
  expect(context).toHaveLength(1)
  expect(context?.[0]).toContain("skein's own part of this repo's store")
})

test('this box’s own paths, other errors, successes and sessions outside a box add nothing', async ($, on) => {
  world(on, ENV)
  let text = "touch: cannot touch '/boxes/web-main/tree/gone/x': No such file or directory"
  let ok = false
  on('tool.call', () => (ok ? { result: { stdout: text }, text } : { result: { stdout: text }, text, isError: true }))
  await start($)
  expect(await run($)).toBeUndefined()

  // The wall's path with an error that is not a wall's.
  text = "cp: /boxes/.skein/x: File exists"
  expect(await run($)).toBeUndefined()

  // A command that only printed the words, and succeeded.
  text = "/boxes/.skein/notes: Read-only file system"
  ok = true
  expect(await run($)).toBeUndefined()

  // A path that merely ends in the fleet root's name.
  ok = false
  text = "touch: cannot touch '/x/boxes/other-main/y': No such file or directory"
  expect(await run($)).toBeUndefined()
})

test('outside a skein box nothing is added', async ($, on) => {
  world(on, {})
  answers(on, "touch: cannot touch '/boxes/.skein/x': Read-only file system")
  await start($)
  expect(await run($)).toBeUndefined()
})
