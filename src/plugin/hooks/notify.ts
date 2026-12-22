// A native notification when a box stops on something only its owner can answer (SKEIN-1369).
//
// A permission prompt or the agent's own question carried out to the Inbox (permask.ts, dialog.ts)
// raises one notification through the owner's own channel, `$.ui.notify`: their terminal's
// notification sequence, or a host that raises notifications (the desktop app, a phone) when one is
// attached to the session. It names the box, says what is asked, and says that the Inbox can
// answer it as well as the terminal.
//
// Nothing here decides anything. A notification that cannot be sent (notifications turned off, no
// surface) is not retried and is not an error: the Inbox row is still there. Claude Code 2.1.314,
// the build the plugin is pinned to, takes no key and cannot take a notification back, so one
// stays shown after its ask is settled.

import type { EngineInterface } from 'claude-code'

/** The longest part of an ask a notification carries: a line, not the whole command. */
export const NOTIFY_WORDS = 160

/** The words of the notification for an ask that `says` what it asks, its first line. */
export function notifyText(says: string): string {
  const line = says.split('\n')[0]?.trim() ?? ''
  const cut = line.length > NOTIFY_WORDS ? `${line.slice(0, NOTIFY_WORDS - 1)}…` : line
  const closed = /[.?!…]$/.test(cut) ? cut : `${cut}.`

  return `${closed} Answer it in its terminal or in skein's Inbox.`
}

/** Raise the notification for an ask of `box` that `says` what it asks. Never throws. */
export async function notifyAsk($: EngineInterface, box: string, says: string): Promise<void> {
  try {
    await $.ui.notify(notifyText(says), { title: `${box} needs you` })
  } catch {
    // A hook refused it, or the write failed: the Inbox still has the ask.
  }
}
