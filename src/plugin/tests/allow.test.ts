// The calls skein knows are safe in this box, allowed without asking (SKEIN-1369), shell commands
// only behind skein's wall (SKEIN-2027), through the whole module.
//
// Nothing sits beneath the plugin under test: `core` is the engine's verdict, an ask by default,
// and `disk` is where each path really lands, as `$.fs.stat` resolves it. The box's checkout is
// `/boxes/web-main/tree`; its cargo cache is under the repo's tools.

import { expect, mock, test } from 'claude-code/testing'
import type { TestBody } from 'claude-code/testing'
import type { On } from 'claude-code'

const TREE = '/boxes/web-main/tree'
const CARGO = '/home/agent/.repo-tools/cache/cargo'
const STATE = '/boxes/.skein/state/web-main'

/** `/proc/self/mountinfo` of a covered box: the state parent covered, the box's own state read-only. */
function mounts(stateOptions: string): string {
  return [
    '22 1 0:20 / / rw,relatime - overlay overlay rw',
    '40 22 0:31 / /boxes/.skein/state rw,nosuid,nodev - tmpfs tmpfs rw',
    `41 40 0:20 /boxes/.skein/state/web-main ${STATE} ${stateOptions},relatime - overlay overlay rw`,
    '42 22 0:32 / /boxes/web-main rw,relatime - overlay overlay rw',
  ].join('\n')
}

/** What a session behind skein's wall reads: the launcher's word, the read-only state, NoNewPrivs. */
const WALLED: Record<string, string> = {
  [`${STATE}/signals.state`]: 'scoped\n',
  '/proc/self/mountinfo': mounts('ro,nosuid'),
  '/proc/self/status': 'Name:\tclaude\nNoNewPrivs:\t1\nSeccomp:\t0\n',
}

/** The box's identity as skein sets it, with its state named. */
const IN_BOX = { SKEIN_BOX: 'web-main', SKEIN_IN_BOX: '1', SKEIN_STATE: STATE }

type Verdict = { decision: 'allow' | 'ask' | 'deny'; rule?: string; hook?: string; setting?: string }

/** Every path that exists, and where it really is: a link leads elsewhere. */
const DISK: Record<string, { real: string; kind: 'file' | 'dir' }> = {
  [TREE]: { real: TREE, kind: 'dir' },
  [`${TREE}/src`]: { real: `${TREE}/src`, kind: 'dir' },
  [`${TREE}/src/main.rs`]: { real: `${TREE}/src/main.rs`, kind: 'file' },
  [`${TREE}/.git`]: { real: `${TREE}/.git`, kind: 'dir' },
  [`${TREE}/.git/config`]: { real: `${TREE}/.git/config`, kind: 'file' },
  [`${TREE}/.claude`]: { real: `${TREE}/.claude`, kind: 'dir' },
  [`${TREE}/.claude/settings.local.json`]: { real: `${TREE}/.claude/settings.local.json`, kind: 'file' },
  // A link in the checkout to another box's checkout.
  [`${TREE}/other`]: { real: '/boxes/web-two/tree', kind: 'dir' },
  [`${TREE}/other/lib.rs`]: { real: '/boxes/web-two/tree/lib.rs', kind: 'file' },
  // A sibling whose name begins with the checkout's: not in it.
  [`${TREE}-old/lib.rs`]: { real: `${TREE}-old/lib.rs`, kind: 'file' },
  [CARGO]: { real: CARGO, kind: 'dir' },
  [STATE]: { real: STATE, kind: 'dir' },
  [`${CARGO}/registry/src/serde/lib.rs`]: { real: `${CARGO}/registry/src/serde/lib.rs`, kind: 'file' },
  '/home/agent': { real: '/home/agent', kind: 'dir' },
  '/home/agent/.cache': { real: '/home/agent/.cache', kind: 'dir' },
  '/home/agent/.ssh/id_ed25519': { real: '/home/agent/.ssh/id_ed25519', kind: 'file' },
  '/etc/hosts': { real: '/etc/hosts', kind: 'file' },
}

