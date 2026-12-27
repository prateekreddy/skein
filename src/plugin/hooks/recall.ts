// `recall` (SKEIN-1525): the agent searches what this box remembers by words, and is told each match
// with where it came from.
//
// Two places hold it, and recall reads both as they are, adding no store and no format:
//   - the standing rules, both logs folded as the keeper folds them (`current` in keeper.ts), so a
//     rule matches as it stands now, with its id, who set it and how far it reaches;
//   - the repo's memory files, Claude's own memory directory, which skein points every box of the
//     repo at with `autoMemoryDirectory` in the checkout's `.claude/settings.local.json`
//     (src/kit.rs). Claude Code loads that directory's `MEMORY.md` index at a session's start; a
//     file the index does not name is never read unless something finds it, and recall finds it.
//
// Facts and pointers are those files, written with Claude's own memory tooling, so recall reads
// them rather than skein keeping a second kind of record beside them. It ranks nothing and keeps no
// index of its own: a match is a rule or a file holding every word asked, case ignored. Asked with no
// words it lists every standing rule in force, which is how the agent reads the ones left out of a
// session's start or a compaction (keeper.ts): `/skein-rule` is the person's to type.

import type { EngineInterface, On } from 'claude-code'

import { current, listRules } from './keeper'
import type { Rule } from './keeper'

type Engine = EngineInterface

/** The most matches said in one answer; the rest are counted, so the agent can narrow its words. */
export const RECALL_MAX = 20

/** The most lines of one file shown with its match. */
export const LINES_MAX = 3

/** The largest memory file read, by the size the directory lists, and the most files looked at. */
const FILE_MAX = 256 * 1024
const FILES_MAX = 500

const REACH: Record<Rule['scope'], string> = { box: 'this box', repo: 'every box of the repo', person: 'every box in every repo' }

export async function onStart($: Engine): Promise<void> {
  await $.tool.register({
    name: 'recall',
    description:
      "Search what this box remembers: its standing rules and the repo's memory files (Claude's memory directory, " +
      'including files MEMORY.md does not name). Give a few words; every word must appear, case ignored. An empty query lists every standing rule. Each match ' +
      'says where it came from: a rule with its id and who set it, a file with its path and the lines that matched.',
    inputSchema: {
      type: 'object',
      properties: { query: { type: 'string', description: 'The words to look for; empty for every standing rule.' } },
      required: ['query'],
    },
  })
}

export function register(on: On): void {
  on('tool.call', { tool: 'mcp__skein__recall' }, async ($, e) => ({ result: await recall($, typeof e.query === 'string' ? e.query : '') }))
}

/** The words of a query, lowercased; none for a query of only white space. */
function wordsOf(query: string): string[] {
  return query.toLowerCase().split(/\s+/).filter(w => w !== '')
}

/**
 * The repo's memory directory, as this checkout's local settings name it, or null when they name
 * none (a box skein did not provision, or a person who set it elsewhere).
 */
export async function memoryDir($: Engine): Promise<string | null> {
  const project = (await $.env.get('CLAUDE_PROJECT_DIR')) ?? ''
  if (project === '') return null
  try {
    const s: unknown = JSON.parse(await $.fs.read(`${project}/.claude/settings.local.json`))
    const dir = typeof s === 'object' && s !== null ? (s as Record<string, unknown>).autoMemoryDirectory : undefined

    return typeof dir === 'string' && dir !== '' ? dir.replace(/\/+$/, '') : null
  } catch {
    return null
  }
}

/** Every match for the query, said as the tool answers. */
export async function recall($: Engine, query: string): Promise<string> {
  const words = wordsOf(query)
  if (words.length === 0) {
    const listed = listRules(await current($))

    return listed === '' ? 'no standing rules are recorded for this box.' : `every standing rule for this box:\n${listed}`
  }
  const has = (text: string): boolean => {
    const t = text.toLowerCase()
    return words.every(w => t.includes(w))
  }
  const found: string[] = []

  const rules = (await current($).catch(() => ({ rules: [] as Rule[] }))).rules
  for (const r of rules) {
    if (r.state !== 'active' || !has(`${r.text} ${r.id}`)) continue
    found.push(`- standing rule ${r.id} (set ${r.setBy === 'owner' ? 'by the owner' : 'in this box'}, kept by ${REACH[r.scope]}): ${r.text}`)
  }

  const dir = await memoryDir($)
  let unread = ''
  if (dir === null) {
    unread = "This checkout's settings name no memory directory, so only the standing rules were searched."
  } else {
    try {
      const entries = (await $.fs.list(dir)).filter(f => f.kind === 'file' && f.size <= FILE_MAX).slice(0, FILES_MAX)
      entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))
      for (const f of entries) {
        const path = `${dir}/${f.name}`
        let text: string
        try {
          text = await $.fs.read(path)
        } catch {
          continue
        }
        if (!has(`${f.name}\n${text}`)) continue
        // The lines that hold the most of the words, in file order.
        const lines = text.split('\n').map((l, i) => ({ n: i + 1, l, hits: words.filter(w => l.toLowerCase().includes(w)).length }))
        const best = lines
          .filter(x => x.hits > 0)
          .sort((a, b) => b.hits - a.hits || a.n - b.n)
          .slice(0, LINES_MAX)
          .sort((a, b) => a.n - b.n)
        found.push(`- memory file ${path}${best.length === 0 ? ' (its name matched)' : `:\n${best.map(x => `    ${x.n}: ${x.l.trim()}`).join('\n')}`}`)
      }
    } catch {
      unread = `The memory directory ${dir} could not be read, so only the standing rules were searched.`
    }
  }

  const quoted = JSON.stringify(words.join(' '))
  const head =
    found.length === 0
      ? `nothing this box remembers holds every word of ${quoted}.`
      : `${found.length} match${found.length === 1 ? '' : 'es'} for ${quoted}:\n${found.slice(0, RECALL_MAX).join('\n')}` +
        (found.length > RECALL_MAX ? `\n(${found.length - RECALL_MAX} more: add a word to narrow them)` : '')

  return unread === '' ? head : `${head}\n${unread}`
}
