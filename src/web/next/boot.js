// ---------- reading the fleet, and the keys ----------
//
// The event stream is the trigger and the routes are the data, as on /v2: the stream says
// something moved, and the page asks again. A stream that drops falls back to a timer until it is
// back, so the rail never silently freezes.
async function readJson(url) {
  const r = await fetch(url, { headers: { accept: "application/json" } });
  if (r.status !== 200) return null;
  return r.json();
}
async function loadBoxes() {
  try {
    const boxes = await readJson("/api/boxes");
    if (!Array.isArray(boxes)) return;
    NX.boxes = boxes;
    NX.boxesAt = Date.now();
    renderAll();
    frAfterBoxes();
    termsWaiting("wait-box");   // a terminal refused for a box that was not there (box.js)
  } catch { /* the last list stays up, which is truer than clearing it */ }
}
async function loadQueue() {
  try {
    const body = await readJson("/api/queue");
    if (!body || !Array.isArray(body.waiting)) return;
    NX.queue = body.waiting;
    NX.queueAt = Date.now();
    renderAll();
  } catch { /* the last rows stay up */ }
}
async function loadRepos() {
  try {
    const repos = await readJson("/api/repos");
    if (Array.isArray(repos)) {
      NX.repos = repos.map(r => r.id).filter(Boolean);
      NX.archived = repos.filter(r => r.archived).map(r => r.id);
      NX.repoSlugs = repos.map(r => r.slug).filter(Boolean);
      renderRail();
      // The walk's repo step reads these, so an add from the dialog ticks it (firstrun.js).
      if (NX.place === "setup") drawFirstRun();
    }
  } catch { /* the rail still lists every repo that has a box */ }
}
async function loadMachine() {
  try { NX.res = await readJson("/api/fleet/resources"); } catch { NX.res = null; }
  try { NX.jobs = await readJson("/api/fleet/jobs"); } catch { /* keeps the last count */ }
  await loadLimits();
  renderGauges();
  renderRail();
  renderFleet();
}
function renderAll() {
  renderRail();
  renderTabs();
  renderInbox();
  renderFleet();
  if (NX.place === "box") renderBoxHead();
  if (NX.place === "repo") renderRepo();
  if (NX.place === "setup") drawFirstRun();
}
let nxAskTimer = 0;
function askSoon() {
  clearTimeout(nxAskTimer);
  nxAskTimer = setTimeout(() => { loadBoxes(); loadQueue(); }, 250);
}
function follow() {
  const live = document.getElementById("live");
  const events = new EventSource("/api/events");
  for (const name of ["snapshot", "changed", "behind"]) events.addEventListener(name, askSoon);
  // A terminal slot came free: a terminal refused for the cap reopens (box.js).
  events.addEventListener("pty-freed", () => termsWaiting("wait-pty"));
  events.onopen = () => { live.classList.add("on"); document.getElementById("livetext").textContent = "live"; };
  events.onerror = () => {
    live.classList.remove("on");
    document.getElementById("livetext").textContent = "reconnecting";
    events.close();
    askSoon();
    setTimeout(follow, 4000);
  };
}

// The keys. Which key is which is cockpit/src/keys.mjs; this only acts. The tab keys are taken in
// the capture phase so they work while a terminal has the focus.
document.addEventListener("keydown", e => {
  const action = tabShortcutFor(e);
  if (!action) return;
  e.preventDefault(); e.stopPropagation();
  const nth = /^tab-([1-9])$/.exec(action);
  if (nth) jumpTab(+nth[1]);
  else if (action === "tab-next") stepTab(1);
  else if (action === "tab-previous") stepTab(-1);
}, true);
document.addEventListener("keydown", e => {
  const t = e.target;
  const inTerm = !!t.closest?.(".thost");
  const inField = !inTerm && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable);
  // Any popup, not only the palette (dialog.js): "/" behind Add a repo reached the rail filter.
  const dialogOpen = dlgOpen();
  const action = shortcutFor(e, { inTerm, inField, dialogOpen, boxOpen: NX.place === "box" });
  // ⌘K toggles the palette, and opens nothing over another popup. A popup's Escape ("close-dialog")
  // is the dialog layer's, taken before this listener sees it.
  if (action === "palette") { e.preventDefault(); if (pal.classList.contains("open")) closePalette(); else if (!dialogOpen) openPalette(); }
  else if (action === "filter") { e.preventDefault(); railFilter.focus(); railFilter.select(); }
});

document.getElementById("host").textContent = location.hostname;
loadView();
renderGauges();
renderAll();
if (NX.place === "repo" && NX.repo) openRepo(NX.repo);
else go(NX.place === "box" && !NX.tabs.includes(NX.box) || NX.place === "repo" ? "inbox" : NX.place, NX.box);
if (NX.place === "memories") openMemories(NX.repo);
document.getElementById("addrepobtn").addEventListener("click", () => openAddRepo());
loadBoxes();
loadQueue();
loadRepos();
loadMachine();
setInterval(loadMachine, 30000);
follow();
