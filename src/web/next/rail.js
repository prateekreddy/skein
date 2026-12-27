// ---------- the rail ----------
//
// Which repos are open and which fold is `railTree` (cockpit/src/rail.mjs); this only draws it.
const railBody = document.getElementById("railbody");
const tabDotOf = b => tabDot(b, !!NX.boxesAt, st => railDot(st, groupOf));
const railNow = () => railTree(NX.boxes, { repos: NX.repos, archived: NX.archived, open: NX.tabs, folds: NX.folds, filter: NX.filter, asks: inboxAsking(NX.queue), groupOf, engineState: boxEngineState, now: Date.now() });
// The fold key of the archived repos' line; like RAIL_STOPPED, not a legal repo id.
const RAIL_ARCHIVED = " archived";
function railBoxRow(b) {
  const on = NX.place === "box" && NX.box === b.name;
  return `<button type="button" class="rbox${b.open ? " open" : ""}${on ? " on" : ""}" data-box="${esc(b.name)}" title="${esc(b.branch ? `${b.name} · ${b.branch}` : b.name)}">`
    + `<span class="dot ${b.dot}"></span><span class="bn">${esc(b.name)}</span>`
    + `<span class="bnote${b.dot === "attn" ? " bad" : b.dot === "wait" ? " wait" : ""}">${esc(b.note)}</span></button>`;
}
function renderRail() {
  const tree = railNow();
  const open = tree.repos.filter(l => !l.folded);
  const folded = tree.repos.filter(l => l.folded);
  let html = "";
  for (const l of open) {
    html += `<button type="button" class="rrepo" data-repo="${esc(l.repo)}" aria-expanded="true">`
      + `<span class="chev">▾</span><span class="rn">${esc(l.repo || "no repo")}</span>`
      + `<span class="rc">${l.boxes.length}</span></button>`;
    html += l.boxes.map(railBoxRow).join("");
  }
  if (folded.length) {
    if (open.length) html += `<div class="rsep"></div>`;
    html += folded.map(l => `<button type="button" class="rrepo folded" data-repo="${esc(l.repo)}" aria-expanded="false">`
      + `<span class="chev">▸</span><span class="rn">${esc(l.repo || "no repo")}</span>`
      + (l.dot ? `<span class="dot ${l.dot}"></span>` : "")
      + `<span class="rc">${esc(foldedNote(l, !!NX.boxesAt))}</span></button>`).join("");
  }
  if (tree.stopped.boxes.length) {
    html += `<div class="rsep"></div>`;
    html += `<button type="button" class="rrepo${tree.stopped.folded ? " folded" : ""}" data-stopped aria-expanded="${!tree.stopped.folded}">`
      + `<span class="chev">${tree.stopped.folded ? "▸" : "▾"}</span><span class="rn">Stopped boxes</span>`
      + `<span class="rc">${tree.stopped.boxes.length}</span></button>`;
    if (!tree.stopped.folded) html += tree.stopped.boxes.map(railBoxRow).join("");
  }
  // Archived repos (SKEIN-1657): their names only, folded unless opened, each a way to its page.
  if (tree.archived.length && !NX.filter) {
    const shut = NX.folds[RAIL_ARCHIVED] !== false;
    html += `<div class="rsep"></div>`;
    html += `<button type="button" class="rrepo${shut ? " folded" : ""}" data-archived aria-expanded="${!shut}">`
      + `<span class="chev">${shut ? "▸" : "▾"}</span><span class="rn">Archived repos</span>`
      + `<span class="rc">${tree.archived.length}</span></button>`;
    if (!shut) html += tree.archived.map(id => `<button type="button" class="rbox" data-arepo="${esc(id)}">`
      + `<span class="dot stop"></span><span class="bn">${esc(id)}</span><span class="bnote">${esc(NX.archivedNotes[id] || "archived")}</span></button>`).join("");
  }
  // With no repo yet (screen 15) the rail says where repos will be listed, above any archived ones.
  const empty = railEmpty({ filter: NX.filter, boxesRead: !!NX.boxesAt, reposRead: !!NX.reposAt, repos: NX.repos,
    archived: NX.archived, boxes: NX.boxes, listed: !!html });
  if (NX.unread.boxes && !NX.boxesAt) html = unreadNote("the boxes", NX.unread.boxes) + html;
  else if (empty) html = `<div class="rempty" id="railempty">${esc(empty)}</div>` + html;
  redraw(railBody, html);
  // The Inbox's first two groups, each counted as it lists them (inbox.js): what needs you, and the
  // boxes finished and waiting for their next word.
  const groups = ibGroups();
  for (const [id, n] of [["inboxcount", groups.needs.length], ["inboxdone", groups.finished.length]]) {
    const count = document.getElementById(id);
    count.textContent = String(n);
    count.hidden = !n;
  }
  renderPhoneBar(groups.needs.length, groups.finished.length);
  // The heavy jobs running and waiting (`fleetRailCount`), from the list the stream says changed.
  document.getElementById("fleetnote").textContent = fleetRailCount(NX.jobs);
  // Memory (SKEIN-2025): hidden with no repo, and naming the repo whose page it opens.
  const memRepo = memoryPlaceRepo();
  document.getElementById("nav-memories").hidden = !memRepo;
  document.getElementById("memorynote").textContent = memRepo;
  renderStrip();
}