function engine(on: On, env: Record<string, string> = { SKEIN_BOX: 'web-main', SKEIN_IN_BOX: '1' }, files: Record<string, string> = {}) {
  const core: { verdict: Verdict } = { verdict: { decision: 'ask' } }
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('fs.read', (_, e) => {
    const at = files[e.path]
    if (at === undefined) throw new Error(`ENOENT: ${e.path}`)
    return { value: at }
  })
  on('fs.list', () => ({ value: [] }))
  on('fs.stat', (_, e) => {
    const path = e.path.length > 1 ? e.path.replace(/\/$/, '') : e.path
    const at = DISK[path]
    // The engine's refusal of a missing path, as `$.fs.stat` rejects with it.
    if (at === undefined) return { deny: `stat ${e.path} failed: ENOENT` }
    return { value: { kind: at.kind, size: 1, mtimeMs: 0, isLink: at.real !== path, realPath: at.real } }
  })
  on('process.run', (_, e) => {
    const argv = [...e.argv]
    const toplevel = argv[0] === 'git' && argv.includes('--show-toplevel')
    return {
      value: {
        exitCode: toplevel ? 0 : 1,
        stdout: toplevel ? `${TREE}\n` : '',
        stderr: '',
        isStdoutTruncated: false,
        isStderrTruncated: false,
      },
    }
  })
  on('tool.check', () => core.verdict)
  mock.env(on, { HOME: '/home/agent', CARGO_HOME: CARGO, ...env })

  return core
}

const START = { cwd: `${TREE}/src`, surface: 'terminal' as 'terminal', isInteractive: true }

type T = Parameters<TestBody>[0]

async function verdict($: T, tool: string, input: Record<string, unknown>) {
  return (await $.tool.check({ tool, input, tool_use_id: 'toolu_1', approver: 'person' })).decision
}

// What would make it fail: the hook not allowing a read or an edit in the box's own checkout, or a
// read in its cargo cache (each still stops the box on a prompt nobody needs).
test("reads in the box's checkout and caches, and edits in its checkout, are allowed", async ($, on) => {
  engine(on)
  await $.session.start(START)

  expect(await verdict($, 'Read', { file_path: `${TREE}/src/main.rs` })).toBe('allow')
  expect(await verdict($, 'Grep', { pattern: 'fn main', path: `${TREE}/src` })).toBe('allow')
  expect(await verdict($, 'Glob', { pattern: '**/*.rs', path: TREE })).toBe('allow')
  expect(await verdict($, 'Read', { file_path: `${CARGO}/registry/src/serde/lib.rs` })).toBe('allow')
  expect(await verdict($, 'Edit', { file_path: `${TREE}/src/main.rs`, old_string: 'a', new_string: 'b' })).toBe('allow')
  // A new file in a folder that is there.
  expect(await verdict($, 'Write', { file_path: `${TREE}/src/new.rs`, content: '' })).toBe('allow')
})

// What would make it fail, one per line: judging by spelling (`..` climbs out, a link leads to
// another box's checkout); letting a write into `.git` (git runs its hooks) or `.claude` (the box's
// own permissions); letting a write into a cache; allowing outside the box's own places; allowing a
// new file whose folder is not there, which cannot be placed.
test('everything else stays an ask', async ($, on) => {
  engine(on)
  await $.session.start(START)

  expect(await verdict($, 'Read', { file_path: '/etc/hosts' })).toBe('ask')
  expect(await verdict($, 'Read', { file_path: '/home/agent/.ssh/id_ed25519' })).toBe('ask')
  expect(await verdict($, 'Read', { file_path: `${TREE}/../web-two/tree/lib.rs` })).toBe('ask')
  expect(await verdict($, 'Edit', { file_path: `${TREE}/other/lib.rs`, old_string: 'a', new_string: 'b' })).toBe('ask')
  expect(await verdict($, 'Edit', { file_path: `${TREE}-old/lib.rs`, old_string: 'a', new_string: 'b' })).toBe('ask')
  expect(await verdict($, 'Edit', { file_path: `${TREE}/.git/config`, old_string: 'a', new_string: 'b' })).toBe('ask')
  expect(await verdict($, 'Write', { file_path: `${TREE}/.git/hooks/pre-commit`, content: '' })).toBe('ask')
  expect(
    await verdict($, 'Edit', { file_path: `${TREE}/.claude/settings.local.json`, old_string: 'a', new_string: 'b' }),
  ).toBe('ask')
  expect(await verdict($, 'Write', { file_path: `${CARGO}/registry/src/serde/lib.rs`, content: '' })).toBe('ask')
  expect(await verdict($, 'Write', { file_path: `${TREE}/nowhere/new.rs`, content: '' })).toBe('ask')
  expect(await verdict($, 'Glob', { pattern: '/etc/*', path: TREE })).toBe('ask')
  expect(await verdict($, 'Glob', { pattern: '../../**', path: TREE })).toBe('ask')
  expect(await verdict($, 'Bash', { command: `cat ${TREE}/src/main.rs` })).toBe('ask')
})

