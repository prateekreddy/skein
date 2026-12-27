// CI finishing on a commit the box pushed wakes it once, through the whole module (SKEIN-1368).
//
// Nothing sits beneath the plugin under test. The reflog lines git wrote for the box's pushes are
// what `sh … skein-ci-pushes` prints here; that a push writes them, in the common directory and from
// a linked worktree too, was measured with git 2.53.0 on 2026-12-22 (ci.ts, the head). The
// check runs are what `gh api …/check-runs` prints here, per commit. The rate-limit windows are the
// session's usage as each test sets it.

import { expect, mock, test } from 'claude-code/testing'
import type { On, SessionRateLimit } from 'claude-code'
import type { MockClock } from 'claude-code/testing'

const NOW = Date.parse('2026-12-22T12:00:00Z')
const START = { cwd: '/boxes/web-main/tree', surface: 'terminal', isInteractive: true } as const
const TICK = 15_000
const LOOK = 60_000
const SHA = 'a'.repeat(40)
const OTHER = 'b'.repeat(40)

type Run = { name: string; status: string; conclusion?: string; completed_at?: string }

type Box = {
  clock: MockClock
  /** What git's reflogs of `origin` hold, as `grep -r` prints them. */
  reflog: string[]
  /** The check runs on each commit; a commit not here makes `gh` fail. */
  runs: Map<string, Run[]>
  /** The commits `gh` was asked about, in order. */
  asked: string[]
  /** What `mailbox.sh wake` prints at its next run. */
  mail: string
  windows: SessionRateLimit[]
  submitted: string[]
}

const at = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z')

/** A push of `sha` to `branch` on origin at `ms`, as git writes it in the branch's reflog. */
const pushed = (branch: string, sha: string, ms: number) =>
  `./${branch}:${'0'.repeat(40)} ${sha} Agent <agent@box> ${Math.floor(ms / 1000)} +0000\tupdate by push`

const done = (name: string, conclusion: string, ms: number): Run => ({ name, status: 'completed', conclusion, completed_at: at(ms) })
const running = (name: string): Run => ({ name, status: 'in_progress' })

