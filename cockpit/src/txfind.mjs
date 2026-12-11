// Searching a box's transcript on /next (SKEIN-1722): what the search asks, and what its answer
// says, as functions the page draws from.
//
// The search itself is the server's (`transcript::search_transcript`, GET
// `/api/boxes/<name>/transcript/search?q=&who=&scope=`): it reads every line of the session, or of
// every session, where the page only ever holds a window. A hit names its record and its message's
// byte offset, and the page opens the record there, so a match older than the loaded window, or in
// another session, is one click away like any other.

// The query string for one search. `who` is `user`, `assistant` or `both` (the server's `Who`);
// anything else is `both`, the server's own default, rather than a request it would refuse.
export function txFindQuery({ q, who, all } = {}) {
  const side = who === "user" || who === "assistant" ? who : "both";
  return new URLSearchParams({ q: String(q || "").trim(), who: side, scope: all ? "all" : "session" }).toString();
}

// The line over the results: how many, whether the server stopped counting, and across how many
// sessions when every session was asked.
export function txFindHead(d, all) {
  const n = Array.isArray(d && d.hits) ? d.hits.length : 0;
  let head = d && d.capped ? `showing the newest ${n} matches` : n ? `${n} match${n === 1 ? "" : "es"}` : "no matches";
  if (all && d && d.sessions > 1) head += ` in ${d.sessions} sessions`;
  return head;
}

// Which session a hit is in, said only when every session was searched: the box's newest record
// is "this session", any other is named by the start of its id.
export function txFindWhere(hit, d, all) {
  if (!all) return "";
  const s = String(hit && hit.session || "");
  return s && s === (d && d.current) ? "this session" : `session ${s.slice(0, 8)}`;
}

// The way back from a window opened at a found message: to the current session when the window is
// an earlier one, to the latest messages when it stopped short of them, and nothing when it is
// already the live tail.
export function txFindBack(view) {
  if (!view) return "";
  if (view.current === false) return "back to the current session";
  if (view.latest === false) return "back to the latest";
  return "";
}

// Every case-insensitive occurrence of `q` in `text`, as [start, end) pairs, for the page to mark.
// Plain text, the way the server matches: a query's regex characters mean themselves.
export function txFindRanges(text, q) {
  const needle = String(q || "").trim().toLowerCase();
  const hay = String(text || "").toLowerCase();
  const out = [];
  if (!needle) return out;
  for (let i = hay.indexOf(needle); i !== -1; i = hay.indexOf(needle, i + needle.length)) out.push([i, i + needle.length]);
  return out;
}
