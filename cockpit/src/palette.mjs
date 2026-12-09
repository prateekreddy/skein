// The command palette's matching: which commands a typed query keeps, in what order.
//
// The rule is the current cockpit's (`fuzzy` in src/web/app/panels.js): every character of the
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
