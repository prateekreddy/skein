// The file calls skein knows are safe in this box, allowed without asking anyone (SKEIN-1369).
//
// A box's agent is asked about plenty that nobody needs to see: reading a dependency's source in the
// repo's shared cargo cache, or editing a file in its own checkout under the default mode. Each such
// ask stops the box until somebody answers, in the terminal or the Inbox, and the answer is always
// yes. So this hook turns the engine's own `ask` into `allow` for exactly these, and nothing else:
//
// * **Reads** (`Read`, `Glob`, `Grep`) of a path in the box's own checkout, or in one of its caches:
//   `~/.cache`, and the caches and build folder the launcher points the box's tools at
//   (`CARGO_HOME`, `CARGO_TARGET_DIR`, `RUSTUP_HOME`, npm's, pip's and uv's caches, Playwright's
//   browsers), each as `onStart` reads it.
// * **Writes** (`Edit`, `Write`, `NotebookEdit`) of a file in the box's own checkout, outside its
//   `.git` and `.claude`: git's hooks and config run code, and `.claude` holds the box's own
//   settings and the links into the repo's shared store, so a write there stays a person's call.
//
// What it never does, each because someone chose otherwise:
//
// * loosen anything but the engine's own ask of the mode: an ask that a settings rule, a hook,
//   another plugin or an option made (the verdict's `rule`, `hook`, `plugin` or `setting`) stays an
//   ask, and a deny stays a deny;
// * touch a call under an organization's ceiling;
// * allow by spelling: a path is judged by where it lands (`$.fs.stat`'s `realPath`), so a link in
//   the checkout that leads out of it is outside it, and a path that cannot be placed is not allowed;
// * allow a shell command. A command line is not a path, and reading what it touches is guesswork.
//
// Only in a box skein launched (`SKEIN_BOX` and `SKEIN_IN_BOX`), for every session in it.

import type { EngineInterface, On, SessionStartInput } from 'claude-code'

/** The tools whose calls only read. */
export const READ_TOOLS = ['Read', 'Glob', 'Grep'] as const

/** The tools whose calls write one file. */
export const WRITE_TOOLS = ['Edit', 'Write', 'NotebookEdit'] as const

/** The directories under the checkout a write is never allowed in. */
export const KEPT_DIRS = ['.git', '.claude'] as const

const BOX_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/

/** Where reads and writes are allowed: real paths, no trailing separator. */
export type Roots = { tree: string; caches: string[] }

// Set by `onStart` in a box; null everywhere else.
let roots: Roots | null = null

/** Where `path` lands, or undefined: a file there, or the folder a new file would go in. */
export async function placed($: EngineInterface, path: string): Promise<string | undefined> {
  if (!path.startsWith('/') || path.startsWith('//')) return undefined
  const cut = path.lastIndexOf('/')
  const name = path.slice(cut + 1)
  if (name === '.' || name === '..') return undefined
  const own = await $.fs.stat(path, { resolve: true }).catch((no: Error) => (/ENOENT$/.test(no.message) ? undefined : {}))
  if (own !== undefined) return 'realPath' in own ? own.realPath : undefined
  if (name === '') return undefined
  const dir = await $.fs.stat(path.slice(0, cut + 1) || '/', { resolve: true }).catch(() => undefined)

  return dir?.realPath === undefined || dir.kind !== 'dir' ? undefined : `${dir.realPath.replace(/\/$/, '')}/${name}`
}

/** Whether `real` is `root` or under it. */
function under(real: string, root: string): boolean {
  return real === root || real.startsWith(`${root}/`)
}

/** As the session starts in a box: where its checkout and its caches really are. */
export async function onStart($: EngineInterface, e: SessionStartInput): Promise<void> {
  roots = null
  const box = (await $.env.get('SKEIN_BOX')) ?? ''
  if (!BOX_NAME.test(box) || (await $.env.get('SKEIN_IN_BOX')) !== '1') return
  let top = ''
  try {
    const ran = await $.process.run(['git', '-C', e.cwd, 'rev-parse', '--show-toplevel'])
    top = ran.exitCode === 0 ? ran.stdout.trim() : ''
  } catch {
    return
  }
  const tree = top === '' ? undefined : await placed($, top)
  if (tree === undefined || tree === '/') return
  const home = (await $.env.get('HOME')) ?? ''
  // Each read by its literal name: the module's environment reads are listed from its source.
  const named = [
    home === '' ? '' : `${home}/.cache`,
    (await $.env.get('CARGO_HOME')) ?? '',
    (await $.env.get('CARGO_TARGET_DIR')) ?? '',
    (await $.env.get('RUSTUP_HOME')) ?? '',
    (await $.env.get('npm_config_cache')) ?? '',
    (await $.env.get('PIP_CACHE_DIR')) ?? '',
    (await $.env.get('UV_CACHE_DIR')) ?? '',
    (await $.env.get('PLAYWRIGHT_BROWSERS_PATH')) ?? '',
  ]
  const caches: string[] = []
  for (const path of named) {
    const real = path === '' ? undefined : await placed($, path)
    // A cache is a folder of its own: never `/`, the home itself, or anything the checkout is in.
    if (real === undefined || real === '/' || real === home || under(tree, real) || caches.includes(real)) continue
    caches.push(real)
  }
  roots = { tree, caches }
}

/** The path a file call is about, or undefined when it names none skein can judge. */
function pathOf(tool: string, input: unknown): string | undefined {
  const i = (typeof input === 'object' && input !== null ? input : {}) as Record<string, unknown>
  const field = tool === 'NotebookEdit' ? i.notebook_path : tool === 'Glob' || tool === 'Grep' ? i.path : i.file_path
  if (typeof field !== 'string') return undefined
  // A Glob's pattern is joined to its path: one that climbs or starts over judges no folder.
  if (tool === 'Glob' && (typeof i.pattern !== 'string' || i.pattern.startsWith('/') || i.pattern.split('/').includes('..'))) {
    return undefined
  }

  return field
}

/** Why skein allows `tool` on `input` in these roots, or undefined when it does not. */
export async function safe($: EngineInterface, where: Roots, tool: string, input: unknown): Promise<string | undefined> {
  const reads = (READ_TOOLS as readonly string[]).includes(tool)
  const writes = (WRITE_TOOLS as readonly string[]).includes(tool)
  const path = pathOf(tool, input)
  if ((!reads && !writes) || path === undefined) return undefined
  const real = await placed($, path)
  if (real === undefined) return undefined
  if (under(real, where.tree)) {
    if (reads) return 'a read in this box\'s own checkout'
    const inside = real.slice(where.tree.length + 1).split('/')
    if (real === where.tree || inside.some(part => (KEPT_DIRS as readonly string[]).includes(part))) return undefined

    return 'a write in this box\'s own checkout'
  }
  if (reads && where.caches.some(c => under(real, c))) return 'a read in one of this box\'s caches'

  return undefined
}

export function register(on: On): void {
  on('tool.check', { tool: [...READ_TOOLS, ...WRITE_TOOLS] }, async ($, e, next) => {
    const verdict = await next(e)
    const where = roots
    if (where === null || verdict.decision !== 'ask') return verdict
    // Somebody chose this ask: a rule, a hook, a plugin, an option. It stays theirs.
    if (verdict.rule !== undefined || verdict.hook !== undefined || verdict.plugin !== undefined || verdict.setting !== undefined) {
      return verdict
    }
    if (e.ceiling !== undefined) return verdict
    const why = await safe($, where, e.tool, e.input)

    return why === undefined ? verdict : { decision: 'allow', reason: `skein allows ${why}` }
  })
}
