// ---------- Fleet (SKEIN-1594) ----------
//
// Every box with what it uses now, and the heavy jobs running, waiting and finished. What each row
// and line says is cockpit/src/fleet.mjs (`fleetRows`, `fleetJobs`, `fleetSummary`, `fleetSandbox`); this draws it
// and asks for it.
//
// `/api/fleet/load` measures every box over half a second inside the sandbox, so it is asked for only
// while this page is on screen, every 5 seconds, and never twice at once. The jobs list is the
// queue's last tick, a file read, asked for on the same beat while here (and every 30 s with the
// gauges otherwise, for the rail's count).
const FL = { loads: null, asking: false, by: "state", stopping: new Set() };
try { if (localStorage.getItem("skein.next.fleetby") === "repo") FL.by = "repo"; } catch { /* a convenience */ }

const flUse = c => c
  ? `<div class="fuse" title="${esc(c.hint)}"><span class="fv">${esc(c.text)}</span>`
    + `<span class="gbar"><span class="gfill${c.pct >= 85 ? " hot" : ""}" style="display:block;width:${c.pct.toFixed(1)}%"></span></span></div>`
  : `<span class="fuse none"></span>`;

// A finished job (`ended`) leads its line with how it ended, in that ending's colour.
function flJobLine(l, right, ended) {
  const said = ended
    ? `<span class="fend${ended.tone ? ` ${ended.tone}` : ""}">${esc(ended.end)}</span> · ${esc(ended.rest)}`
    : `${l.first ? `<span class="ffirst">${esc(l.first)}</span> · ` : ""}${esc(l.line)}`;
  return `<div class="fjob" data-job="${esc(l.key)}"><div class="fjt">`
    + `<span class="fjc"><span class="fcmd" title="${esc(l.command)}">${esc(l.cmd)}</span><span class="fwhere">${esc(l.where)}</span></span>`
    + `<span class="fjl">${said}</span></div>${right}</div>`;
}
function flStop(l, word) {
  const busy = FL.stopping.has(l.key);
  return `<button type="button" class="fbtn" data-stop data-box="${esc(l.box)}" data-id="${esc(l.id)}"${busy ? " disabled" : ""}`
    + ` title="${word === "Stop" ? "Kill its processes. The agent is told you stopped it." : "Take it out of the queue. The agent is told you stopped it."}">`
    + `${busy ? "Stopping…" : word}</button>`;
}

