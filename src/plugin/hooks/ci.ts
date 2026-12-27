// CI finishing on a commit this box pushed wakes the box, once, if it is idle (SKEIN-1368).
//
// An agent that pushes and ends its turn is waiting on CI, and before this it either polled on a
// schedule of its own (`/loop`, `ScheduleWakeup`) or sat idle until someone typed. Now the wake
// (wake.ts) asks this file at its idle ticks for what CI finished since, and tells it in the
// prompt it submits.
//
// * **What was pushed is read from git, not from the agent's commands.** A push updates the
//   remote-tracking ref it pushed to and writes `update by push` in that ref's reflog, whichever
//   worktree it came from: the reflogs of `refs/remotes/` live in the repository's common directory,
//   so a lane's push from `.worktrees/<name>` is there too. Only `origin` is read, the remote the
//   box's checkout is given for its GitHub repository (src/fleet/checkout.rs); a push to the
//   `local` mirror has no CI. A push is watched from the first time this feature ran in the box
//   (`CI_SINCE_KEY`), and for `WATCH_MS` after it was made.
// * **Finished means every check run on the commit is completed, at two looks in a row.** A job
//   that `needs` another gets its check run only once the other ends, so one look can find every run
//   completed with one still to come; a second look `CI_POLL_MS` later that finds the same count, all
//   completed, is the end. A commit with no check run `NO_CI_MS` after its push has no CI, and is
//   dropped. GitHub is asked through `gh`, the box's own shim, with the token skein placed: a token
//   that may not read check runs finds nothing, and the push ages out without a wake.
// * **A GitHub that does not answer is asked less and less often.** After a look where `gh` failed for
//   every push asked about, the wait to the next look doubles, up to `CI_BACKOFF_MAX_MS`; the first
//   answer brings back `CI_POLL_MS`, and so does a turn's start, which may push. A push GitHub alone does not know slows nothing.
// * **Once per commit** (`CI_TOLD_KEY`, in `$.store`, so a reload or a restart does not tell it
//   again). Several branches at one commit are one event and one line.
// * **Not for a commit a newer push replaced and whose CI was cancelled for it** (SKEIN-2167). GitHub
//   cancels a branch's older run when a workflow asks it to (`cancel-in-progress`), and that is no
//   failure. Where every branch the commit went to has been pushed since, and each check that did
//   not pass was cancelled, it is dropped: the newer commit's CI is the one waited on. A check that
//   did fail is told all the same, and so is one cancelled on a commit nothing replaced.
// * **Not when the agent watched it itself.** CI that was pushed and finished inside one turn of the
//   main loop was there to be seen by the turn that pushed it, which may have waited on it: it is
//   marked told and wakes nothing. CI that finished in any other turn, or while idle, wakes.
// * **Held while a usage limit nears** (limit.ts, `paced`): a CI result can wait for the window to
//   reset, and a turn spent on it then is one the owner may want for something else.

import type { EngineInterface } from 'claude-code'

type Engine = EngineInterface

/** How often GitHub is asked about the pushes still watched, at most, while the session is idle. */
export const CI_POLL_MS = 60_000

/** The longest wait between two looks while GitHub answers none of them. */
export const CI_BACKOFF_MAX_MS = 15 * 60_000

/** How long after its push a commit is watched. */
export const WATCH_MS = 12 * 60 * 60 * 1000

/** How long after its push a commit with no check run at all is taken to have no CI. */
export const NO_CI_MS = 30 * 60 * 1000

/** `$.store` key: when this feature first ran in this box, in ms; no push before it is watched. */
export const CI_SINCE_KEY = 'wake.ci.since'

/** `$.store` key: the commits told, or dropped, by sha. */
export const CI_TOLD_KEY = 'wake.ci.told'

/** The pushes looked at in one poll, newest first. */
const MOST = 10

/** The told shas kept. */
const KEEP = 200

/** The failed checks named in one line; the rest are counted. */
const NAMED = 8

/** The conclusions that are not a failure. */
const PASSED = new Set(['success', 'neutral', 'skipped'])

/** One push read from a reflog: the commit, the branch on `origin` it went to, and when, in ms. */
export type Push = { sha: string; branch: string; at: number }

/** One check run, as GitHub's `commits/{sha}/check-runs` gives it, the fields read here. */
type Run = { name: string; status: string; conclusion: string | null; completedAt: number }