// ---------- the rail folded to a strip (screen 16) ----------
//
// What it shows is `railStrip` (cockpit/src/narrow.mjs); next.css shows it in place of the rail
// between 721px and 900px wide. Drawn with the rail and the gauges, whatever the width, so a window
// made narrower has it ready.
const stripEl = document.getElementById("railstrip");
function renderStrip() {
  const groups = ibGroups();
  const s = railStrip({ count: groups.needs.length, finished: groups.finished.length, tabs: NX.tabs, boxes: NX.boxes, res: NX.res, cpu: fleetCpuGauge(NX.res), mem: fleetMemGauge(NX.res),
    tabDotOf });
  const place = (key, text, label, badge = "") => `<button type="button" class="sicon${NX.place === key ? " on" : ""}" data-strip-place="${key}" title="${esc(label)}" aria-label="${esc(label)}">`
    + `${esc(text)}${badge}</button>`;
  redraw(stripEl, `<span class="sword" aria-hidden="true">sk</span>`
    + place("inbox", "In", ["Inbox", s.count ? `${s.count} need${s.count === 1 ? "s" : ""} you` : "", s.finished ? `${s.finished} finished` : ""].filter(Boolean).join(", "),
      (s.count ? `<span class="scount">${s.count}</span>` : "") + (s.finished ? `<span class="scount more">${s.finished}</span>` : ""))
    + place("fleet", "Fl", "Fleet")
    + (memoryPlaceRepo() ? place("memories", "Me", `Memory: ${memoryPlaceRepo()}`) : "")
    + (s.dots.length ? `<span class="ssep"></span>` : "")
    + s.dots.map(d => `<button type="button" class="sbox${NX.place === "box" && NX.box === d.name ? " on" : ""}" data-strip-box="${esc(d.name)}" title="${esc(d.name)}" aria-label="${esc(d.name)}"><span class="dot ${d.dot}"></span></button>`).join("")
    + `<span class="sgrow"></span>`
    + s.gauges.filter(g => g.hot || NX.gaugesAll).map(g => `<span class="sgauge${g.hot ? " hot" : ""}" title="${esc(g.hint)}">${esc(g.text)}</span>`).join("")
    + place("settings", "⚙", "Settings"));
}
stripEl.addEventListener("click", e => {
  const box = e.target.closest("[data-strip-box]");
  if (box) { openBox(box.dataset.stripBox); return; }
  const p = e.target.closest("[data-strip-place]");
  if (p) (p.dataset.stripPlace === "memories" ? openMemoryPlace() : go(p.dataset.stripPlace));
});
railBody.addEventListener("click", e => {
  const box = e.target.closest("[data-box]");
  if (box) { openBox(box.dataset.box); return; }
  const arepo = e.target.closest("[data-arepo]");
  if (arepo) { openRepo(arepo.dataset.arepo); return; }
  const tree = railNow();
  if (e.target.closest("[data-archived]")) {
    NX.folds[RAIL_ARCHIVED] = NX.folds[RAIL_ARCHIVED] === false;
  } else if (e.target.closest("[data-stopped]")) {
    NX.folds[RAIL_STOPPED] = !tree.stopped.folded;
  } else {
    const repo = e.target.closest("[data-repo]");
    if (!repo) return;
    // The repo's name opens its page (SKEIN-1604); the chevron and the count fold it.
    if (e.target.closest(".rn") && repo.dataset.repo) { openRepo(repo.dataset.repo); return; }
    const line = tree.repos.find(l => l.repo === repo.dataset.repo);
    if (!line) return;
    NX.folds[line.repo] = !line.folded;
  }
  renderRail();
  saveView();
});
const railFilter = document.getElementById("rfilter");
railFilter.addEventListener("input", () => { NX.filter = railFilter.value; renderRail(); });
railFilter.addEventListener("keydown", e => {
  if (e.key === "Escape") { railFilter.value = ""; NX.filter = ""; renderRail(); railFilter.blur(); }
  if (e.key === "Enter") {
    const first = railOrder(railNow())[0];
    if (first) openBox(first);
  }
});
// Memory is a repo's page, so its entry picks the repo (`openMemoryPlace`) rather than only going.
for (const el of document.querySelectorAll(".navi[data-place]")) {
  el.addEventListener("click", () => (el.dataset.place === "memories" ? openMemoryPlace() : go(el.dataset.place)));
}

