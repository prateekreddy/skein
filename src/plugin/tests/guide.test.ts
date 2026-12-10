// skein's box guide in the system prompt (SKEIN-1365, SKEIN-1615), through the whole module: read
// from the one copy the plugin ships, added to the environment section, asked again only when it
// changed, and put nowhere else.

import { expect, test } from 'claude-code/testing'

import { ENDED, start, world } from './world'

const GUIDE = '# skein box guide\n\n## The walls\n\n- `.skein` is read-only.\n'

const ENV = { name: 'env_info_simple', text: 'Working directory: /work' }

test('the guide rides at the end of the environment section, from the shipped copy', async ($, on) => {
  const w = world(on)
  w.files.set('guide/box-guide.md', GUIDE)
  on('prompt.section', (_, e) => ({ text: e.text }))

  await start($)
  const got = (await $.prompt.section(ENV)).text

  expect(got).toBe('Working directory: /work\n\n# skein box guide\n\n## The walls\n\n- `.skein` is read-only.')

  const other = await $.prompt.section({ name: 'memory', text: 'memory as core made it' })
  expect(other.text).toBe('memory as core made it')
})

test('the guide adds no block to the first message: the section is its one place', async ($, on) => {
  const w = world(on)
  w.files.set('guide/box-guide.md', GUIDE)
  on('prompt.context', (_, e) => ({ blocks: e.blocks }))

  await start($)
  const got = await $.prompt.context({ blocks: [{ name: 'claudeMd', text: 'Contents of CLAUDE.md:\n# direction' }] })
  expect(got.blocks).toEqual([{ name: 'claudeMd', text: 'Contents of CLAUDE.md:\n# direction' }])
})

test('a guide that did not change is not asked again; one that did is, from the next turn', async ($, on) => {
  const w = world(on)
  w.files.set('guide/box-guide.md', GUIDE)
  on('prompt.section', (_, e) => ({ text: e.text }))

  await start($)
  await $.prompt.section(ENV)
  await $.turn.complete({ ...ENDED, turnId: 't1' })
  await $.turn.complete({ ...ENDED, turnId: 't2' })
  expect(w.invalidated).toEqual([])

  w.files.set('guide/box-guide.md', GUIDE.replace('read-only', 'skein’s own'))
  await $.turn.complete({ ...ENDED, turnId: 't3' })
  expect(w.invalidated).toEqual(['prompt.section'])
  expect((await $.prompt.section(ENV)).text).toContain('`.skein` is skein’s own.')

  // A subagent's turn reads nothing.
  w.files.set('guide/box-guide.md', GUIDE)
  await $.turn.complete({ ...ENDED, turnId: 't4', agentId: 'lane-1' })
  expect(w.invalidated).toEqual(['prompt.section'])
})

test('a plugin without its guide adds nothing', async ($, on) => {
  world(on)
  on('prompt.section', (_, e) => ({ text: e.text }))

  await start($)
  expect((await $.prompt.section(ENV)).text).toBe(ENV.text)
})
