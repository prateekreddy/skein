// A wall says why (SKEIN-1620): when a tool fails against one of skein's walls, the model reads one
// line after the result naming the wall and what to ask for, instead of a bare kernel error.
//
// Only the walls a box meets as a path, and only these three errors, which are how the cover in
// `src/box-session.sh` answers from inside a covered box (`tests/isolation_bwrap/walls.rs` reads
// them there): `.skein` is a read-only bind ("Read-only file system"), another box's checkout and
// state sit under a tmpfs ("No such file or directory"), and a file skein keeps may refuse by its
// mode ("Permission denied"). No general classifier: a line is added only when one of these errors
// and one of these paths are on the same line of a failed result. The walls a box meets as a
// command (sudo, rustup, a push to a repo it was not granted) explain themselves in their shims, and
// the guide's "The walls" lists them all (`src/plugin/guide/box-guide.md`).
//
// What the line is added as: `context`, which the model reads after the tool's result and the user
// never sees. The result itself is returned untouched.

import type { EngineInterface, On } from 'claude-code'

/** The tools whose failures can name a path. */
const PATH_TOOLS = /^(?:Bash|Read|Write|Edit|MultiEdit|NotebookEdit|Glob|Grep)$/

/** The errors a wall answers with, as the kernel words them. */
export const WALL_ERRORS = ['Read-only file system', 'Permission denied', 'No such file or directory']

/** The store's own part, which skein keeps: `<…>/repos/<id>/store/data/skein/…`. */
const STORE_SKEIN = /\/repos\/[^/\s'"]+\/store\/(?:data|\.claude)\/skein(?:[/\s'":]|$)/

export function register(on: On): void {
  on('tool.call', { tool: PATH_TOOLS }, async ($, e, next) => {
    const done = await next(e)
    if (done.deny !== undefined || done.isError !== true) return done
    const line = await wallLine($, done.text ?? '')
    if (line === null) return done

    return { ...done, context: [...(done.context ?? []), line] }
  })
}

/** The one line for the first wall `text` names, or null when it names none. */
export async function wallLine($: EngineInterface, text: string): Promise<string | null> {
  const box = (await $.env.get('SKEIN_BOX')) || ''
  if (box === '') return null
  const fleet = trimSlash((await $.env.get('SKEIN_FLEET_ROOT')) || '/boxes')
  const state = trimSlash((await $.env.get('SKEIN_STATE')) || '')
  const stateParent = state.includes('/') ? state.slice(0, state.lastIndexOf('/')) : ''

  for (const l of text.split('\n')) {
    if (!WALL_ERRORS.some(err => l.includes(err))) continue
    if (l.includes(`${fleet}/.skein`)) {
      return `skein: that path is under ${fleet}/.skein, which is skein's own and read-only in every box. This is a wall, not a fault: do not work around it. A system package is asked for with skein_request_package; anything else there, ask the owner with skein_ask_person.`
    }
    const other = otherBox(l, fleet, box) ?? (stateParent === '' ? null : otherBox(l, stateParent, box))
    if (other !== null) {
      return `skein: ${other} is another box's, and a box cannot see or write another box's files. This is a wall, not a fault: reach that box with SendMessage, or ask the owner with skein_ask_person.`
    }
    if (STORE_SKEIN.test(l)) {
      return `skein: that path is skein's own part of this repo's store, which skein keeps. This is a wall, not a fault: ask the owner with skein_ask_person if the work needs it changed.`
    }
  }

  return null
}

/** The other box a line names under `parent`, as `parent/<name>`, or null. */
function otherBox(line: string, parent: string, box: string): string | null {
  const prefix = `${parent}/`
  let at = line.indexOf(prefix)
  while (at !== -1) {
    // At the start of a path, not inside a longer one: `/x/boxes/a` is not under `/boxes`.
    const starts = at === 0 || !/[A-Za-z0-9._/-]/.test(line[at - 1] ?? '')
    const name = /^[A-Za-z0-9._-]+/.exec(line.slice(at + prefix.length))?.[0] ?? ''
    if (starts && name !== '' && name !== box && !name.startsWith('.')) return `${prefix}${name}`
    at = line.indexOf(prefix, at + 1)
  }

  return null
}

function trimSlash(p: string): string {
  return p.length > 1 && p.endsWith('/') ? p.slice(0, -1) : p
}
