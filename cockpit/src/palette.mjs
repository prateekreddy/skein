// The command palette's matching: which commands a typed query keeps, in what order.
//
// The rule is the old page's (`fuzzy` in its panels.js): every character of the
// query appears in the label, in order, ignoring case. Moved here so the new cockpit's palette is
// the same palette and can be tested without a page.

export function paletteFuzzy(q, s) {
  q = String(q || "").toLowerCase();
  s = String(s || "").toLowerCase();
  let i = 0;
  for (const ch of s) if (ch === q[i]) i++;
  return i === q.length;
}

// The commands a query keeps, in the order they were given, which is the order of their sections.
export function paletteMatches(commands, q) {
  const query = String(q || "").trim();
  return (commands || []).filter(c => !query || paletteFuzzy(query, c.label));
}

// The repos ⌘N offers a new box in (SKEIN-1727), in order: every registered repo that is not
// archived (an archived repo's page offers no New box either), sorted, with `here` — the repo
// on screen, or the open box's — moved to the front, so ⌘N then ↵ is a box where you already are.
// A `here` that is archived or not registered is not offered.
export function newBoxRepos(repos, archived, here) {
  const away = new Set(archived || []);
  const ids = [...new Set((repos || []).filter(id => id && !away.has(id)))].sort();
  const i = here ? ids.indexOf(here) : -1;
  if (i > 0) ids.unshift(...ids.splice(i, 1));
  return ids;
}

// What the palette's Inbox command says beside it (SKEIN-1943): the Inbox's own items, counted as
// the Inbox counts them (`ibItems`, inbox.js), never the queue's rows. A working box and a box that
// ended its turn are rows of the queue too, and neither is anything the owner has to answer.
export function paletteInboxMeta(items) {
  const n = Array.isArray(items) ? items.length : 0;
  return n ? `${n} need${n === 1 ? "s" : ""} you` : "";
}