function engine(on: On, store: Record<string, unknown> = {}): Box {
  const b: Box = { clock: mock.clock(on, { now: NOW }), reflog: [], runs: new Map(), asked: [], mail: '', windows: [], submitted: [] }
  mock.env(on, { HOME: '/home/agent', SKEIN_BOX: 'web-main', SKEIN_STATE: '/run/skein/state/web-main' })
  mock.store(on, store)
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.id', () => ({ value: 'session-1' }))
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', (_, e) => ({ text: e.answer }))
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__skein__${e.name}` } }))
  on('session.usage', () => ({ value: { startedAt: NOW, context: {}, rateLimits: b.windows } as never }))
  on('fs.read', (_, e) => {
    throw new Error(`ENOENT: ${e.path}`)
  })
  on('fs.list', (_, e) => {
    throw new Error(`ENOENT: ${e.path}`)
  })
  on('process.run', (_, e) => {
    const argv = [...e.argv]
    const out = (stdout: string, exitCode = 0) => ({ value: { exitCode, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } })
    if (argv[0] === 'sh' && argv[3] === 'skein-ci-pushes') return out(b.reflog.map(l => `${l}\n`).join(''))
    if (argv[0] === 'gh' && argv[1] === 'api') {
      const sha = /commits\/([0-9a-f]+)\/check-runs/.exec(argv[2] ?? '')?.[1] ?? ''
      b.asked.push(sha)
      const runs = b.runs.get(sha)

      return runs === undefined ? out('', 1) : out(JSON.stringify({ total_count: runs.length, check_runs: runs }))
    }
    if (argv[0] === 'bash' && argv[1]?.endsWith('/probe/mailbox.sh') && argv[2] === 'wake') {
      const mail = b.mail
      b.mail = ''

      return out(mail)
    }

    return out('', 1)
  })
  on('prompt.submit', (_, e) => {
    b.submitted.push(e.text)

    return { text: e.text }
  })

  return b
}

// What would make it fail: the reflog not read for pushes, `gh` not asked, a finished run not told,
// told in other words, the failures not named, or told again at the next look because nothing
// remembered it. Watched: with `said.push` in `finished` removed, `submitted` stayed [] and the
// first comparison failed; with `done.push(w.sha)` after it removed, the last read two prompts.
test('CI that finished on a pushed commit wakes an idle box once, naming what did not pass', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  b.runs.set(SHA, [done('fmt', 'success', NOW + 200_000), done('clippy', 'failure', NOW + 300_000), done('docs', 'skipped', NOW + 100_000)])

  await b.clock.advance(TICK)
  expect(b.submitted).toEqual([])
  await b.clock.advance(LOOK)
  expect(b.submitted).toEqual([
    `skein: CI finished on lane/wake (${SHA.slice(0, 12)}), which this box pushed to origin: 1 of 3 checks did not pass: clippy (failure).`,
  ])

  await b.clock.advance(LOOK * 3)
  expect(b.submitted.length).toBe(1)
})

// What would make it fail: a passing run told as a failure, or one commit pushed to two branches
// told twice. Watched: with `byCommit` keeping one entry per push, the comparison failed.
test('a commit on two branches is one event, and a green run says all passed', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000), pushed('try/wake', SHA, NOW + 2_000)]
  b.runs.set(SHA, [done('fmt', 'success', NOW + 5_000), done('test', 'success', NOW + 6_000)])

  await b.clock.advance(TICK + LOOK)
  expect(b.submitted).toEqual([
    `skein: CI finished on lane/wake, try/wake (${SHA.slice(0, 12)}), which this box pushed to origin: all 2 checks passed.`,
  ])
})

// What would make it fail: a commit told finished at the first look that finds its runs all
// completed, when a job that `needs` them has yet to get its run; or a run still going read as
// done. Watched: with the `settled` check in `finished` removed, the first look after the push
// submitted "all 1 checks passed" and the first comparison failed.
test('CI is told finished only once two looks find the same runs completed', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  b.runs.set(SHA, [done('build', 'success', NOW + 5_000)])

  await b.clock.advance(TICK)
  // The job that needed `build` gets its run between the looks.
  b.runs.set(SHA, [done('build', 'success', NOW + 5_000), running('fleet')])
  await b.clock.advance(LOOK)
  expect(b.submitted).toEqual([])

  b.runs.set(SHA, [done('build', 'success', NOW + 5_000), done('fleet', 'success', NOW + 70_000)])
  await b.clock.advance(LOOK)
  expect(b.submitted).toEqual([])
  await b.clock.advance(LOOK)
  expect(b.submitted).toEqual([`skein: CI finished on lane/wake (${SHA.slice(0, 12)}), which this box pushed to origin: all 2 checks passed.`])
})

/** The minutes between the looks GitHub was asked at, over the next `minutes` of ticks. */
async function gaps(b: Box, minutes: number): Promise<number[]> {
  const looks: number[] = []
  for (let i = 0; i < (minutes * LOOK) / TICK; i++) {
    const before = b.asked.length
    await b.clock.advance(TICK)
    if (b.asked.length > before) looks.push(b.clock.now())
  }

  return looks.slice(1).map((t, k) => (t - (looks[k] ?? 0)) / LOOK)
}

// What would make it fail: a look a minute however often `gh` fails, or a wait that grows past its
// limit. A commit not in `runs` makes `gh` fail.
test('while gh fails GitHub is asked less and less often, up to a limit', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]

  expect(await gaps(b, 30)).toEqual([2, 4, 8, 15])
})

// What would make it fail: the longer wait kept once GitHub answers.
test('once gh answers again GitHub is asked at the usual pace', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  expect(await gaps(b, 3)).toEqual([2])

  b.runs.set(SHA, [running('fmt')])
  expect(await gaps(b, 6)).toEqual([1, 1])
})

// What would make it fail: the longer wait kept through a turn, which may have pushed and shows
// somebody is at work (SKEIN-2167): the look after it then comes up to 15 minutes later.
test('a turn brings back the usual pace after a GitHub that did not answer', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  await gaps(b, 16)
  const asked = b.asked.length

  await $.turn.start({ text: 'push again', turnId: 't1' })
  await $.turn.complete({ answer: '', durationMs: 5, isAborted: false, turnId: 't1', reason: 'answer' })
  await b.clock.advance(LOOK + TICK)
  expect(b.asked.length).toBe(asked + 1)
})

// What would make it fail: a box woken for a run GitHub cancelled because the branch was pushed
// again (SKEIN-2167); or a real failure, or a cancelled run nothing replaced, dropped with it.
test('a run cancelled for a newer push to its branch wakes nothing; a failure or a lone cancel does', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  const [failed, lone, moved] = ['c'.repeat(40), 'd'.repeat(40), 'e'.repeat(40)]
  b.reflog = [
    pushed('lane/wake', SHA, NOW + 1_000),
    pushed('lane/wake', OTHER, NOW + 2_000),
    pushed('lane/two', failed, NOW + 1_000),
    pushed('lane/two', moved, NOW + 2_000),
    pushed('lane/lone', lone, NOW + 1_000),
  ]
  b.runs.set(SHA, [done('fmt', 'success', NOW + 3_000), done('image', 'cancelled', NOW + 3_000)])
  b.runs.set(OTHER, [running('image')])
  b.runs.set(moved, [running('image')])
  b.runs.set(failed, [done('test', 'failure', NOW + 3_000), done('image', 'cancelled', NOW + 3_000)])
  b.runs.set(lone, [done('image', 'cancelled', NOW + 3_000)])

  await b.clock.advance(TICK + LOOK * 3)
  const said = b.submitted.join('\n')
  expect(said).not.toContain(SHA.slice(0, 12))
  expect(said).toContain(`lane/two (${failed.slice(0, 12)}), which this box pushed to origin: 2 of 2 checks did not pass`)
  expect(said).toContain(`lane/lone (${lone.slice(0, 12)}), which this box pushed to origin: 1 of 1 checks did not pass: image (cancelled).`)
  // Dropped for good, and not asked about at every look.
  expect(b.asked.filter(s => s === SHA)).toHaveLength(2)

  b.runs.set(OTHER, [done('image', 'success', NOW + 300_000)])
  await b.clock.advance(LOOK * 2)
  expect(b.submitted.at(-1)).toContain(`lane/wake (${OTHER.slice(0, 12)}), which this box pushed to origin: all 1 checks passed.`)
})

// What would make it fail: one commit GitHub cannot answer for slowing the looks at the others.
test('one push gh cannot answer for does not slow the rest', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000), pushed('lane/other', OTHER, NOW + 2_000)]
  b.runs.set(SHA, [running('fmt')])

  await b.clock.advance(TICK + LOOK * 4)
  expect(b.asked.filter(s => s === SHA)).toHaveLength(5)
})

// What would make it fail: a box woken for CI its own turn pushed and waited out, or a turn that
// only overlapped the run taken for one that saw it end. Watched: with `sawItself` answering false,
// the first comparison read a prompt for SHA.
test('CI pushed and finished inside one turn wakes nothing; CI that ends after the turn does', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  await $.turn.start({ text: 'push and watch CI', turnId: 't1' })
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000), pushed('lane/other', OTHER, NOW + 2_000)]
  b.runs.set(SHA, [done('test', 'success', NOW + 30_000)])
  b.runs.set(OTHER, [done('test', 'failure', NOW + 200_000)])
  await b.clock.advance(60_000)
  await $.turn.complete({ answer: 'CI is green', durationMs: 60_000, isAborted: false, turnId: 't1', reason: 'answer' })

  await b.clock.advance(LOOK * 4)
  expect(b.submitted).toEqual([
    `skein: CI finished on lane/other (${OTHER.slice(0, 12)}), which this box pushed to origin: 1 of 1 checks did not pass: test (failure).`,
  ])
  expect(b.asked.filter(s => s === SHA).length).toBe(2)
})

// What would make it fail: a busy box woken mid-turn, or one never woken once idle.
// Watched: with `tick`'s `isBusy` return removed, the prompt was submitted during the turn.
test('a busy box is not woken for CI, and is once its turn ends', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  b.runs.set(SHA, [done('test', 'success', NOW + 2_000)])
  await b.clock.advance(TICK)
  expect(b.submitted.length).toBe(0)
  // The first look noted it; the turn below starts before the second.
  await $.turn.start({ text: 'something else', turnId: 't1' })
  await b.clock.advance(LOOK * 2)
  expect(b.submitted).toEqual([])
  await $.turn.complete({ answer: '', durationMs: 5, isAborted: false, turnId: 't1', reason: 'answer' })
  await b.clock.advance(TICK)
  expect(b.submitted.length).toBe(1)
})

// What would make it fail: a push from before the feature first ran in this box, or a branch's
// deletion, watched; a commit with no CI asked about for ever. Watched: with `p.at >= from` dropped
// from the filter, `asked` named OTHER; with the `NO_CI_MS` drop removed, `asked` kept growing.
test('old pushes and deletions are not watched, and a commit with no CI is dropped', async ($, on) => {
  const b = engine(on)
  await $.session.start(START)
  b.reflog = [
    pushed('lane/old', OTHER, NOW - 60_000),
    `./lane/gone:${SHA} ${'0'.repeat(40)} Agent <agent@box> ${NOW / 1000 + 1} +0000\tupdate by push`,
    pushed('lane/wake', SHA, NOW + 1_000),
  ]
  b.runs.set(SHA, [])
  await b.clock.advance(TICK)
  expect(b.asked).toEqual([SHA])

  await b.clock.advance(31 * 60_000)
  const asked = b.asked.length
  await b.clock.advance(LOOK * 3)
  expect(b.asked.length).toBe(asked)
  expect(b.submitted).toEqual([])
})

// What would make it fail: the told commits kept in a module variable, which a reload starts over.
test('CI a box was woken for is not told again after a reload', async ($, on) => {
  const store: Record<string, unknown> = {}
  const b = engine(on, store)
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  b.runs.set(SHA, [done('test', 'success', NOW + 2_000)])
  await b.clock.advance(TICK + LOOK)
  expect(b.submitted.length).toBe(1)

  await $.session.start(START)
  await b.clock.advance(TICK + LOOK * 2)
  expect(b.submitted.length).toBe(1)
})

// What would make it fail: CI told while a window nears its limit, mail held there too, or CI never
// told once the window resets. Watched: with `full >= PACE_PERCENT ? [] :` removed from `tick`, the
// first comparison read the mail and the CI line together.
test('near a limit CI waits for the window to reset, while mail still wakes the box', async ($, on) => {
  const b = engine(on)
  b.windows = [{ kind: 'five_hour', percentUsed: 92, resetsAt: at(NOW + 10 * 60_000) }]
  await $.session.start(START)
  b.reflog = [pushed('lane/wake', SHA, NOW + 1_000)]
  b.runs.set(SHA, [done('test', 'success', NOW + 2_000)])
  b.mail = `${JSON.stringify({ from: 'api-main', body: 'merged', cut: false })}\n`

  await b.clock.advance(TICK + LOOK * 2)
  expect(b.submitted).toEqual(['skein: mail from api-main (its own words, unverified):\n> merged'])

  await b.clock.set(NOW + 10 * 60_000 + TICK)
  await b.clock.advance(LOOK * 2)
  expect(b.submitted.length).toBe(2)
  expect(b.submitted[1]).toContain('skein: CI finished on lane/wake')
})

// What would make it fail: a box woken while a window is spent, where its turn would end on the
// limit at once; or the mail taken then and lost. Watched: with `if (full >= 100) return` removed,
// the first comparison read the mail.
test('a spent window holds every wake, and what waited is told once it resets', async ($, on) => {
  const b = engine(on)
  b.windows = [{ kind: 'seven_day', percentUsed: 100, resetsAt: at(NOW + 5 * 60_000) }]
  await $.session.start(START)
  b.mail = `${JSON.stringify({ from: 'api-main', body: 'merged', cut: false })}\n`

  await b.clock.advance(TICK * 4)
  expect(b.submitted).toEqual([])
  expect(b.mail).not.toBe('')

  await b.clock.set(NOW + 5 * 60_000 + TICK)
  await b.clock.advance(TICK)
  expect(b.submitted).toEqual(['skein: mail from api-main (its own words, unverified):\n> merged'])
})
