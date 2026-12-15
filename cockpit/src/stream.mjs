// The page's one event stream, `/api/events` (SKEIN-1523): what a tick does to the board the page
// holds, and how long to wait before opening the stream again. Leaf functions only; boot.js keeps
// the EventSource and the timers.
//
// The server's half is `src/stream.rs`: `snapshot` is the whole board, `changed` is the boxes that
// moved and the names of the ones that went, `queue` is the Inbox whole, and `stale` names a route
// whose answer changed and is not carried, so the page asks that route again.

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

// How long to wait before opening the stream again, after `tries` failed opens in a row: soon for a
// blip, then backing off to half a minute so a server that is away is not asked every second.
export const STREAM_RETRY_MS = [1000, 2000, 5000, 10000, 30000];
export function streamRetryIn(tries) {
  const n = Math.max(0, Math.floor(Number(tries) || 0));
  return STREAM_RETRY_MS[Math.min(n, STREAM_RETRY_MS.length - 1)];
}
