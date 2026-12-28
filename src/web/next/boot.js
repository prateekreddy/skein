// ---------- reading the fleet, and the keys ----------
//
// The event stream carries the data (SKEIN-1523): the board rows and the Inbox arrive in it, and a
// route it does not carry is named when its answer changes, so the page asks that one route again
// (`NX_STALE`). The routes below are still read once at the start and after the page's own acts.
//
// Every request that says why it was refused goes through `ask`: the JSON a route answered (null for
// none), or an Error whose message is the reason, with its `status` and the whole `answer`
// (`refusalOf`, cockpit/src/answer.mjs). `init` is fetch's own, with `json` for a body sent as JSON,
// `line` to say only the reason's first line, and `away` for the words when nothing answered, which
// are otherwise `NX_AWAY` and never the browser's own ("Failed to fetch", in Chrome). The method is
// written at each call, where the route check (`tools/route-check.py`) reads it.
const NX_AWAY = "the host is not answering";
// For a request that goes without `ask`: `fetch(…).catch(unanswered)`.
const unanswered = () => { throw new Error(NX_AWAY); };
async function ask(url, init) {
  const text = await (await askFor(url, init)).text();
  return text ? JSON.parse(text) : null;
}
// The same for an answer that is not JSON: the response itself.
async function askFor(url, { json, line, away, ...init } = {}) {
  if (json != null) Object.assign(init, { headers: { "Content-Type": "application/json" }, body: JSON.stringify(json) });
  let r;
  try { r = await fetch(url, init); } catch { throw new Error(away || NX_AWAY); }
  if (r.ok) return r;
  throw Object.assign(new Error(), refusalOf(r.status, r.statusText, await r.text(), line));
}
// The same for a caller that goes on either way: `ok` says which, and a refusal keeps what came with it.
const askEither = (url, init) => ask(url, init).then(d => ({ ...d, ok: true }), e => ({ ...e.answer, ok: false, error: e.message }));
// A read whose refusal is drawn as nothing known. One refused because skein was still starting is
// asked again: every route the page follows is, as after a stream that was down (`follow`).
const readJson = url => ask(url).catch(e => {
  if (e.answer?.starting) missedWhileStarting();
  if (e.status) return null;
  throw e;
});
// A read whose failure is drawn, in skein's own words when it gave some.
const readOrWhy = url => ask(url, { away: "skein did not answer" })
  .catch(e => { throw e.error === "" ? new Error(`skein answered ${e.status} and no reason`) : e; });