let cwd = ''
let lastLook = Number.NEGATIVE_INFINITY
/** The wait from the last look to the next, longer while GitHub does not answer. */
let wait = CI_POLL_MS
/** The main loop's turns this module has seen, oldest first: when each started and ended. */
let turns: { start: number; end: number | null }[] = []
/** Per sha, how many check runs the last look found all completed. */
let settled = new Map<string, number>()

// ------------------------------------------------------------------------------------------------
// The parts wake.ts calls
// ------------------------------------------------------------------------------------------------

export async function onStart($: Engine, checkout: string): Promise<void> {
  cwd = checkout
  lastLook = Number.NEGATIVE_INFINITY
  wait = CI_POLL_MS
  settled = new Map()
  const since = await $.store.get(CI_SINCE_KEY)
  if (typeof since !== 'number') await $.store.set(CI_SINCE_KEY, await $.clock.now())
}

/** A main-loop turn started. */
export async function onTurnStart($: Engine): Promise<void> {
  turns = [...turns, { start: await $.clock.now(), end: null }].slice(-20)
  wait = CI_POLL_MS
}

/** A main-loop turn ended. */
export async function onTurnComplete($: Engine): Promise<void> {
  const last = turns.at(-1)
  if (last !== undefined && last.end === null) last.end = await $.clock.now()
}

/**
 * What CI finished on this box's pushes since the last look, one line per commit, each marked told
 * before it is returned; none when it is not yet time to look again.
 */
export async function finished($: Engine): Promise<string[]> {
  const now = await $.clock.now()
  if (cwd === '' || now - lastLook < wait) return []
  lastLook = now

  const since = await $.store.get(CI_SINCE_KEY)
  const from = Math.max(typeof since === 'number' ? since : now, now - WATCH_MS)
  const told = new Set(await strings($, CI_TOLD_KEY))
  const all = await pushes($)
  // Each branch's newest push: a reflog is in the order it was written.
  const tips = new Map(all.map(p => [p.branch, p.sha]))
  const watched = byCommit(all.filter(p => p.at >= from && !told.has(p.sha))).slice(0, MOST)

  const done: string[] = []
  const said: string[] = []
  let answered = watched.length === 0
  for (const w of watched) {
    const runs = await checkRuns($, w.sha)
    if (runs === null) continue
    answered = true
    if (runs.length === 0) {
      if (now - w.at > NO_CI_MS) done.push(w.sha)
      continue
    }
    if (runs.some(r => r.status !== 'completed')) {
      settled.delete(w.sha)
      continue
    }
    // The second look that finds the same runs all completed is the end; the first only notes it.
    if (settled.get(w.sha) !== runs.length) {
      settled.set(w.sha, runs.length)
      continue
    }
    settled.delete(w.sha)
    done.push(w.sha)
    const at = Math.max(...runs.map(r => r.completedAt))
    const isReplaced = w.branches.every(b => tips.get(b) !== w.sha)
    if (isReplaced && wasOnlyCancelled(runs)) continue
    if (!sawItself(w.at, at)) said.push(toldCi(w.branches, w.sha, runs))
  }
  wait = answered ? CI_POLL_MS : Math.min(wait * 2, CI_BACKOFF_MAX_MS)
  if (done.length > 0) await $.store.set(CI_TOLD_KEY, [...told, ...done].slice(-KEEP))

  return said
}

// ------------------------------------------------------------------------------------------------
// Reading git and GitHub
// ------------------------------------------------------------------------------------------------

/** The reflog lines of `origin`'s remote-tracking refs that a push wrote, as `<branch>:<line>`. */
const PUSHES = [
  'd=$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || exit 0',
  'cd "$d/logs/refs/remotes/origin" 2>/dev/null || exit 0',
  'grep -r -F "update by push" . || true',
].join('\n')

/** This box's pushes to `origin`, as its git recorded them; none when git cannot say. */
export async function pushes($: Engine): Promise<Push[]> {
  let out: string
  try {
    out = (await $.process.run(['sh', '-c', PUSHES, 'skein-ci-pushes'], { cwd, timeoutMs: 10_000 })).stdout
  } catch {
    return []
  }

  return readPushes(out)
}

/**
 * The pushes in `grep -r`'s output over `logs/refs/remotes/origin`: `<path>:<old> <new> <who>
 * <epoch> <tz>\t<message>`. A ref name holds no `:`, so the first one ends the path. A deletion
 * (the new sha all zeroes) is no commit to watch.
 */