// What would make it fail: the hook loosening an ask somebody chose (a settings rule, a hook, an
// option), or a deny.
test('an ask a rule, a hook or an option made, and a deny, are left as they are', async ($, on) => {
  const core = engine(on)
  await $.session.start(START)
  const read = { file_path: `${TREE}/src/main.rs` }

  for (const chosen of [{ rule: 'Read(src/**)' }, { hook: 'PreToolUse' }, { setting: 'permissions.blockReads' }]) {
    core.verdict = { decision: 'ask', ...chosen }
    expect(await verdict($, 'Read', read)).toBe('ask')
  }
  core.verdict = { decision: 'deny' }
  expect(await verdict($, 'Read', read)).toBe('deny')
})

// What would make it fail: allowing outside a box skein launched.
test('outside a skein box nothing is allowed', async ($, on) => {
  engine(on, { SKEIN_BOX: 'web-main' })
  await $.session.start(START)

  expect(await verdict($, 'Read', { file_path: `${TREE}/src/main.rs` })).toBe('ask')
})

const COMMAND = { command: 'cargo test -p skein && git status' }

// What would make it fail: a shell command behind skein's wall still stopping the box on the
// engine's own ask (the owner's call, SKEIN-2027), or allowed with no reason the transcript shows.
test("behind skein's wall the engine's own ask of a shell command is an allow", async ($, on) => {
  engine(on, IN_BOX, WALLED)
  await $.session.start(START)

  const said = await $.tool.check({ tool: 'Bash', input: COMMAND, tool_use_id: 'toolu_1', approver: 'person' })
  expect(said.decision).toBe('allow')
  expect(said.reason).toBe("skein allows a shell command behind this box's wall")
})

// What would make it fail: the shell allow loosening an ask somebody chose (a rule, a hook, an
// option such as the read block), a deny, or a call under an organization's ceiling.
test("a shell command's ask that a rule, a hook or an option made, and a deny, are left as they are", async ($, on) => {
  const core = engine(on, IN_BOX, WALLED)
  await $.session.start(START)

  for (const chosen of [
    { rule: 'Bash(git push:*)' },
    { hook: 'PreToolUse' },
    { setting: 'permissions.blockReadsOutsideWorkingDirectories' },
  ]) {
    core.verdict = { decision: 'ask', ...chosen }
    expect(await verdict($, 'Bash', COMMAND)).toBe('ask')
  }
  core.verdict = { decision: 'deny' }
  expect(await verdict($, 'Bash', COMMAND)).toBe('deny')
  core.verdict = { decision: 'ask' }
  const capped = await $.tool.check({ tool: 'Bash', input: COMMAND, tool_use_id: 'toolu_2', approver: 'person', ceiling: 'ask' })
  expect(capped.decision).toBe('ask')
})

// What would make it fail: a shell command allowed where there is no wall to make it safe: the
// uncovered workshop box, a box whose signals could not be walled in, a workshop box that rewrote
// its own `signals.state` (its state is writable), a session entered without the wall's Landlock
// domain, a session whose state skein never named, or one where nothing can be read.
const WITHOUT: [string, Record<string, string>, Record<string, string>][] = [
  ['the workshop box', IN_BOX, { ...WALLED, [`${STATE}/signals.state`]: 'workshop\n' }],
  ['a box started unscoped', IN_BOX, { ...WALLED, [`${STATE}/signals.state`]: 'unscoped no-skein\n' }],
  ['a state the session can write, whatever signals.state says', IN_BOX, { ...WALLED, '/proc/self/mountinfo': mounts('rw,nosuid') }],
  ['a state on no mount it can name', IN_BOX, { ...WALLED, '/proc/self/mountinfo': '' }],
  ['a session outside the Landlock domain', IN_BOX, { ...WALLED, '/proc/self/status': 'Name:\tclaude\nNoNewPrivs:\t0\n' }],
  ['no state named', { SKEIN_BOX: 'web-main', SKEIN_IN_BOX: '1' }, WALLED],
  ['nothing readable', IN_BOX, {}],
  ['outside a box skein launched', { SKEIN_BOX: 'web-main', SKEIN_STATE: STATE }, WALLED],
]
for (const [why, env, files] of WITHOUT) {
  test(`without the wall a shell command still asks: ${why}`, async ($, on) => {
    engine(on, env, files)
    await $.session.start(START)

    expect(await verdict($, 'Bash', COMMAND)).toBe('ask')
    // The file calls are judged as before.
    if (env.SKEIN_IN_BOX === '1') expect(await verdict($, 'Read', { file_path: `${TREE}/src/main.rs` })).toBe('allow')
  })
}
