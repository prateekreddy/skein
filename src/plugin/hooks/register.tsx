// skein's hooks module: the one file `hooks/hooks.json` names under `modules`.
//
// It composes; it does nothing itself. Each feature is one file beside this one exporting
// `register(on)`, imported under the feature's name and called below in one line. A direct call
// each, not a loop over a list: `claude plugin validate` reads the module's source and refuses a
// call it cannot trace to a function the module declares or imports.
//
// The events more than one feature watches are hooked here, once, bare: a module may hook an event
// without a matcher only once (`claude plugin validate --strict` refuses a second), and one hook
// here says in what order the features hear it. Each calls `next(e)` exactly once, and runs the
// features' parts before or after it, in the order written: after it where a part needs what the
// event settled to (`session.start`, `tool.call`), before it where the part is about the moment the
// event names (`turn.start`, `turn.complete`, `session.measure`, `session.end`, `classic.Stop`). A
// feature whose part fails is passed by and the rest still hear the event. A hook that refuses or rewrites stays
// in its feature file under a matcher of its own (a tool, a command, a component), where the order
// and `next` are the feature's (docs/decisions/skein-is-a-mod.md, "The shape a feature takes").
//
// The command hooks in `hooks.json`, the monitor and the skein-mcp server load beside this module
// unchanged: a command hook is replaced only once its mod version is proven, one at a time
// (docs/decisions/skein-is-a-mod.md).

import type { Register } from 'claude-code'

import { register as allow, onStart as allowStart } from './allow'
import {
  register as attention,
  onEnd as attentionEnd,
  onMeasure as attentionMeasure,
  onStart as attentionStart,
  onStop as attentionStop,
  onToolCall as attentionToolCall,
  onTurnComplete as attentionTurnComplete,
  onTurnStart as attentionTurnStart,
} from './attention'
import { register as band, onStart as bandStart, onTurnComplete as bandTurnComplete } from './band'
import { register as dialog } from './dialog'
import { register as guide, onTurnComplete as guideTurnComplete } from './guide'
import { onStop as housekeepingStop } from './housekeeping'
import { register as identity, onStart as identityStart } from './identity'
import { register as keeper, onStart as keeperStart } from './keeper'
import { onStopFailure as limitStopFailure } from './limit'
import { register as recall, onStart as recallStart } from './recall'
import {
  register as permask,
  onStart as permaskStart,
  onToolCall as permaskToolCall,
  onPermissionRequest as permaskPermissionRequest,
  onTurnComplete as permaskTurnComplete,
} from './permask'
import { register as tracker, onStart as trackerStart, onTurnComplete as trackerTurnComplete } from './tracker'
import { register as walls } from './walls'
import { onStart as wakeStart, onTurnComplete as wakeTurnComplete, onTurnStart as wakeTurnStart } from './wake'

export const register: Register = on => {
  identity(on)
  attention(on)
  band(on)
  keeper(on)
  recall(on)
  permask(on)
  guide(on)
  tracker(on)
  walls(on)
  // After every feature that reads the verdict of `tool.check`, so each of them hears the allow.
  allow(on)

  on('classic.PermissionRequest', ($, e, next) => permaskPermissionRequest($, e, next))

  on('classic.Stop', async ($, e, next) => {
    await quietly(attentionStop($, e))
    const list = await housekeepingStop($, e).catch(() => null)
    const stopped = await next(e)

    // One block reason: a settings hook's beneath (the mailbox's stop-check) is said first.
    return list === null ? stopped : { ...stopped, block: stopped.block ? `${stopped.block}\n\n${list}` : list }
  })

  on('classic.StopFailure', async ($, e, next) => {
    await quietly(limitStopFailure($, e))

    return next(e)
  })

  on('session.start', async ($, e, next) => {
    const started = await next(e)
    await quietly(identityStart($, e))
    await quietly(allowStart($, e))
    await quietly(attentionStart($, e))
    await quietly(bandStart($, e))
    await quietly(keeperStart($, e))
    await quietly(recallStart($))
    await quietly(permaskStart($, e))
    await quietly(trackerStart($, e))
    await quietly(wakeStart($, e))

    return started
  })

  on('turn.start', async ($, e, next) => {
    await quietly(attentionTurnStart($, e))
    await quietly(wakeTurnStart($, e))

    return next(e)
  })

  on('turn.complete', async ($, e, next) => {
    await quietly(attentionTurnComplete($, e))
    await quietly(permaskTurnComplete($, e))
    await quietly(bandTurnComplete($, e))
    await quietly(guideTurnComplete($, e))
    await quietly(trackerTurnComplete($, e))
    await quietly(wakeTurnComplete($, e))

    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    const answered = await next(e)
    await quietly(attentionToolCall($, e, next.origin))
    await quietly(permaskToolCall($, e))

    return answered
  }).catch(($, e, next) => next(e))

  // After the bare `tool.call` hook, so it is the innermost: the agent's question answered from the
  // Inbox returns while the dialog beneath is still open, and every part above still hears the
  // call come back (dialog.ts).
  dialog(on)

  on('session.measure', async ($, e, next) => {
    await quietly(attentionMeasure($, e))

    return next(e)
  })

  on('session.end', async ($, e, next) => {
    await quietly(attentionEnd($, e))

    return next(e)
  })
}

// One feature's part of an event: a failure stays the feature's, and the next part still runs.
async function quietly(part: Promise<void>): Promise<void> {
  try {
    await part
  } catch {
    // Passed by: the event is not the feature's to fail.
  }
}
