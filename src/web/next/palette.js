// ---------- the command palette ----------
//
// The current cockpit's palette (src/web/app/panels.js), with its matching moved to
// cockpit/src/palette.mjs. ⌘K opens it from anywhere, a terminal included.
//
// ⌘N opens the same palette asking only which repo a new box is for (SKEIN-1727): the repo on
// screen, or the open box's, first and selected, so ⌘N ↵ starts a box where you already are. ↵
// goes to that repo's page and presses its New box, so what is said while the box is made, and a
// refusal, is the repo page's own (`newBoxFromRepo`, repo.js) rather than a second copy of it.
const pal = document.getElementById("pal");
const palInput = document.getElementById("pal-input");
const palList = document.getElementById("pal-list");
let palItems = [], palSel = 0, palMode = "";
const palAsk = palInput.getAttribute("placeholder");
function palHereRepo() {
  if (NX.place === "repo") return NX.repo;
  if (NX.place === "box") return boxNamed(NX.box)?.repo || "";
  return "";
}
function palNewBoxCommands() {
  const ids = newBoxRepos(NX.repos, NX.archived, palHereRepo());
  const rows = ids.map(id => ({ sec: "New box in", label: id, run: () => palNewBoxIn(id) }));
  rows.push({ sec: "Or", label: "Add a repo…", run: () => openAddRepo() });
  return rows;
}
function palNewBoxIn(id) {
  if (!(NX.place === "repo" && NX.repo === id)) openRepo(id);
  newBoxFromRepo(id);
}
function palCommands() {
  if (palMode === "new-box") return palNewBoxCommands();
  const places = [
    { sec: "Places", label: "Inbox", meta: NX.queue.length ? `${NX.queue.length} need you` : "", run: () => go("inbox") },
    { sec: "Places", label: "Fleet", run: () => go("fleet") },
    { sec: "Places", label: "Settings", run: () => go("settings") },
    { sec: "Places", label: "Cost", meta: "Settings", run: () => { NX.setting = "cost"; go("settings"); } },
    { sec: "Places", label: "GitHub identities", meta: "Settings", run: () => { NX.setting = "identities"; go("settings"); } },
    { sec: "Places", label: "Update skein", meta: "Settings", run: () => { NX.setting = "update"; go("settings"); } },
    { sec: "Places", label: "Work tracking", meta: "Settings", run: () => { NX.setting = "tracking"; go("settings"); } },
  ];
  const boxes = [...NX.boxes].sort((a, b) => (a.name < b.name ? -1 : 1)).map(b => ({
    sec: "Boxes", label: b.name, meta: labelOf(b.state), dot: railDot(b.state, groupOf), run: () => openBox(b.name),
  }));
  const repos = [...NX.repos].sort().map(id => ({ sec: "Repos", label: id, run: () => openRepo(id) }));
  repos.push(...memoryCommands());
  const acts = [
    { sec: "Actions", label: "Filter boxes", meta: "/", run: () => railFilter.focus() },
    { sec: "Actions", label: "New box…", meta: glyph("⌘N"), run: () => openPalette("new-box") },
    { sec: "Actions", label: "Add a repo…", run: () => openAddRepo() },
    { sec: "Actions", label: "Keyboard shortcuts", meta: "?", run: () => openKeySheet() },
  ];
  acts.push(...mailboxCommands());
  if (NX.place === "box" && NX.box) {
    const name = NX.box;
    acts.unshift({ sec: "Actions", label: `Close the tab for ${name}`, run: () => closeBox(name) });
  }
  return [...boxes, ...repos, ...places, ...acts];
}
function openPalette(mode = "") {
  palMode = mode;
  palInput.setAttribute("placeholder", mode === "new-box" ? "New box in which repo…" : palAsk);
  pal.classList.add("open");
  pal.setAttribute("aria-hidden", "false");
  palInput.value = "";
  renderPal("");
  palInput.focus();
}
function closePalette() {
  pal.classList.remove("open");
  pal.setAttribute("aria-hidden", "true");
  const s = termOnScreen();
  if (s) s.term.focus();
}
function renderPal(q) {
  palItems = paletteMatches(palCommands(), q);
  palSel = 0;
  let html = "", lastSec = null;
  palItems.forEach((c, i) => {
    if (c.sec !== lastSec) { html += `<div class="pal-sec">${esc(c.sec)}</div>`; lastSec = c.sec; }
    html += `<div class="pal-item${i === 0 ? " on" : ""}" data-i="${i}">`
      + (c.dot ? `<span class="dot ${c.dot}"></span>` : `<span class="dot" style="background:transparent"></span>`)
      + `<span class="lbl">${esc(c.label)}</span>${c.meta ? `<span class="meta">${esc(c.meta)}</span>` : ""}</div>`;
  });
  palList.innerHTML = html || `<div class="pal-sec">no matches</div>`;
}
function setPalSel(i) {
  palSel = i;
  for (const el of palList.querySelectorAll(".pal-item")) el.classList.toggle("on", +el.dataset.i === i);
  palList.querySelector(".pal-item.on")?.scrollIntoView({ block: "nearest" });
}
function runPal() {
  const c = palItems[palSel];
  if (!c) return;
  closePalette();
  c.run();
}
palList.addEventListener("mousemove", e => { const el = e.target.closest(".pal-item"); if (el) setPalSel(+el.dataset.i); });
palList.addEventListener("click", e => { const el = e.target.closest(".pal-item"); if (el) { setPalSel(+el.dataset.i); runPal(); } });
palInput.addEventListener("input", () => renderPal(palInput.value));
palInput.addEventListener("keydown", e => {
  if (e.key === "ArrowDown") { e.preventDefault(); setPalSel(Math.min(palSel + 1, palItems.length - 1)); }
  else if (e.key === "ArrowUp") { e.preventDefault(); setPalSel(Math.max(palSel - 1, 0)); }
  else if (e.key === "Enter") { e.preventDefault(); runPal(); }
  else if (e.key === "Escape") { e.preventDefault(); closePalette(); }
});
pal.addEventListener("mousedown", e => { if (e.target === pal) closePalette(); });
document.getElementById("palbtn").addEventListener("click", () => openPalette());