function renderFleet() {
  const list = document.getElementById("fleetlist");
  document.getElementById("fleetsub").textContent = fleetSummary(NX.boxes, NX.res);
  for (const b of document.querySelectorAll("#fleetby [data-by]")) b.setAttribute("aria-pressed", String(b.dataset.by === FL.by));
  if (NX.place === "fleet" && FL.loads === null) loadFleet();

  const rows = fleetRows(NX.boxes, FL.loads || [], NX.res, { groupOf, labelOf, engineState: boxEngineState, now: Date.now(), by: FL.by });
  const head = `<div class="frow fhead">${["Box", "Doing now", "CPU cores", "Memory", "Disk", "For"]
    .map((t, i) => `<span class="lab"${i === 5 ? ' style="text-align:right"' : ""}>${t}</span>`).join("")}</div>`;
  const boxes = rows.length
    ? rows.map(r => `<div class="frow" data-row="${esc(r.name)}">`
      + `<div class="fcell"><button type="button" class="fn" data-box="${esc(r.name)}"><span class="dot ${railDot(NX.boxes.find(b => b.name === r.name)?.state, groupOf)}"></span>${esc(r.name)}</button>`
      + `<span class="fw">${esc(r.where)}</span></div>`
      + `<div class="fcell"><span class="fst ${r.tone}">${esc(r.label)}</span><span class="fs" title="${esc(r.doing)}">${esc(r.doing)}</span>`
      + (r.hint ? `<span class="fs fhint">${esc(r.hint)}</span>` : "") + `</div>`
      + flUse(r.cpu) + flUse(r.mem) + flUse(r.disk)
      + `<span class="fa">${esc(r.age)}</span></div>`).join("")
    : `<div class="note">${NX.boxesAt ? "No boxes yet." : "Reading the fleet…"}</div>`;
  const measuring = NX.boxes.length && FL.loads === null ? `<div class="note fmeasure">Measuring each box…</div>` : "";

  // What the sandbox's pulse says (SKEIN-1613), over the boxes, since it is about all of them.
  const ps = fleetSandbox(NX.jobs);
  const pulse = ps
    ? `<div class="fpulse${ps.tone ? ` ${ps.tone}` : ""}" role="status"><b>${esc(ps.title)}</b>`
      + `<span>${esc(ps.text)}</span>${ps.todo ? `<span class="dim">${esc(ps.todo)}</span>` : ""}</div>`
    : "";

  const j = fleetJobs(NX.jobs);
  const sub = (t, n) => `<div class="fsub"><span class="lab">${t}</span><span class="dim fcount">${n}</span></div>`;
  const none = t => `<div class="note">${t}</div>`;
  const jobs = `<div class="fjhead"><span class="fjtitle">Heavy jobs</span><span class="dim">${esc(j.head)}</span></div>`
    + (j.stale && !(ps && ps.tone) ? `<div class="note fstale">The queue is not running: skein has not looked at it for a while, so this may be out of date.</div>` : "")
    + sub("Running", j.running.length)
    + (j.running.length ? j.running.map(l => flJobLine(l, flStop(l, "Stop"))).join("") : none("Nothing running."))
    + sub("Waiting", j.waiting.length)
    + (j.waiting.length ? j.waiting.map(l => flJobLine(l, flStop(l, "Cancel"))).join("") : none("Nothing waiting."))
    + sub("Finished", "last hour")
    + (j.finished.length ? j.finished.map(l => flJobLine({ ...l, line: "" }, `<span class="dim fago">${esc(l.ago)}</span>`, l)).join("") : none("Nothing finished in the last hour."))
    + `<div class="note">A box runs heavy work with <code>skein-job run -- &lt;command&gt;</code>. A job never uses more than its grant; spare cores are lent while nobody waits.</div>`;

  list.innerHTML = `<div class="fpage"><div class="fmain">${pulse}<div class="fscroll">${head}${boxes}</div>${measuring}</div>`
    + `<aside class="fjobs" aria-label="Heavy jobs">${jobs}</aside></div>`;
}

async function loadFleet() {
  if (FL.asking) return;
  FL.asking = true;
  try {
    const [loads, jobs] = await Promise.all([
      readJson("/api/fleet/load").catch(() => null),
      readJson("/api/fleet/jobs").catch(() => null),
    ]);
    if (Array.isArray(loads)) FL.loads = loads;
    else if (FL.loads === null) FL.loads = [];
    if (jobs) NX.jobs = jobs;
  } finally {
    FL.asking = false;
  }
  renderFleet();
  renderRail();
}
setInterval(() => { if (NX.place === "fleet" && !document.hidden) loadFleet(); }, 5000);

document.getElementById("fleetlist").addEventListener("click", async e => {
  const b = e.target.closest("[data-box]:not([data-stop])");
  if (b) { openBox(b.dataset.box); return; }
  const stop = e.target.closest("button[data-stop]");
  if (!stop) return;
  const key = `${stop.dataset.box}/${stop.dataset.id}`;
  FL.stopping.add(key);
  renderFleet();
  try {
    await fetch(`/api/fleet/jobs/${encodeURIComponent(stop.dataset.box)}/${encodeURIComponent(stop.dataset.id)}/stop`, { method: "POST" });
  } catch { /* the next reading says whether it stopped */ }
  FL.stopping.delete(key);
  loadFleet();
});
document.getElementById("fleetby").addEventListener("click", e => {
  const b = e.target.closest("[data-by]");
  if (!b) return;
  FL.by = b.dataset.by === "repo" ? "repo" : "state";
  try { localStorage.setItem("skein.next.fleetby", FL.by); } catch { /* a convenience */ }
  renderFleet();
});
