// The order of the open tabs is the person's (SKEIN-1992): drag a tab to where it should go, or move
// the open one with ⌥⇧[ / ⌥⇧]. These say what the new order is; tabs.js measures the strip, draws
// the drop mark and saves the order, which is `NX.tabs` itself, so the saved view keeps it.

// The order with `name` moved to the insertion `slot`: 0 is before the first tab, `tabs.length`
// after the last, and a slot counts the positions with the moved tab still in place, so dropping a
// tab on either of its own edges leaves the order as it was. A name not among the tabs changes
// nothing. Always a new array.
export function tabsMoved(tabs, name, slot) {
  const list = Array.isArray(tabs) ? [...tabs] : [];
  const from = list.indexOf(name);
  const at = Math.max(0, Math.min(list.length, Math.trunc(Number(slot)) || 0));
  if (from < 0) return list;
  list.splice(from, 1);
  list.splice(at > from ? at - 1 : at, 0, name);
  return list;
}

// The order with `name` one place left (`d` < 0) or right (`d` > 0). It stops at either end rather
// than wrapping: a tab moved past the last is still the last.
export function tabsNudged(tabs, name, d) {
  const list = Array.isArray(tabs) ? tabs : [];
  const i = list.indexOf(name);
  if (i < 0 || !d) return [...list];
  return tabsMoved(list, name, d > 0 ? i + 2 : i - 1);
}

// Where a drop at the pointer (`x`, `y`) puts a tab: the insertion slot, in `NX.tabs`' positions.
// `shown` is each tab drawn on the strip, in the strip's order: `{ index, left, top, width,
// height }`, with `index` its position in the list, which a narrow strip that hides tabs behind
// "+N" makes different from its place on screen. A wrapped strip has rows; the drop is in the row
// the pointer is over, or the nearest one. In that row it lands before the first tab whose middle
// the pointer has not passed, and after the row's last tab otherwise. Returns -1 when nothing is
// shown.
export function tabDropSlot(shown, x, y) {
  const tabs = (Array.isArray(shown) ? shown : []).filter(t => t && Number.isInteger(t.index));
  if (!tabs.length) return -1;
  const away = t => (y < t.top ? t.top - y : y > t.top + t.height ? y - (t.top + t.height) : 0);
  const near = Math.min(...tabs.map(away));
  const row = tabs.filter(t => away(t) === near);
  const before = row.find(t => x < t.left + t.width / 2);
  return before ? before.index : row[row.length - 1].index + 1;
}
