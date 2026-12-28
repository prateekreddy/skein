// A box's terminal after its socket closes: what it does next by itself, and what it says
// meanwhile (SKEIN-1730). Leaf functions only; box.js keeps the timers and the sockets.
//
// **A terminal that simply dropped reconnects by itself** on the same backoff `retry` uses
// (the owner's call, SKEIN-1730), rather than waiting for a click. A pane
// waiting for a slot or for its box has no strip of its own: the server's own sentence in the
// terminal already says it reopens on its own, and the pane then does.
//
// The server's half is `src/bin/skein-server/terminal.rs`: `CLOSE_NOTHING_TO_RECONNECT` (4001) on
// every close skein writes on purpose, and the first word of its reason (`AFTER_*`) saying what the
// pane should do instead. Any other code is the connection going away (a browser reports 1006 for a
// socket that died, never a 4xxx).

// Spelled here and in terminal.rs, agreed between the two; tests/ui/closecode.mjs checks it arrives.
export const TERM_NOTHING_TO_RECONNECT = 4001;

// The owner's delays (2026-09-23), for skein's own `retry` and now for a dropped connection too. The
// fifth try ends 223s after the first close, which the words below round to four minutes.
export const TERM_RETRY_MS = [3000, 10000, 30000, 60000, 120000];

// The least time between two automatic tries of one terminal, whatever woke them. A box that is on
// the board but still refused `wait-box` would otherwise be retried on every fleet reload.
export const TERM_RETRY_FLOOR_MS = 3000;

// A socket refused because this page is on an address skein does not serve its sockets to
// (`CLOSE_ORIGIN_REFUSED`, `src/bin/skein-server/door.rs`; SKEIN-1822). Not a 4001: no `AFTER_*`
// word applies, because it is about the page and not the pane, and it lasts until skein-server is
// restarted with another `SKEIN_ALLOWED_ORIGINS`, which nothing on the page can watch for.
export const TERM_ORIGIN_REFUSED = 4003;

const AFTER_WORDS = ["child-ended", "wait-pty", "wait-box", "retry", "not-restored", "no-watch"];

// What a close means: "drop" for a connection that went away, else the server's word. A 4001 whose
// word this page does not know is `no-watch`: the one case where it cannot claim to be watching.
export function termAfterClose(code, reason) {
  if (code === TERM_ORIGIN_REFUSED) return "origin";
  if (code !== TERM_NOTHING_TO_RECONNECT) return "drop";
  const word = String(reason || "").split(" ")[0];
  return AFTER_WORDS.includes(word) ? word : "no-watch";
}

// What the pane does next, given what closed it and how many automatic tries this terminal has
// already had since it was last live.
//
// `cover`: the "not connected" card goes over the pane. Only for a drop; every 4001 left something
//   in the terminal worth reading (a refusal, a finished command's last words).
// `retryIn`: try again after this many ms; 0 for no timed try. `not-restored` (SKEIN-1821: the box's
//   session could not be brought back and the attach failed) is tried on `retry`'s backoff, because
//   each try is what starts the session again.
// `waitFor`: "wait-pty" or "wait-box", tried again when the fleet says the slot or the box is there.
// `offer`: nothing will reopen it by itself, so the page offers Try again.
export function termNext(after, tries) {
  const none = { cover: false, retryIn: 0, waitFor: "", offer: false };
  if (after === "child-ended") return none;
  if (after === "wait-pty" || after === "wait-box") return { ...none, waitFor: after };
  if (after === "drop" || after === "retry" || after === "not-restored") {
    const cover = after === "drop";
    if (tries >= TERM_RETRY_MS.length) return { ...none, cover, offer: true };
    return { ...none, cover, retryIn: TERM_RETRY_MS[tries] };
  }
  return { ...none, offer: true };
}

// What the pane says while it is closed, or null when the terminal itself says all there is.
//
// `next` is the pane's `termNext` answer; `tries` the tries made so far including the pending one;
// `retryAt` when the pending one goes, against `now`. A pane that is trying says when, and has no
// button; a pane that is not offers the button and says why. Never both, never neither.
// `page` is the page's own `location`, which only the "origin" refusal reads.
export function termSays(after, next, tries, retryAt, now, page) {
  if (after === "origin") return termOriginSays(page);
  const of = TERM_RETRY_MS.length;
  const secs = Math.max(0, Math.ceil((retryAt - now) / 1000));
  if (after === "drop") {
    if (next.retryIn) {
      return { title: "terminal not connected",
        body: `Reconnecting by itself: next try in ${secs}s (${tries} of ${of}).`, offer: false };
    }
    return { title: "terminal not connected",
      body: `It tried to reconnect ${of} times over 4 minutes. Try again once skein is reachable.`, offer: true };
  }
  if (after === "retry") {
    if (next.retryIn) {
      return { title: "skein could not open this terminal — trying again",
        body: `It retries on its own: next try in ${secs}s (${tries} of ${of}). Nothing in your box is wrong.`, offer: false };
    }
    return { title: "skein could not open this terminal",
      body: `It tried ${of} times over 4 minutes. Press Try again once the cause above is fixed.`, offer: true };
  }
  // Not "nothing in your box is wrong": what stopped the session is often the person's to fix, and
  // the terminal above says what it is.
  if (after === "not-restored") {
    if (next.retryIn) {
      return { title: "skein could not start this box's session — trying again",
        body: `Each try starts it again: next try in ${secs}s (${tries} of ${of}). Fix what the terminal says and it opens.`, offer: false };
    }
    return { title: "skein could not start this box's session",
      body: `It tried ${of} times over 4 minutes. Press Try again once what the terminal says is fixed.`, offer: true };
  }
  if (next.offer) {
    return { title: "skein could not open this terminal",
      body: "There is no condition to wait for, so nothing will reopen it by itself.", offer: true };
  }
  return null;
}

// The one line an ended terminal ends with: what opens it again, and that this starts the box.
export function termEndedLine(kind) {
  return `This terminal has ended. Press Enter, or click ${kind === "shell" ? "Shell" : "Agent"}, to open it again; that starts the box if it is not running.`;
}

// The same for a box whose first start failed or was stopped, under the server's reason for it.
export function termFailedLine(kind) {
  return `Press Enter, or click ${kind === "shell" ? "Shell" : "Agent"}, to start it again.`;
}

// What a pane refused for the page's origin says. `page.host` is what to put in
// `SKEIN_ALLOWED_ORIGINS`: the host, with the port when the page's address has one. Try again rather than tries of its own, since
// the setting is read when skein-server starts and the page cannot see that happen.
export function termOriginSays(page) {
  const origin = (page && page.origin) || "this address";
  const host = (page && page.host) || "this page's host";
  return { title: "skein does not serve this page's address",
    body: `This page is open at ${origin}, and skein refuses its terminals to an address it does not serve. `
      + "Open the cockpit at its own address instead, the one the install's last words give. "
      + `If a proxy of yours serves skein here, add ${host} to SKEIN_ALLOWED_ORIGINS where skein-server is started, `
      + "restart skein-server, and press Try again. Until you do one or the other, no terminal opens on this page; "
      + "the boxes themselves go on working.", offer: true };
}

// How long until an automatic try may go, in ms, 0 for now: the floor above, per terminal. What woke
// the terminal is not said twice, so a try held back by the floor is made once it is over.
export function termTryIn(lastTriedAt, now) {
  return lastTriedAt ? Math.max(0, lastTriedAt + TERM_RETRY_FLOOR_MS - now) : 0;
}
