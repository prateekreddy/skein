// The agent's own question dialog, answered from the cockpit's Inbox as well as in the terminal
// (SKEIN-1369).
//
// When the agent calls `AskUserQuestion`, the engine opens a dialog only the person can answer, and
// it counts a mod's `allow` of that dialog as no answer (the types' `PermissionRequestDecision`), so
// permask.ts's way, answering the `PermissionRequest` beside the dialog, cannot settle it. This hook
// holds the call itself instead:
//
// * **The dialog opens as it always did.** The hook runs `next(e)`, which is the engine drawing the
//   dialog and waiting on the person, and keeps it running while it waits on the owner as well.
//   Whichever answers first is the answer. The person's answer in the terminal is the call's own
//   result, handed up unchanged. The owner's answer is returned as the tool's result with `next`
//   still running, which the engine takes as the hook answering in its place: the dialog beneath is
//   aborted (the types' `tool.call`: "returning with `next` pending aborts what runs beneath").
// * **Carried out the way a permission prompt is.** The ask is a `permission` envelope in the box's
//   own outbox, named for the call (`tool_use_id`), whose tool is `AskUserQuestion` and whose input
//   is the questions as the dialog draws them (permask.ts `carryOut`). The directory says which box
//   asked; skein copies it once and offers the copy.
// * **Answered from where only the host writes.** The owner's answer is read from
//   `$SKEIN_STATE/permission/<id>.json`, under the box's read-only state, and applied only when it
//   names this very call, this tool and these questions word for word, and when every answer it
//   carries is to one of them (`answered` below). Anything else answers nothing, and the dialog
//   stays the only place to answer.
// * **Settled either way.** A call the terminal answered, or a turn that ended, files a withdrawal
//   (permask.ts `settle`), so the Inbox stops offering it and the wait ends; an answer from the Inbox
//   needs none.
// * **The main loop's question only.** A subagent's question is its own dialog's.
//
// Wired in register.tsx after the bare `tool.call` hook, so this hook is the innermost of skein's: a
// result it returns while the dialog is open still reaches every feature's part of `tool.call`
// above it, which is how attention.ts sees the question answered.

import type { EngineInterface, On, ToolCallResult } from 'claude-code'

import { awaitAnswer, canonical, carryOut, placesNow, QUESTION_TOOL, settle } from './permask'
import type { Pending } from './permask'

/** What the model is told when the owner dismissed the question from the Inbox. */
export const DISMISSED = 'The owner dismissed this question from the skein Inbox without answering it.'

/** The longest answer to one question that is applied, as skein records it (`permask::ANSWER_MAX`). */
export const ANSWER_MAX = 4000

const CALL_ID = /^[A-Za-z0-9_-]{1,64}$/

/** The questions of an AskUserQuestion input, as the dialog draws them; none when it has none. */
function questionsOf(input: unknown): Record<string, unknown>[] {
  const qs = typeof input === 'object' && input !== null ? (input as Record<string, unknown>).questions : undefined

  return Array.isArray(qs) ? qs.filter((q): q is Record<string, unknown> => typeof q === 'object' && q !== null) : []
}

/**
 * What the owner's answer makes of the call, or null when it is not an answer to this ask: another
 * id, tool or set of questions, an answer to a question it did not ask, an empty one, or a word that
 * is neither `answer` nor `deny`.
 */
export function answered(answer: unknown, pending: Pending): ToolCallResult | null {
  if (typeof answer !== 'object' || answer === null) return null
  const a = answer as Record<string, unknown>
  if (a.id !== pending.id || a.tool !== QUESTION_TOOL || pending.tool !== QUESTION_TOOL) return null
  if (canonical(a.input ?? null) !== canonical(pending.input)) return null
  if (a.decision === 'deny') return { deny: DISMISSED }
  if (a.decision !== 'answer' || typeof a.answers !== 'object' || a.answers === null) return null
  const questions = questionsOf(pending.input)
  const asked = new Set(questions.map(q => q.question))
  const answers: Record<string, string> = {}
  for (const [question, said] of Object.entries(a.answers as Record<string, unknown>)) {
    if (!asked.has(question) || typeof said !== 'string' || said.trim() === '' || said.length > ANSWER_MAX) return null
    answers[question] = said
  }
  if (Object.keys(answers).length === 0) return null

  return { result: { questions, answers } }
}

/** The line the Inbox and a notification say the ask in: its first question. */
function says(input: unknown): string {
  const qs = questionsOf(input)
  const first = typeof qs[0]?.question === 'string' ? qs[0].question : 'a question'

  return qs.length > 1 ? `${first} (and ${qs.length - 1} more)` : first
}

/**
 * The hook's part before the dialog: the ask carried out, or null where it is not carried out (not
 * an interactive session in a box, a subagent's question, a call with no usable id, no questions,
 * or an outbox that would not take it), and the dialog is the only place to answer.
 */
async function carry($: EngineInterface, id: string | undefined, agentId: string | undefined, questions: unknown): Promise<Pending | null> {
  const where = placesNow()
  const asked = questionsOf({ questions })
  if (where === null || agentId !== undefined || id === undefined || !CALL_ID.test(id) || asked.length === 0) return null
  const pending: Pending = { id, tool: QUESTION_TOOL, input: { questions: asked }, rules: [], agent: '' }

  return (await carryOut($, where, pending, says(pending.input))) ? pending : null
}

/**
 * Whichever answers first: `dialog`, the engine's dialog already running, or the owner. The owner's
 * answer, when it answers this ask, is what the call returns; otherwise the dialog's is.
 */
async function race<R>($: EngineInterface, pending: Pending, dialog: Promise<R>): Promise<R | ToolCallResult> {
  const where = placesNow()
  if (where === null) return dialog
  // Once the owner has answered, the dialog's own end is nobody's to hear.
  dialog.catch(() => undefined)
  const byPerson = dialog.then(
    () => ({ by: 'person' as const }),
    () => ({ by: 'person' as const }),
  )
  const byOwner = awaitAnswer($, where, pending).then(said => ({ by: 'owner' as const, said }))
  const first = await Promise.race([byPerson, byOwner])
  if (first.by === 'owner' && first.said !== null) {
    // Answered in the Inbox: the answer settled it, so no withdrawal, whatever it said.
    await settle($, pending.id, true)
    const result = answered(first.said, pending)
    // An answer that answers nothing leaves the dialog to answer, as it was.
    return result ?? dialog
  }
  // The person answered in the terminal, or the ask was settled some other way: the ask leaves the
  // Inbox and the wait ends.
  await settle($, pending.id)

  return dialog
}

export function register(on: On): void {
  on('tool.call', { tool: QUESTION_TOOL }, async ($, e, next) => {
    const pending = await carry($, e.tool_use_id, e.agentId, e.questions)
    if (pending === null) return next(e)

    return (await race($, pending, next(e))) as Awaited<ReturnType<typeof next>>
  })
}
