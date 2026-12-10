// skein's box guide, in the system prompt and kept current (SKEIN-1365, SKEIN-1615).
//
// One text, `src/plugin/guide/box-guide.md`, which the plugin ships as `guide/box-guide.md`
// (`PLUGIN_FILES` in `src/runtime.rs` takes its bytes, so nothing here is a second statement of it).
// It says only what a model cannot find out for itself in a box: the walls, what survives a
// restart, the shared folders, heavy work, asking the owner, and git. Nothing else writes it: the
// kit's `memory:` block, the trust decision's levels and the shared-home block the kit wrote into
// `~/.claude/CLAUDE.md` were three more statements of it, and are gone (SKEIN-1615).
//
// It rides at the end of the engine's `env_info_simple` section, through `prompt.section`. The
// engine caches a section's answer and asks again only after `$.ui.invalidate("prompt.section")`,
// so the text is part of the cached prompt and costs nothing per turn until it changes. A plugin's
// own section added through `prompt.compose` is composed once per session and never asked again
// (measured on 2.1.314), so it could not follow a change. Both the full prompt and the short one
// carry `env_info_simple`; `--bare`'s one-line prompt does not, and gets no guide.
//
// Nothing that changes from turn to turn is put in it. The resource asks do change, so they stay
// where they are: `skein-resources` puts each standing ask beside the prompt it concerns, after the
// cached prefix. The guide only says where they come from.
//
// The text is read when the prompt is first built and again as each main-conversation turn ends; a
// change is invalidated there and reaches the model on the next turn.

import { atom, read, update } from 'claude-code'
import type { EngineInterface, On, TurnCompleteInput } from 'claude-code'

import type { SkeinGuide } from '../types'

type Engine = EngineInterface

export const guide = atom({ plugin: 'skein', key: 'guide' } as const, null, {
  shape: 'guide-2',
})

/** The engine section skein's guidance is added to. */
export const CARRIER = 'env_info_simple'

/** Where the plugin ships the guide, under its root. */
export const GUIDE_FILE = 'guide/box-guide.md'

/**
 * As a turn ends, from the one `turn.complete` hook register.tsx holds (SKEIN-1387): read the
 * guide again after a main-conversation turn, and invalidate the section when it changed, so the
 * change reaches the model on the next turn.
 */
export async function onTurnComplete($: Engine, e: TurnCompleteInput): Promise<void> {
  if (e.agentId === undefined && (await refresh($))) $.ui.invalidate('prompt.section')
}

export function register(on: On): void {
  on('prompt.section', { name: CARRIER }, async ($, e, next) => {
    const done = await next(e)
    const g = await current($)
    if (g.section === '') return done

    return { text: done.text === null ? g.section : `${done.text}\n\n${g.section}` }
  })
}

/** The guide as last read, reading it first when nothing has been. */
async function current($: Engine): Promise<SkeinGuide> {
  const kept = await read($, guide)
  if (kept !== null) return kept
  await refresh($)

  return (await read($, guide)) ?? (await compose($))
}

/** Read the guide again; true when it changed. */
async function refresh($: Engine): Promise<boolean> {
  const next = await compose($)
  const before = await read($, guide)
  if (before !== null && before.section === next.section) return false
  await update($, guide, () => next)

  return before !== null
}

/** The guide, from the copy the plugin ships; none when that copy is missing. */
export async function compose($: Engine): Promise<SkeinGuide> {
  try {
    return { section: (await $.fs.read(`${$.plugin.root}/${GUIDE_FILE}`)).trim() }
  } catch {
    return { section: '' }
  }
}
