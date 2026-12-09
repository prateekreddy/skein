// ---------- the tab strip of open boxes ----------
//
// The boxes in hand, above every place (the owner kept the current cockpit's tabs for this). The
// keys are the current cockpit's (`tabShortcutFor`, cockpit/src/keys.mjs): ⌥[ and ⌥] step, ⌥1…⌥9
// jump, and they work from inside a terminal too.
const tabsEl = document.getElementById("tabs");
function renderTabs() {
  const strip = NX.tabs.map((name, i) => {
    const b = boxNamed(name);
    const dot = b ? railDot(b.state, groupOf) : "stop";
    const on = NX.place === "box" && NX.box === name;
    return `<button type="button" class="tab${on ? " on" : ""}" role="tab" aria-selected="${on}" data-tab="${esc(name)}" title="${esc(name)}${i < 9 ? ` (${glyph(`⌥${i + 1}`)})` : ""}">`
      + `<span class="dot ${dot}"></span><span class="tn">${esc(name)}</span>`
      + `<span class="tx" data-close="${esc(name)}" aria-label="Close ${esc(name)}" title="Close this tab">×</span></button>`;
  }).join("");
  tabsEl.innerHTML = strip
    + `<button type="button" class="tabadd" id="tabadd" aria-label="Open a box" title="Open a box (${glyph("⌘K")})">+</button>`
    + `<span class="tabgrow"></span>`
    + `<span class="tabkeys"><kbd>${esc(glyph("⌥["))}</kbd> <kbd>${esc(glyph("⌥]"))}</kbd> switch box <kbd>${esc(glyph("⌥1"))}</kbd>…<kbd>${esc(glyph("⌥9"))}</kbd> jump</span>`;
}
tabsEl.addEventListener("click", e => {
  const x = e.target.closest("[data-close]");
  if (x) { e.stopPropagation(); closeBox(x.dataset.close); return; }
  const t = e.target.closest("[data-tab]");
  if (t) { go("box", t.dataset.tab); return; }
  if (e.target.closest("#tabadd")) openPalette();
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
