// ---------- the tab strip of open boxes ----------
//
// The boxes in hand, above every place, in the order the person put them (SKEIN-1992). The keys are
// `tabShortcutFor`'s (cockpit/src/keys.mjs): ⌥[ and ⌥] step, ⌥1…⌥9 jump, ⌥⇧[ and ⌥⇧] move the open
// tab, and they work from inside a terminal too. A tab is dragged to a new place with the pointer.
const tabsEl = document.getElementById("tabs");
function renderTabs() {
  const strip = NX.tabs.map((name, i) => {
    const b = boxNamed(name);
    const dot = b ? railDot(b.state, groupOf) : "stop";
    const on = NX.place === "box" && NX.box === name;
    const drag = tabDrag && tabDrag.moving && tabDrag.name === name ? " dragging" : "";
    return `<button type="button" class="tab${on ? " on" : ""}${drag}" role="tab" aria-selected="${on}" data-tab="${esc(name)}" title="${esc(name)}${i < 9 ? ` (${glyph(`⌥${i + 1}`)})` : ""}">`
      + `<span class="dot ${dot}"></span><span class="tn">${esc(name)}</span>`
      + `<span class="tx" data-close="${esc(name)}" aria-label="Close ${esc(name)}" title="Close this tab">×</span></button>`;
  }).join("");
  redraw(tabsEl, strip
    + `<button type="button" class="tabadd" id="tabadd" aria-label="Open a box" title="Open a box (${glyph("⌘K")})">+</button>`
    + `<span class="tabgrow"></span>`
    + `<span class="tabkeys"><kbd>${esc(glyph("⌥["))}</kbd> <kbd>${esc(glyph("⌥]"))}</kbd> switch box <kbd>${esc(glyph("⌥1"))}</kbd>…<kbd>${esc(glyph("⌥9"))}</kbd> jump</span>`);
  fitTabs();
  markTabDrop();
}
// In a window between 721px and 900px wide the strip keeps to one row (screen 16): the tabs that fit,
// the open one always among them, and "+N" for the rest, which opens the palette to reach them.
// Which ones fit is `tabsThatFit` (cockpit/src/narrow.mjs), from the widths drawn here.
const TABS_NARROW = window.matchMedia("(min-width: 721px) and (max-width: 900px)");
function fitTabs() {
  if (!TABS_NARROW.matches || !NX.tabs.length) return;
  const tabs = [...tabsEl.querySelectorAll(".tab")];
  const add = document.getElementById("tabadd");
  const more = document.createElement("button");
  more.type = "button";
  more.className = "tabmore";
  more.id = "tabmore";
  more.textContent = `+${tabs.length}`;
  add.before(more);
  const room = tabsEl.clientWidth - add.offsetWidth;
  const fit = tabsThatFit(tabs.map(t => t.offsetWidth), room, more.offsetWidth, NX.place === "box" ? NX.tabs.indexOf(NX.box) : -1);
  tabs.forEach((t, i) => { t.hidden = !fit.shown.includes(i); });
  if (!fit.more) { more.remove(); return; }
  more.textContent = `+${fit.more}`;
  const hidden = NX.tabs.filter((_, i) => !fit.shown.includes(i));
  more.title = `${hidden.join(", ")}: open the palette to reach them`;
  more.setAttribute("aria-label", `${fit.more} more open box${fit.more === 1 ? "" : "es"}: ${hidden.join(", ")}`);
}
TABS_NARROW.addEventListener("change", () => renderTabs());
window.addEventListener("resize", () => { if (TABS_NARROW.matches) renderTabs(); });
tabsEl.addEventListener("click", e => {
  const x = e.target.closest("[data-close]");
  if (x) { e.stopPropagation(); closeBox(x.dataset.close); return; }
  const t = e.target.closest("[data-tab]");
  if (t) { go("box", t.dataset.tab, true); return; }
  if (e.target.closest("#tabadd") || e.target.closest("#tabmore")) openPalette();
});
// Step through the tabs, or jump to the nth (past the end is the last, so ⌥9 is always the last).
function stepTab(d) {
  if (!NX.tabs.length) return;
  const i = NX.place === "box" ? NX.tabs.indexOf(NX.box) : -1;
  const n = i < 0 ? (d > 0 ? 0 : NX.tabs.length - 1) : (i + d + NX.tabs.length) % NX.tabs.length;
  go("box", NX.tabs[n]);
}
function jumpTab(n) {
  if (!NX.tabs.length) return;
  go("box", NX.tabs[Math.min(n, NX.tabs.length) - 1]);
}
// Move the open tab one place left or right (⌥⇧[ / ⌥⇧]), without switching to another.
function nudgeTab(d) {
  if (NX.place !== "box" || !NX.tabs.includes(NX.box)) return;
  putTabs(tabsNudged(NX.tabs, NX.box, d));
}
function putTabs(order) {
  if (order.join("\n") === NX.tabs.join("\n")) return;
  NX.tabs = order;
  renderTabs(); renderRail(); saveView();
}