export function readPushes(out: string): Push[] {
  const found: Push[] = []
  for (const l of out.split('\n')) {
    const colon = l.indexOf(':')
    if (colon < 0) continue
    const branch = l.slice(0, colon).replace(/^\.\//, '')
    const [head, message] = l.slice(colon + 1).split('\t')
    if (message?.trim() !== 'update by push' || head === undefined) continue
    const words = head.trim().split(/\s+/)
    const sha = words[1] ?? ''
    const epoch = Number(words.at(-2))
    if (!/^[0-9a-f]{40,64}$/.test(sha) || /^0+$/.test(sha) || !Number.isFinite(epoch)) continue
    found.push({ sha, branch, at: epoch * 1000 })
  }

  return found
}

/** The pushes grouped by commit, newest first, each with every branch it went to and its first push. */
function byCommit(all: Push[]): { sha: string; branches: string[]; at: number }[] {
  const by = new Map<string, { sha: string; branches: string[]; at: number }>()
  for (const p of all) {
    const had = by.get(p.sha)
    if (had === undefined) by.set(p.sha, { sha: p.sha, branches: [p.branch], at: p.at })
    else {
      if (!had.branches.includes(p.branch)) had.branches.push(p.branch)
      had.at = Math.min(had.at, p.at)
    }
  }

  return [...by.values()].sort((a, b) => b.at - a.at)
}

/** The check runs on a commit, or null when GitHub could not be asked or did not answer with them. */
async function checkRuns($: Engine, sha: string): Promise<Run[] | null> {
  let out: string
  try {
    const ran = await $.process.run(['gh', 'api', `repos/{owner}/{repo}/commits/${sha}/check-runs?per_page=100`], {
      cwd,
      timeoutMs: 30_000,
    })
    if (ran.exitCode !== 0) return null
    out = ran.stdout
  } catch {
    return null
  }
  let got: unknown
  try {
    got = JSON.parse(out)
  } catch {
    return null
  }
  const list = (got as { check_runs?: unknown } | null)?.check_runs
  if (!Array.isArray(list)) return null

  return list.flatMap(r => {
    if (typeof r !== 'object' || r === null) return []
    const run = r as Record<string, unknown>
    if (typeof run.name !== 'string' || typeof run.status !== 'string') return []
    const at = typeof run.completed_at === 'string' ? Date.parse(run.completed_at) : Number.NaN

    return [
      {
        name: run.name,
        status: run.status,
        conclusion: typeof run.conclusion === 'string' ? run.conclusion : null,
        completedAt: Number.isFinite(at) ? at : 0,
      },
    ]
  })
}

/** Whether some check was cancelled and none that did not pass did so any other way. */
function wasOnlyCancelled(runs: Run[]): boolean {
  const failed = runs.filter(r => r.conclusion === null || !PASSED.has(r.conclusion))

  return failed.length > 0 && failed.every(r => r.conclusion === 'cancelled')
}

/** True when one main-loop turn ran from before the push until after CI finished. */
function sawItself(pushedAt: number, finishedAt: number): boolean {
  // The reflog keeps whole seconds, so the push may read up to a second before its turn began.
  return turns.some(t => t.end !== null && t.start - 1000 <= pushedAt && finishedAt <= t.end)
}

// ------------------------------------------------------------------------------------------------
// What the agent is told
// ------------------------------------------------------------------------------------------------

/** What the agent is told of CI finished on one commit: where it pushed it, and what failed. */
export function toldCi(branches: string[], sha: string, runs: { name: string; conclusion: string | null }[]): string {
  const where = `${branches.map(b => b.replace(/[^\x21-\x7e]/g, '?')).join(', ')} (${sha.slice(0, 12)})`
  const failed = runs.filter(r => r.conclusion === null || !PASSED.has(r.conclusion))
  const head = `skein: CI finished on ${where}, which this box pushed to origin:`
  if (failed.length === 0) return `${head} all ${runs.length} checks passed.`
  const named = failed
    .slice(0, NAMED)
    .map(r => `${r.name.replace(/[^\x20-\x7e]/g, '?').slice(0, 80)} (${r.conclusion ?? 'no conclusion'})`)
  const more = failed.length > NAMED ? `, and ${failed.length - NAMED} more` : ''

  return `${head} ${failed.length} of ${runs.length} checks did not pass: ${named.join(', ')}${more}.`
}

async function strings($: Engine, key: string): Promise<string[]> {
  const v = await $.store.get(key)

  return Array.isArray(v) ? v.filter((s): s is string => typeof s === 'string') : []
}
