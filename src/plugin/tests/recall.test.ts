// `recall` (SKEIN-1525): the agent searches the standing rules and the repo's memory files by
// words, through the whole module, against a world whose files are the box's.

import { expect, test } from 'claude-code/testing'

import { OWN_RULES, OWNER_RULES, STATE, start, world } from './world'

const PROJECT = '/work/web'
const MEMORY = '/store/data/memory'

function line(r: Record<string, unknown>): string {
  return `${JSON.stringify(r)}\n`
}

// Fails if a file MEMORY.md does not name is not searched (the directory not listed); if a match is
// not told where it came from (the rule's id and who set it, the file's path and line); if a
// retracted rule is recalled; if a word matched alone counts (every word must be present); or if
// the memory directory is not the one the checkout's local settings name.
test('recall finds rules and memory files holding every word, and says where each came from', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE, CLAUDE_PROJECT_DIR: PROJECT })
  w.files.set(`${PROJECT}/.claude/settings.local.json`, JSON.stringify({ autoMemoryDirectory: `${MEMORY}/` }))
  w.files.set(`${MEMORY}/MEMORY.md`, '- [Gates](gates.md) — run them before a push\n')
  w.files.set(`${MEMORY}/gates.md`, 'Run the gates before every push.\nclippy is one of them.\n')
  w.files.set(`${MEMORY}/aside.md`, 'Nothing about it.\nThe fleet runs clippy on push too.\n')
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'run clippy before a push', scope: 'repo', at: 't0' }))
  w.files.set(OWN_RULES, line({ op: 'add', id: 'a-1', text: 'clippy push, the old way', at: 't1' }) + line({ op: 'retract', id: 'a-1', at: 't2' }))

  await start($)
  const call = async (query: string) => String((await $.tool.call({ tool: 'mcp__skein__recall', query })).result)
  expect(w.registered).toContain('mcp__skein__recall')

  const got = await call('Clippy  PUSH')
  expect(got).toBe(
    '3 matches for "clippy push":\n' +
      '- standing rule o-1 (set by the owner, kept by every box of the repo): run clippy before a push\n' +
      `- memory file ${MEMORY}/aside.md:\n    2: The fleet runs clippy on push too.\n` +
      `- memory file ${MEMORY}/gates.md:\n    1: Run the gates before every push.\n    2: clippy is one of them.`,
  )

  expect(await call('clippy tuesday')).toBe('nothing this box remembers holds every word of "clippy tuesday".')
  // No words: every rule in force, which is where the start and the compaction send the agent.
  expect(await call('  ')).toBe('every standing rule for this box:\n- run clippy before a push (o-1, set by the owner, every box of the repo)')
})

// Fails if a checkout with no memory directory in its settings is searched as if it had one, or
// fails the call rather than searching the rules and saying what it could not search.
test('with no memory directory named, recall searches the rules and says so', async ($, on) => {
  const w = world(on, { SKEIN_STATE: STATE, CLAUDE_PROJECT_DIR: PROJECT })
  w.files.set(OWNER_RULES, line({ op: 'add', id: 'o-1', text: 'never push to main', at: 't0' }))

  await start($)
  const call = async (query: string) => String((await $.tool.call({ tool: 'mcp__skein__recall', query })).result)
  expect(await call('main')).toBe(
    '1 match for "main":\n- standing rule o-1 (set by the owner, kept by this box): never push to main\n' +
      "This checkout's settings name no memory directory, so only the standing rules were searched.",
  )
})
