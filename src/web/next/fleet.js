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
const FL = { loads: null, asking: false, by: "state", stopping: new Set(), fronting: new Set() };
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
// The loops skein runs by itself, under the heavy jobs (SKEIN-1523): one plain line each, what
// it keeps and how its last pass went (`fleetReconcilers`, cockpit/src/fleet.mjs).
function flReconcilers() {
  const lines = fleetReconcilers(NX.reconcilers, Date.now());
  if (!lines.length) return "";
  return `<div class="fjhead freconhead"><span class="fjtitle">Kept by skein</span><span class="dim">checked by itself, nobody waiting</span></div>`
    + lines.map(r => `<div class="fjob frecon" data-reconciler="${esc(r.name)}"><div class="fjt">`
      + `<span class="fjc"><span class="fcmd">${esc(r.name)}</span><span class="fwhere">${esc(r.keeps)}</span></span>`
      + `<span class="fjl"><span class="fend${r.tone ? ` ${r.tone}` : ""}">${esc(r.said)}</span>`
      + (r.ago ? ` · last ran ${esc(r.ago)}` : "") + `</span></div></div>`).join("");
}
// The loops skein runs by itself that are not on the registry, under the ones that are: what each
// keeps and why it is outside (`fleetOutside`, cockpit/src/fleet.mjs). Read-only, with no last pass.
function flOutside() {
  const lines = fleetOutside(NX.outside);
  if (!lines.length) return "";
  return `<div class="fjhead freconhead"><span class="fjtitle">Also running</span><span class="dim">kept outside the registry, so no last pass is shown</span></div>`
    + lines.map(o => `<div class="fjob frecon" data-outside="${esc(o.name)}"><div class="fjt">`
      + `<span class="fjc"><span class="fcmd">${esc(o.name)}</span><span class="fwhere">${esc(o.keeps)}</span></span>`
      + `<span class="fjl dim">kept outside the registry: ${esc(o.why)}</span></div></div>`).join("");
}
function flStop(l, word) {
  const busy = FL.stopping.has(l.key);
  return `<button type="button" class="fbtn" data-stop data-box="${esc(l.box)}" data-id="${esc(l.id)}"${busy ? " disabled" : ""}`
    + ` title="${word === "Stop" ? "Kill its processes. The agent is told you stopped it." : "Take it out of the queue. The agent is told you stopped it."}">`
    + `${busy ? "Stopping…" : word}</button>`;
}
// The owner's move of a waiting job ahead of every other in the fleet (SKEIN-1890).
function flFront(l) {
  if (!l.front) return "";
  const busy = FL.fronting.has(l.key);
  return `<button type="button" class="fbtn" data-front data-box="${esc(l.box)}" data-id="${esc(l.id)}"${busy ? " disabled" : ""}`
    + ` title="Start it before every other waiting job, whatever box, repo or machine it is from.">`
    + `${busy ? "Moving…" : "Move to front"}</button>`;
}