// ---------- the gauges at the foot of the rail ----------
//
// CPU, memory and disk are the fleet sandbox's (`FleetResources`). CPU is the cores in use now, the
// reading the heavy-job queue starts jobs on (`fleetCpuGauge`, cockpit/src/fleet.mjs; SKEIN-1588);
// memory is what is in use less the file cache the kernel takes back (`fleetMemGauge`; SKEIN-2025).
// The two Claude limits are each window's highest figure across the boxes' status lines (`limGauge`,
// cockpit/src/limits.mjs; SKEIN-1631, SKEIN-1984); no reading is "not read". All five arrive on the event
// stream's `gauges` (`takeGauges`, boot.js; SKEIN-1523), which the server reads every ten seconds
// while a page is open and sends when they changed; nothing here asks on a clock.
//
// A gauge shows by itself only when it is high (GAUGE_HIGH, cockpit/src/narrow.mjs), and the button
// under them shows the rest (SKEIN-2085): a figure nobody has to act on is not worth a glance. Under,
// because the rail's foot stays put and a gauge that turns high would push a button over them up.
const GIB = mib => mib >= 102400 ? Math.round(mib / 1024) : (mib / 1024).toFixed(1);
function gaugeLine(key, pct, value, hint, cls = "", age = "") {
  const p = Math.max(0, Math.min(100, pct || 0));
  const high = p >= GAUGE_HIGH;
  return `<div class="gauge${high ? " hot" : ""}${cls === "none" ? " none" : ""}" title="${esc(hint)}"${high || NX.gaugesAll ? "" : " hidden"}><span class="gk">${esc(key)}</span>`
    + `<span class="gbar"><span class="gfill${cls === "limit" ? " limit" : ""}" style="display:block;width:${p.toFixed(1)}%"></span></span>`
    + `<span class="gv">${esc(value)}${age ? `<span class="gage">${esc(age)}</span>` : ""}</span></div>`;
}
function renderGauges() {
  const r = NX.res;
  const pct = (n, d) => d > 0 ? n * 100 / d : 0;
  const rows = [];
  const cpu = fleetCpuGauge(r);
  rows.push(gaugeLine("CPU", cpu.pct, cpu.value, cpu.hint, cpu.none ? "none" : ""));
  const mem = fleetMemGauge(r);
  rows.push(gaugeLine("Mem", mem.pct, mem.value, mem.hint, mem.none ? "none" : ""));
  if (r && r.disk_total) rows.push(gaugeLine("Disk", pct(r.disk_used, r.disk_total), `${GIB(r.disk_used)}/${GIB(r.disk_total)} GB`,
    "the filesystem holding every box's checkout"));
  else rows.push(gaugeLine("Disk", 0, "no reading", "the fleet sandbox has not answered", "none"));
  const now = Date.now() / 1000;
  for (const which of ["five_hour", "seven_day"]) {
    const g = limGauge(NX.limits, which, now);
    rows.push(gaugeLine(g.key, g.pct, g.value, g.hint, g.none ? "none" : "limit", g.age));
  }
  redraw(document.getElementById("gauges"), rows.join("") + `<button type="button" class="gmore" id="gaugesmore" aria-expanded="${NX.gaugesAll}">`
    + `${NX.gaugesAll ? "Only the high gauges" : "All gauges"}</button>`);
  renderStrip();
}
document.getElementById("gauges").addEventListener("click", e => {
  if (!e.target.closest("#gaugesmore")) return;
  NX.gaugesAll = !NX.gaugesAll;
  renderGauges();
  saveView();
});
// A limit's age and its reset come with the clock, not with a reading.
setInterval(renderGauges, 60000);
// Asked with the machine (`loadMachine`, when the stream says the page fell behind). 204 is "no box
// has seen them", which is null here; a failed ask keeps the last reading up.
async function loadLimits() {
  try {
    const r = await fetch("/api/fleet/claude-limits", { headers: { accept: "application/json" } });
    if (r.status === 204) NX.limits = null;
    else if (r.status === 200) NX.limits = await r.json();
  } catch { /* the last reading stays up */ }
}