// What stands in place of what could not be read: why, and a button that reads it again.
function unreadNote(what, why) {
  return `<div class="note unread" role="status">skein could not read ${esc(what)}: ${esc(why)} <button type="button" class="btn" data-readagain>Try again</button></div>`;
}
document.addEventListener("click", e => {
  if (!e.target.closest?.("[data-readagain]")) return;
  // Drawn as being read until the answer comes, so a second failure is seen to be one.
  NX.unread = { boxes: "", queue: "" };
  renderAll();
  loadBoxes();
  loadQueue();
  if (NX.place === "repo") loadRepoPage(RP.id);
});
// A first read that failed, kept to be drawn where its answer would be. With an answer in hand that
// one stays up instead: it is truer than a reason in its place.
function firstReadFailed(what, had, why) {
  if (had) return;
  NX.unread[what] = why;
  renderAll();
}
// Every box this page has seen listed, and the tabs it restored; null until the first list (goneTabs).
let NX_KNOWN_BOXES = null;
// The board as the server last sent it, visiting boxes and all: a change from the stream names
// boxes of this list, so it is applied to this list (boardAfter). null until the first.
let NX_LISTED = null;
// The reads of the list on their way, each with the board ticks that arrived since it was sent,
// which are applied over its answer (boardOver). An answer older than one already drawn is dropped.
let nxBoxesSent = 0, nxBoxesDrawn = 0;
const NX_BOX_READS = new Map();
async function loadBoxes() {
  const ticket = ++nxBoxesSent;
  const since = [];
  NX_BOX_READS.set(ticket, since);
  try {
    const listed = await readOrWhy("/api/boxes");
    if (!Array.isArray(listed)) throw new Error("its answer was not a list");
    if (ticket < nxBoxesDrawn) return;
    nxBoxesDrawn = ticket;
    const next = boardOver(listed, since, Date.now());
    takeBoxes(next.boxes, next.at);
  } catch (e) { firstReadFailed("boxes", NX.boxesAt, e.message);
  } finally { NX_BOX_READS.delete(ticket); }
}
function takeBoxes(listed, at) {
  NX_LISTED = listed;
  // Without the visiting boxes, which run other machines' jobs and are Fleet's (SKEIN-1799).
  const boxes = personsBoxes(listed);
  const first = !NX.boxesAt;
  NX.boxes = boxes;
  NX.boxesAt = at;
  // A tab for a box this page knew and this list leaves out goes, and the view is saved without
  // it (closeBox). The tabs restored from the saved view are known from the first list on.
  if (!NX_KNOWN_BOXES) NX_KNOWN_BOXES = new Set(NX.tabs);
  for (const name of goneTabs(NX.tabs, boxes, NX_KNOWN_BOXES)) closeBox(name, true);
  for (const b of boxes) if (b && b.name) NX_KNOWN_BOXES.add(b.name);
  renderAll();
  // A repo's page opened before the list came had no box to ask what it would lose.
  if (first && NX.place === "repo" && RP.rec) askRepoLosses(RP);
  frAfterBoxes();
  termsWaiting("wait-box");   // a terminal refused for a box that was not there (box.js)
  boxWireOnBoard();           // Wire up held back for a box that was not running (box-settings.js)
  boxEndOnBoard();            // Stop offered or held back as the box comes up or stops (box-settings.js)
  repoMoveWaitTick();         // a move waiting for the repo's boxes to settle (repo-move.js)
}
// As with the Inbox's lists (loadInboxLists): an answer older than one already drawn is dropped, so
// a read sent before an answer and landing after it cannot put the answered item back (SKEIN-1791).
let nxQueueSent = 0, nxQueueDrawn = 0;
async function loadQueue() {
  const ticket = ++nxQueueSent;
  try {
    const body = await readOrWhy("/api/queue");
    if (!body || ticket < nxQueueDrawn) return;
    nxQueueDrawn = ticket;
    takeQueue(body);
  } catch (e) { firstReadFailed("queue", NX.queueAt, e.message); }
}
// The Inbox from `/api/queue` or from the stream's `queue` event, which carries the same body: the
// rows, and the standing derived from them that the headline says (`inboxHeadline`).
function takeQueue(body) {
  if (!body || !Array.isArray(body.waiting)) return;
  NX.queue = body.waiting;
  NX.standing = body.standing && typeof body.standing === "object" ? body.standing : null;
  NX.queueAt = Date.now();
  renderAll();
}
// The heavy-work queue: the rail's count, Fleet's list, and a move waiting on the repo's jobs.
async function loadJobs() {
  try { const jobs = await readJson("/api/fleet/jobs"); if (jobs) NX.jobs = jobs; } catch { return; /* keeps the last count */ }
  renderRail();
  renderInbox();   // a box with a job queued or running is not silent
  renderFleet();
  repoMoveWaitTick();
}
async function loadRepos() {
  try {
    const repos = await readJson("/api/repos");
    if (Array.isArray(repos)) {
      NX.repos = repos.map(r => r.id).filter(Boolean);
      NX.archived = repos.filter(r => r.archived).map(r => r.id);
      NX.archivedNotes = Object.fromEntries(repos.filter(r => r.archived).map(r => [r.id, repoRailNote(r)]));
      NX.repoSlugs = repos.map(r => ({ id: r.id, slug: r.slug || "" }));
      NX.reposAt = Date.now();
      renderRail();
      // The walk's repo step reads these, so an add from the dialog ticks it (firstrun.js).
      if (NX.place === "setup") drawFirstRun();
    }
  } catch { /* the rail still lists every repo that has a box */ }
}
// The gauges as the routes answer them: only for a page that fell behind the stream (`behind`),
// which is not sent the `gauges` it missed. The stream's own `gauges` is `takeGauges`.
async function loadMachine() {
  try { NX.res = await readJson("/api/fleet/resources"); } catch { NX.res = null; }
  await loadLimits();
  renderGauges();
  renderRail();
  renderFleet();
}
// The loops skein runs by itself, as the stream carries them (`reconcilers`, SKEIN-1523), and as
// `/api/reconcilers` answers for a page that fell behind it.
function takeReconcilers(list) {
  if (!Array.isArray(list)) return;
  NX.reconcilers = list;
  leftRunningLooked(list);
  renderFleet();
}
async function loadReconcilers() {
  try { takeReconcilers((await readJson("/api/reconcilers")).reconcilers); } catch { /* the last list stays up */ }
}
// The rail's gauges as the stream carries them (`gauges`, src/stream.rs's `Gauges`; SKEIN-1523).
function takeGauges(tick) {
  const g = gaugesFrom(tick);
  if (!g) return;
  NX.res = g.res;
  NX.limits = g.limits;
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
// The routes the stream names in a `stale` event, and what asks each again. A route not listed is
// one this page does not show.
const NX_STALE = {
  "/api/repos": () => loadRepos(),
  "/api/fleet/jobs": () => loadJobs(),
  "/api/update": () => { if (updShown()) loadUpdate(true); },
  "/api/update/release": () => loadRelease(),
  "/api/machine/peers": () => fsPeersAgain(),
  "/api/machine/let-in": () => omLetInAgain(),
  "/api/restarts": () => loadRestarts(),
  // The boxes wrote mail; read again only while the reader is open (mailbox.js).
  "/api/mailbox": () => { if (MB.open) loadMailboxReader(); },
};
// The routes an open dialog is waiting on (nxStaleWait), each with the set of what wakes its waits:
// a route of its own, such as one act's, that the stream names when its answer changes (SKEIN-1938).
const NX_WAITS = new Map();
// Until the stream names `route`, or opens again: an event sent while it was down is not sent again,
// so a dialog waiting on one asks its route once more then. Ask the route after calling this, not
// before, or a change between the answer and the wait is missed; `drop()` ends a wait no longer
// wanted.
function nxStaleWait(route) {
  let wake;
  const woken = new Promise(res => {
    wake = () => {
      const set = NX_WAITS.get(route);
      if (set) { set.delete(wake); if (!set.size) NX_WAITS.delete(route); }
      res();
    };
  });
  if (!NX_WAITS.has(route)) NX_WAITS.set(route, new Set());
  NX_WAITS.get(route).add(wake);
  woken.drop = wake;
  return woken;
}
// Every wait a dialog has, for a stream that missed what it would have said.
function nxEveryWait() {
  return [...NX_WAITS.values()].flatMap(set => [...set]);
}
// Failed opens in a row, for the backoff (streamRetryIn); an open stream sets it back to none.
let nxFollowTries = 0;
// The stream failed and has not opened since. A `stale` sent while it was down is not sent again,
// so the open that ends it asks every `NX_STALE` route once (SKEIN-1945): once however many retries
// failed meanwhile, and not on the first open, before which the page reads everything anyway.
let nxStreamLost = false;
// Whether the stream is open now.
let nxStreamOpen = false;
const askEveryRoute = () => { for (const ask of Object.values(NX_STALE)) ask(); };
// A read of this page was refused by a skein still starting (`readJson`). The next open asks every
// route again; a stream that opened before the refusal was read has already asked, so it is asked now.
function missedWhileStarting() {
  if (nxStreamOpen) askEveryRoute(); else nxStreamLost = true;
}
// Since when it has been down, in ms, or 0. Unlike `nxStreamLost` it is about what the page may
// say meanwhile: that skein is not answering, and so not that a box or a repo is gone.
let nxLostAt = 0;
// What was last said while the server is still starting, or is stopped, or null: then the line says that, and at once.
let nxStarting = null;
function sayLost() {
  const el = document.getElementById("lost");
  const now = Date.now();
  const starting = startingLine(nxStarting, !!NX.boxesAt);
  const say = !!nxLostAt && (!!starting || now - nxLostAt >= LOST_SAY_MS);
  el.hidden = !say;
  document.body.classList.toggle("lost", say);
  if (say) el.textContent = starting || lostLine(nxLostAt, !!NX.boxesAt, now, localStamp);
}
// Why the stream is down: a stream that was refused does not say, so a cheap route is asked. A server
// that is starting is asked again every second, so its step stays true and the page is back as soon
// as it is ready.
async function whyLost() {
  try { await ask("/api/fleet/owner", { signal: AbortSignal.timeout(5000) }); nxStarting = null; } catch (e) { nxStarting = e.answer?.starting || e.answer?.stopped ? e.answer : null; }
  sayLost();
  if (nxStarting?.starting) nxFollowTries = 0;
  setTimeout(follow, nxStarting?.starting ? 1000 : streamRetryIn(nxFollowTries++));
}
function follow() {
  const live = document.getElementById("live");
  const events = new EventSource(keyed("/api/events"));
  const tick = e => { try { return JSON.parse(e.data); } catch { return null; } };
  const board = e => {
    const said = tick(e);
    for (const since of NX_BOX_READS.values()) since.push(said);
    const next = boardAfter(NX_LISTED, NX.boxesAt, said, Date.now());
    // A change with no board to apply it to: ask for the board.
    if (next) takeBoxes(next.boxes, next.at); else loadBoxes();
  };
  events.addEventListener("snapshot", board);
  events.addEventListener("changed", board);
  events.addEventListener("queue", e => {
    const body = tick(e);
    // Newer than any `/api/queue` answer still on its way, which is then dropped (loadQueue).
    nxQueueDrawn = nxQueueSent;
    takeQueue(body);
  });
  events.addEventListener("gauges", e => takeGauges(tick(e)));
  events.addEventListener("reconcilers", e => takeReconcilers((tick(e) || {}).reconcilers));
  events.addEventListener("stale", e => { for (const ask of staleAsks(NX_STALE, NX_WAITS, (tick(e) || {}).route)) ask(); });
  // Ticks this page missed: everything the stream carries or names is asked again.
  events.addEventListener("behind", () => {
    loadBoxes();
    loadQueue();
    loadMachine();
    loadReconcilers();
    ptyFreed();
    for (const ask of [...Object.values(NX_STALE), ...nxEveryWait()]) ask();
  });
  // A terminal slot came free: a terminal refused for the cap reopens (box.js).
  events.addEventListener("pty-freed", ptyFreed);
  events.onopen = () => {
    nxStreamOpen = true;
    nxFollowTries = 0;
    for (const wake of nxEveryWait()) wake();
    if (nxStreamLost) {
      nxStreamLost = false;
      nxLostAt = 0;
      nxStarting = null;
      sayLost();
      termsWaiting("skein");
      ptyFreed();
      askEveryRoute();
      if (NX.place === "box") renderBoxHead();
      if (NX.place === "repo" && RP.unread) loadRepoPage(RP.id);
    }
    live.classList.add("on");
    document.getElementById("livetext").textContent = "live";
  };
  // Opened again by the page rather than by EventSource, on a backoff; the opening snapshot and
  // Inbox of the new stream bring the page back up to date, and its open asks the routes it names
  // (`nxStreamLost`).
  events.onerror = () => {
    nxStreamLost = true;
    nxStreamOpen = false;
    if (!nxLostAt) {
      nxLostAt = Date.now();
      // The stream was to bring these; with neither here yet, asking for them says why not.
      if (!NX.boxesAt) loadBoxes();
      if (!NX.queueAt) loadQueue();
      setTimeout(sayLost, LOST_SAY_MS);
      if (NX.place === "box") renderBoxHead();
    }
    live.classList.remove("on");
    document.getElementById("livetext").textContent = "reconnecting";
    events.close();
    whyLost();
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
  filter: () => focusFilter(),
  keys: () => openKeySheet(),
  "tab-1": () => jumpTab(1), "tab-2": () => jumpTab(2), "tab-3": () => jumpTab(3),
  "tab-4": () => jumpTab(4), "tab-5": () => jumpTab(5), "tab-6": () => jumpTab(6),
  "tab-7": () => jumpTab(7), "tab-8": () => jumpTab(8), "tab-9": () => jumpTab(9),
  "tab-next": () => stepTab(1),
  "tab-previous": () => stepTab(-1),
  "tab-move-left": () => nudgeTab(-1),
  "tab-move-right": () => nudgeTab(1),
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
  const inField = !inTerm && keyIsFields(e);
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
else if (NX.place === "box" && NX.tabs.includes(NX.box)) go("box", NX.box);
else go(NX.place === "box" || NX.place === "repo" ? "inbox" : NX.place);
if (NX.place === "memories") openMemories(NX.repo);
phBegin();
document.getElementById("addrepobtn").addEventListener("click", () => openAddRepo());
// The board, the Inbox and the gauges arrive as the stream opens (follow); the jobs are named when
// they move.
loadRepos();
loadJobs();
loadRestarts();
loadRelease();
follow();
