// The page's one event stream, `/api/events` (SKEIN-1523): what a tick does to the board the page
// holds, and how long to wait before opening the stream again. Leaf functions only; boot.js keeps
// the EventSource and the timers.
//
// The server's half is `src/stream.rs`: `snapshot` is the whole board, `changed` is the boxes that
// moved and the names of the ones that went, `queue` is the Inbox whole, `gauges` is the rail's
// gauges whole, and `stale` names a route whose answer changed and is not carried, so the page asks
// that route again.

// The board after one tick, or null for a tick that is not about the board, or a change that
// cannot be applied because the page holds no board yet (the caller asks `/api/boxes` then).
//
// `boxes` is the list as the server sent it, before the page leaves out visiting boxes: a change
// names boxes from the whole list, so it is applied to the whole list. `at` is when the held rows
// arrived (ms) and `now` is now. A row the change does not carry keeps its place and is aged by the
// time since it arrived, because `age_secs` is its age at the moment it was sent and `at` moves on
// to `now` for every row: left as it was, a quiet box's age would jump back to when it last arrived.
// New boxes go at the end, in the order the change names them.
export function boardAfter(boxes, at, tick, now) {
  if (!tick || typeof tick !== "object") return null;
  if (tick.event === "snapshot") return { boxes: Array.isArray(tick.boxes) ? tick.boxes : [], at: now };
  if (tick.event !== "changed" || !Array.isArray(boxes)) return null;
  const held = Math.max(0, now - at) / 1000;
  const fresh = new Map((tick.boxes || []).map(b => [b.name, b]));
  const gone = new Set(tick.gone || []);
  const out = [];
  for (const b of boxes) {
    if (gone.has(b.name)) continue;
    if (fresh.has(b.name)) { out.push(fresh.get(b.name)); fresh.delete(b.name); continue; }
    out.push(typeof b.age_secs === "number" ? { ...b, age_secs: b.age_secs + held } : b);
  }
  return { boxes: [...out, ...fresh.values()], at: now };
}

// The board an answer from `/api/boxes` leaves, given the board ticks that arrived while it was on
// its way, oldest first. They are the newer word on the boxes they name, so they are applied over
// it: drawn as it came, a slow answer put a box back to what it was when it was asked, and the
// stream does not send that box again until it changes (SKEIN-2059). The rest of the answer stands,
// since a page that fell behind the stream asks for exactly the changes it missed.
export function boardOver(listed, ticks, now) {
  return ticks.reduce((held, tick) => boardAfter(held.boxes, held.at, tick, now) || held, { boxes: listed, at: now });
}

// The rail's gauges a `gauges` tick carries — `res`, the machine's figures as
// `/api/fleet/resources` answers them, and `limits`, the Claude limits as `/api/fleet/claude-limits`
// does — each null when nothing answered; or null for a tick that is not the gauges.
export function gaugesFrom(tick) {
  if (!tick || typeof tick !== "object" || tick.event !== "gauges") return null;
  return { res: tick.resources ?? null, limits: tick.limits ?? null };
}

// How long to wait before opening the stream again, after `tries` failed opens in a row: soon for a
// blip, then backing off to half a minute so a server that is away is not asked every second.
export const STREAM_RETRY_MS = [1000, 2000, 5000, 10000, 30000];
export function streamRetryIn(tries) {
  const n = Math.max(0, Math.floor(Number(tries) || 0));
  return STREAM_RETRY_MS[Math.min(n, STREAM_RETRY_MS.length - 1)];
}

// How long the stream may be down before the page says so across its top: a server restarted by an
// update is back sooner, and the rail's own "reconnecting" covers that.
export const LOST_SAY_MS = 5000;
// What it says then: since when, at `since` in ms, and that what is on screen is from before it,
// when there is any (`held`). `localStamp` is ago.mjs's.
export function lostLine(since, held, now, localStamp) {
  const stamp = localStamp(since, new Date(since).toDateString() === new Date(now).toDateString());
  return `Not connected to skein since ${stamp}. ${held ? "What is shown is from before that. " : ""}It is trying again by itself.`;
}

// The same across the top when the server answers that it is still starting: `said` is that refusal's
// answer (`starting`, src/bin/skein-server/starting.rs), whose words say which step it is on, and
// what to run when that step has taken too long. Or that it is stopped, with what starts it
// (`stopped_for_owner`, src/server-doorway.py), and the build kept beside it, which that page offers.
// `ends` is what that command ends in the boxes, where it
// ends anything. Null when it is no such answer.
export function startingLine(said, held) {
  const again = () => `To start skein again, run this on your host${said.ends ? `. ${said.ends} The command` : ""}: ${said.command}`;
  const roll = said?.roll ? ` ${said.roll.forward ? "The newer build" : "The build before it"} is kept: reload this page to ${said.roll.forward ? "roll forward" : "roll back"} to it.` : "";
  if (said?.stopped === true) return said.command ? `${said.error}${roll} ${again()}` : said.error;
  if (!said || said.starting !== true) return null;
  return `${said.error} ${held ? "What is shown is from before that. " : ""}`
    + (said.slow && said.command ? again() : "This page goes on by itself when it is ready.");
}

// What a `stale` event naming `route` asks again: the page's own ask for it from `table` (route →
// ask, the routes every page shows) and every wait on it from `waits` (a Map, route → a set of
// asks, the routes an open dialog is waiting on, such as one act's). Nothing for a route neither
// names, or for a tick that named no route.
export function staleAsks(table, waits, route) {
  if (typeof route !== "string") return [];
  return [Object.hasOwn(table, route) ? table[route] : null, ...(waits.get(route) || [])].filter(f => typeof f === "function");
}
