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
// Every box this page has seen listed, and the tabs it restored; null until the first list (goneTabs).
let NX_KNOWN_BOXES = null;
async function loadBoxes() {
  try {
    const listed = await readJson("/api/boxes");
    if (!Array.isArray(listed)) return;
    // Without the visiting boxes, which run other machines' jobs and are Fleet's (SKEIN-1799).
    const boxes = personsBoxes(listed);
    NX.boxes = boxes;
    NX.boxesAt = Date.now();
    // A tab for a box this page knew and this list leaves out goes, and the view is saved without
    // it (closeBox). The tabs restored from the saved view are known from the first list on.
    if (!NX_KNOWN_BOXES) NX_KNOWN_BOXES = new Set(NX.tabs);
    for (const name of goneTabs(NX.tabs, boxes, NX_KNOWN_BOXES)) closeBox(name);
    for (const b of boxes) if (b && b.name) NX_KNOWN_BOXES.add(b.name);
    renderAll();
    frAfterBoxes();
    termsWaiting("wait-box");   // a terminal refused for a box that was not there (box.js)
    boxWireOnBoard();           // Wire up held back for a box that was not running (box-settings.js)
  } catch { /* the last list stays up, which is truer than clearing it */ }
}
// As with the Inbox's lists (loadInboxLists): an answer older than one already drawn is dropped, so
// a read sent before an answer and landing after it cannot put the answered item back (SKEIN-1791).
let nxQueueSent = 0, nxQueueDrawn = 0;
async function loadQueue() {
  const ticket = ++nxQueueSent;
  try {
    const body = await readJson("/api/queue");
    if (!body || !Array.isArray(body.waiting) || ticket < nxQueueDrawn) return;
    nxQueueDrawn = ticket;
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
      NX.archivedNotes = Object.fromEntries(repos.filter(r => r.archived).map(r => [r.id, repoRailNote(r)]));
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
  updBoxesMoved();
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

// The keys. Which key is which is cockpit/src/keys.mjs; this only acts, and `NX_KEY_ACTS` is the
// whole of what it acts on: Settings → Keyboard shortcuts lists exactly its keys (keys.js), so an
// action added here is listed there and one the page ignores is not. The tab keys are taken in the
// capture phase so they work while a terminal has the focus; ⌘K and ⌘N reach the bubble listener
// from a terminal because the terminal hands them back (box.js).
const NX_KEY_ACTS = {
  palette: () => (pal.classList.contains("open") && palMode === "" ? closePalette() : openPalette()),
  "new-box": () => (pal.classList.contains("open") && palMode === "new-box" ? closePalette() : openPalette("new-box")),
  "close-dialog": () => closePalette(),
  filter: () => { railFilter.focus(); railFilter.select(); },
  keys: () => openKeySheet(),
  "tab-1": () => jumpTab(1), "tab-2": () => jumpTab(2), "tab-3": () => jumpTab(3),
  "tab-4": () => jumpTab(4), "tab-5": () => jumpTab(5), "tab-6": () => jumpTab(6),
  "tab-7": () => jumpTab(7), "tab-8": () => jumpTab(8), "tab-9": () => jumpTab(9),
  "tab-next": () => stepTab(1),
  "tab-previous": () => stepTab(-1),
};
document.addEventListener("keydown", e => {
  const action = tabShortcutFor(e);
  if (!action || !NX_KEY_ACTS[action]) return;
  e.preventDefault(); e.stopPropagation();
  NX_KEY_ACTS[action]();
}, true);
document.addEventListener("keydown", e => {
  const t = e.target;
  const inTerm = !!t.closest?.(".thost");
  const inField = !inTerm && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable);
  // Any popup, not only the palette (dialog.js): "/" behind Add a repo reached the rail filter.
  const dialogOpen = dlgOpen();
  const action = nextShortcutFor(e, { inTerm, inField, dialogOpen, boxOpen: NX.place === "box" });
  if (!action || !NX_KEY_ACTS[action]) return;
  e.preventDefault();
  // ⌘K and ⌘N open nothing over another popup; the palette's own toggle still closes it. A popup's
  // Escape ("close-dialog") is the dialog layer's, taken before this listener sees it.
  if ((action === "palette" || action === "new-box") && dialogOpen && !pal.classList.contains("open")) return;
  NX_KEY_ACTS[action]();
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