// This machine's name (SKEIN-1714), the one another machine's take-over page calls it by, with a
// way to give or change it: a fleet set up before first run asked has none, and is shown the
// sandbox's hostname, which is what another machine is told until then. Drawn into its own line,
// and not while it is being edited, so a reading of the boxes does not wipe what is typed.
function drawFleetMachine() {
  const el = document.getElementById("fleetmachine");
  const m = NX.machine;
  if (!el || FL.naming) return;
  const said = FL.machineSaid ? `<span class="fmsaid bad" role="status">${esc(FL.machineSaid)}</span>` : "";
  const html = !m ? ""
    : `<span class="lab">This machine</span>`
      + (m.name ? `<b id="fmname">${esc(m.name)}</b><span class="dim">Another machine taking this fleet over is told this name.</span>`
        : `<span id="fmname" class="dim">No name yet, so another machine taking this fleet over is told the sandbox's own: ${esc(m.hostname)}.</span>`)
      + `<button type="button" class="fbtn" data-machine="edit">${m.name ? "Rename" : "Name it"}</button>${said}`;
  if (el.innerHTML !== html) el.innerHTML = html;
}
function editFleetMachine() {
  const el = document.getElementById("fleetmachine");
  FL.naming = true;
  el.innerHTML = `<label class="lab" for="fmedit">Name for this machine</label>`
    + `<input type="text" id="fmedit" placeholder="mac-studio" autocomplete="off" spellcheck="false" value="${esc((NX.machine && NX.machine.name) || "")}">`
    + `<button type="button" class="fbtn" data-machine="save">Save</button><button type="button" class="fbtn" data-machine="cancel">Cancel</button>`
    + (FL.machineSaid ? `<span class="fmsaid bad" role="status">${esc(FL.machineSaid)}</span>` : "");
  document.getElementById("fmedit").focus();
}
document.getElementById("fleetmachine").addEventListener("click", async e => {
  const b = e.target.closest("[data-machine]");
  if (!b) return;
  const what = b.dataset.machine;
  if (what === "edit") { FL.machineSaid = ""; editFleetMachine(); return; }
  if (what === "cancel") { FL.naming = false; FL.machineSaid = ""; drawFleetMachine(); return; }
  const name = document.getElementById("fmedit").value.trim();
  const problem = firstRunMachineProblem(name);
  if (!problem) {
    b.disabled = true;
    try { await saveMachineName(name); FL.naming = false; FL.machineSaid = ""; drawFleetMachine(); return; }
    catch (err) { FL.machineSaid = err.message; }
  } else FL.machineSaid = problem;
  editFleetMachine();
  document.getElementById("fmedit").value = name;
});
document.getElementById("fleetmachine").addEventListener("keydown", e => {
  if (e.target.id !== "fmedit") return;
  if (e.key === "Enter") document.querySelector('#fleetmachine [data-machine="save"]').click();
  else if (e.key === "Escape") document.querySelector('#fleetmachine [data-machine="cancel"]').click();
});

function renderFleet() {
  if (NX.place === "fleet" && NX.machine === undefined && !FL.machineAsked) {
    FL.machineAsked = true;
    loadMachineName().then(drawFleetMachine);
  }
  drawFleetMachine();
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
    + (j.waiting.length ? j.waiting.map(l => flJobLine(l, flFront(l) + flStop(l, "Cancel"))).join("") : none("Nothing waiting."))
    + sub("Finished", "last hour")
    + (j.finished.length ? j.finished.map(l => flJobLine({ ...l, line: "" }, `<span class="dim fago">${esc(l.ago)}</span>`, l)).join("") : none("Nothing finished in the last hour."))
    + `<div class="note">A box runs heavy work with <code>skein-job run -- &lt;command&gt;</code>. A job never uses more than its grant; spare cores are lent while nobody waits.</div>`
    + flReconcilers()
    + flOutside();

  list.innerHTML = `<div class="fpage"><div class="fmain">${pulse}<div class="fscroll">${head}${boxes}</div>${measuring}</div>`
    + `<aside class="fjobs" aria-label="Heavy jobs">${jobs}</aside></div>`;
}

async function loadFleet() {
  if (FL.asking) return;
  FL.asking = true;
  try {
    // Still asked while Fleet is on screen, though the event stream names `/api/fleet/jobs` when
    // the queue moves (SKEIN-1523): the load is a half-second sample nothing on the server takes
    // unless asked, and "the queue is not running" is the jobs tick NOT turning, which no event
    // from that tick can say.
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
// poll-check: each box's load is a half-second sample nothing takes unless asked, and a stalled
// queue is its tick not turning, which no event from it can say (loadFleet, above).
setInterval(() => { if (NX.place === "fleet" && !document.hidden) loadFleet(); }, 5000);

document.getElementById("fleetlist").addEventListener("click", async e => {
  const b = e.target.closest("[data-box]:not([data-stop]):not([data-front])");
  if (b) { openBox(b.dataset.box); return; }
  const front = e.target.closest("button[data-front]");
  if (front) {
    const key = `${front.dataset.box}/${front.dataset.id}`;
    FL.fronting.add(key);
    renderFleet();
    try {
      await fetch(`/api/fleet/jobs/${encodeURIComponent(front.dataset.box)}/${encodeURIComponent(front.dataset.id)}/front`, { method: "POST" });
    } catch { /* the next reading says whether it moved */ }
    FL.fronting.delete(key);
    loadFleet();
    return;
  }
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