// ---------- dragging a tab to a new place ----------
//
// With pointer events rather than HTML drag and drop, because the strip is redrawn on every fleet
// list and a drag whose source element is replaced mid-way loses its `dragend`; the state here
// lives outside the elements, and `renderTabs` draws the mark from it. A press on a tab becomes a
// drag once the pointer has moved 5px; until then it is a click. The drop is taken when the pointer
// is let go over the strip, and is the order `tabDropSlot` (cockpit/src/taborder.mjs) gives; let go
// anywhere else, or press Escape, and nothing moves. The `×` closes and is never a handle.
let tabDrag = null;          // { name, x0, y0, moving, slot, id }
function tabDropAt(x, y) {
  const r = tabsEl.getBoundingClientRect();
  if (x < r.left || x > r.right || y < r.top || y > r.bottom) return -1;
  const shown = [...tabsEl.querySelectorAll(".tab:not([hidden])")].map(el => {
    const b = el.getBoundingClientRect();
    return { index: NX.tabs.indexOf(el.dataset.tab), left: b.left, top: b.top, width: b.width, height: b.height };
  }).filter(t => t.index >= 0);
  return tabDropSlot(shown, x, y);
}
// The mark: a bar on the left edge of the tab the drop goes before, or on the right edge of the last
// tab shown when it goes after every one of them.
function markTabDrop() {
  for (const el of tabsEl.querySelectorAll(".tab.dropbefore, .tab.dropafter")) el.classList.remove("dropbefore", "dropafter");
  if (!tabDrag || !tabDrag.moving || tabDrag.slot < 0) return;
  const shown = [...tabsEl.querySelectorAll(".tab:not([hidden])")];
  const before = shown.find(el => NX.tabs.indexOf(el.dataset.tab) >= tabDrag.slot);
  if (before) before.classList.add("dropbefore");
  else if (shown.length) shown[shown.length - 1].classList.add("dropafter");
}
function endTabDrag(commit) {
  const d = tabDrag;
  tabDrag = null;
  document.body.classList.remove("tabdragging");
  // A press that never moved is a click, and the strip is left as it is for the click to land on.
  if (!d || !d.moving) return;
  // The strip is drawn afresh here, on the pointerup and before the mouseup after it, moved or not:
  // the press and the release then land on different elements, so the browser makes no click of
  // them and a drag is never also a click that opens the tab.
  const order = commit && d.slot >= 0 ? tabsMoved(NX.tabs, d.name, d.slot) : NX.tabs;
  if (order.join("\n") !== NX.tabs.join("\n")) putTabs(order);
  else renderTabs();
}
tabsEl.addEventListener("pointerdown", e => {
  if (e.button !== 0 || e.target.closest("[data-close]")) return;
  const t = e.target.closest(".tab[data-tab]");
  if (!t) return;
  tabDrag = { name: t.dataset.tab, x0: e.clientX, y0: e.clientY, moving: false, slot: -1, id: e.pointerId };
});
window.addEventListener("pointermove", e => {
  if (!tabDrag || e.pointerId !== tabDrag.id) return;
  if (!tabDrag.moving) {
    if (Math.hypot(e.clientX - tabDrag.x0, e.clientY - tabDrag.y0) < 5) return;
    tabDrag.moving = true;
    rdRelease();   // not a click any more, so no redraw keeps the tab under it (redraw.js)
    document.body.classList.add("tabdragging");
    window.getSelection()?.removeAllRanges();
  }
  e.preventDefault();
  tabDrag.slot = tabDropAt(e.clientX, e.clientY);
  for (const el of tabsEl.querySelectorAll(".tab[data-tab]")) el.classList.toggle("dragging", el.dataset.tab === tabDrag.name);
  markTabDrop();
});
window.addEventListener("pointerup", e => {
  if (!tabDrag || e.pointerId !== tabDrag.id) return;
  if (tabDrag.moving) tabDrag.slot = tabDropAt(e.clientX, e.clientY);
  endTabDrag(true);
});
window.addEventListener("pointercancel", e => { if (tabDrag && e.pointerId === tabDrag.id) endTabDrag(false); });
window.addEventListener("keydown", e => {
  if (!tabDrag || !tabDrag.moving || e.key !== "Escape") return;
  e.preventDefault(); e.stopPropagation();
  endTabDrag(false);
}, true);
