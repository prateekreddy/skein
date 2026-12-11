// ---------- the rail ----------
//
// Which repos are open and which fold is `railTree` (cockpit/src/rail.mjs); this only draws it.
const railBody = document.getElementById("railbody");
const railNow = () => railTree(NX.boxes, { repos: NX.repos, archived: NX.archived, open: NX.tabs, folds: NX.folds, filter: NX.filter, groupOf, engineState: boxEngineState, now: Date.now() });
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
      + `<span class="rc">${esc(foldedNote(l))}</span></button>`).join("");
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
  if (!html) html = `<div class="rempty">${NX.filter ? "No box matches." : NX.boxesAt ? "No boxes yet." : "Reading the fleet…"}</div>`;
  railBody.innerHTML = html;
  // What the Inbox lists, not every row of the queue: a working box is a row there too.
  const n = ibItems().length;   // inbox.js: the queue's items and the fleet's dead logins
  const count = document.getElementById("inboxcount");
  count.textContent = String(n);
  count.hidden = !n;
  const running = NX.jobs && Array.isArray(NX.jobs.jobs) ? NX.jobs.jobs.length : 0;
  document.getElementById("fleetnote").textContent = running ? `${running} job${running === 1 ? "" : "s"}` : "";
}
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
for (const el of document.querySelectorAll(".navi[data-place]")) el.addEventListener("click", () => go(el.dataset.place));

// ---------- the gauges at the foot of the rail ----------
//
// CPU, memory and disk are the fleet sandbox's, from `/api/fleet/resources` (the current cockpit's
// `loadResources`). CPU is the cores in use now, the reading the heavy-job queue starts jobs on
// (`fleetCpuGauge`, cockpit/src/fleet.mjs; SKEIN-1588), so it is asked for every 10 seconds rather
// than with the rest every 30: the sandbox's own figures sit behind a 30-second gate, and the CPU
// figure is read in-process on each answer. The two Claude limits are `/api/fleet/claude-limits`,
// the newest box status line's reading (`limGauge`, cockpit/src/limits.mjs; SKEIN-1631), asked every
// 30 seconds with the rest, which is how often a status line refreshes; no reading is "not read".
const GIB = mib => mib >= 102400 ? Math.round(mib / 1024) : (mib / 1024).toFixed(1);
function gaugeLine(key, pct, value, hint, cls = "") {
  const p = Math.max(0, Math.min(100, pct || 0));
  return `<div class="gauge${p >= 85 ? " hot" : ""}${cls === "none" ? " none" : ""}" title="${esc(hint)}"><span class="gk">${esc(key)}</span>`
    + `<span class="gbar"><span class="gfill${cls === "limit" ? " limit" : ""}" style="display:block;width:${p.toFixed(1)}%"></span></span>`
    + `<span class="gv">${esc(value)}</span></div>`;
}
function renderGauges() {
  const r = NX.res;
  const pct = (n, d) => d > 0 ? n * 100 / d : 0;
  const rows = [];
  const cpu = fleetCpuGauge(r);
  rows.push(gaugeLine("CPU", cpu.pct, cpu.value, cpu.hint, cpu.none ? "none" : ""));
  if (r && r.mem_total) rows.push(gaugeLine("Mem", pct(r.mem_used, r.mem_total), `${GIB(r.mem_used)}/${GIB(r.mem_total)} GB`,
    "the fleet sandbox's memory"));
  else rows.push(gaugeLine("Mem", 0, "no reading", "the fleet sandbox has not answered", "none"));
  if (r && r.disk_total) rows.push(gaugeLine("Disk", pct(r.disk_used, r.disk_total), `${GIB(r.disk_used)}/${GIB(r.disk_total)} GB`,
    "the filesystem holding every box's checkout"));
  else rows.push(gaugeLine("Disk", 0, "no reading", "the fleet sandbox has not answered", "none"));
  const now = Date.now() / 1000;
  for (const which of ["five_hour", "seven_day"]) {
    const g = limGauge(NX.limits, which, now);
    rows.push(gaugeLine(g.key, g.pct, g.value, g.hint, g.none ? "none" : "limit"));
  }
  document.getElementById("gauges").innerHTML = rows.join("");
}
async function loadGauges() {
  try { NX.res = await readJson("/api/fleet/resources"); } catch { /* the last figures stay up */ }
  renderGauges();
}
setInterval(loadGauges, 10000);
// Asked with the machine (`loadMachine`, every 30 seconds). 204 is "no box has seen them", which
// is null here; a failed ask keeps the last reading up.
async function loadLimits() {
  try {
    const r = await fetch("/api/fleet/claude-limits", { headers: { accept: "application/json" } });
    if (r.status === 204) NX.limits = null;
    else if (r.status === 200) NX.limits = await r.json();
  } catch { /* the last reading stays up */ }
}
