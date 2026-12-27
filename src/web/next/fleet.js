// ---------- Fleet (SKEIN-1594) ----------
//
// Every box with what it uses now, and the heavy jobs: the machine's cores as one bar across the
// top, the queue under it, the machine's memory as one bar under that (SKEIN-2025), each box's jobs
// on its row, and what finished folded at the foot (SKEIN-1996). What each says is
// cockpit/src/fleet.mjs (`fleetCoresBar`, `fleetMemBar`, `fleetQueue`,
// `fleetBoxJobs`, `fleetFinished`, `fleetRows`, `fleetSummary`, `fleetSandbox`); this draws it and
// asks for it.
//
// `/api/fleet/load` measures every box over half a second inside the sandbox, so it is asked for only
// while this page is on screen, every 5 seconds, and never twice at once. The jobs list is the
// queue's last tick, a file read, asked for on the same beat while here, and otherwise when the
// event stream says it changed (`loadJobs`, boot.js), which is what the rail's count is drawn from.
const FL = { loads: null, asking: false, by: "state", stopping: new Set(), fronting: new Set(), jobSaid: "", finishedOpen: false };
try { if (localStorage.getItem("skein.next.fleetby") === "repo") FL.by = "repo"; } catch { /* a convenience */ }

const flUse = c => c
  ? `<div class="fuse" title="${esc(c.hint)}"><span class="fv">${esc(c.text)}</span>`
    + `<span class="gbar"><span class="gfill${c.pct >= 85 ? " hot" : ""}" style="display:block;width:${c.pct.toFixed(1)}%"></span></span></div>`
  : `<span class="fuse none"></span>`;
const flHue = h => (h == null ? "" : ` style="--hue:${h}"`);

// The cores bar (`fleetCoresBar`): one segment per running job, as wide as its grant, in its box's
// colour; a segment's label is hidden when it does not fit (`flFitLabels`), and its tooltip says
// the same and more either way.
function flBar(bar) {
  if (!bar) return `<div class="note">The machine's cores are not known yet.</div>`;
  const segs = bar.segments.map(s => `<span class="fseg ${s.kind}" data-seg="${esc(s.key)}"${s.box ? ` data-box-of="${esc(s.box)}"` : ""}`
    + ` style="flex:${s.cores} 1 0;${s.hue == null ? "" : `--hue:${s.hue};`}" title="${esc(s.tip)}">`
    + (s.label ? `<span class="fsegl" data-fit>${esc(s.label)}</span>` : "") + `</span>`).join("");
  const has = kind => bar.segments.some(s => s.kind === kind);
  const key = [
    has("idle") && `<span class="fkey"><span class="fseg idle fsw"></span>idle job, its cores lent to waiting ones</span>`,
    has("spare") && `<span class="fkey"><span class="fseg spare fsw"></span>spare cores a job uses while no other runs or waits</span>`,
    has("free") && `<span class="fkey"><span class="fseg free fsw"></span>free</span>`,
  ].filter(Boolean).join("");
  return `<div class="fscale"><b id="fleetscale">${esc(bar.text)}</b><span class="dim">${esc(bar.detail)}</span></div>`
    + `<div class="fbar" role="img" aria-label="${esc(`${bar.text}; ${bar.detail}`)}">${segs}</div>`
    + (key ? `<div class="fkeys">${key}</div>` : "");
}
// The memory bar (`fleetMemBar`, SKEIN-2025), drawn as the cores bar is: one segment per box, in its
// colour, then Docker, the rest in use and what is free.
function flMemBar(bar) {
  if (!bar) return `<div class="note">The machine's memory is not known yet.</div>`;
  const segs = bar.segments.map(s => `<span class="fseg ${s.kind}" data-mseg="${esc(s.key)}"${s.box ? ` data-box-of="${esc(s.box)}"` : ""}`
    + ` style="flex:${s.mib.toFixed(0)} 1 0;${s.hue == null ? "" : `--hue:${s.hue};`}" title="${esc(s.tip)}">`
    + (s.label ? `<span class="fsegl" data-fit>${esc(s.label)}</span>` : "") + `</span>`).join("");
  const has = kind => bar.segments.some(s => s.kind === kind);
  const key = [
    has("docker") && `<span class="fkey"><span class="fseg docker fsw"></span>Docker's containers</span>`,
    has("other") && `<span class="fkey"><span class="fseg other fsw"></span>skein, the sandbox's services and the kernel</span>`,
    has("free") && `<span class="fkey"><span class="fseg free fsw"></span>free</span>`,
  ].filter(Boolean).join("");
  return `<div class="fscale"><b id="fleetmemscale">${esc(bar.text)}</b><span class="dim">${esc(bar.detail)}</span></div>`
    + `<div class="fbar fmembar" role="img" aria-label="${esc(`${bar.text}; ${bar.detail}`)}">${segs}</div>`
    + (key ? `<div class="fkeys">${key}</div>` : "");
}
// After drawing: a segment whose label is wider than it shows its colour alone.
// The labels carry `data-fit`, so this is not a change that makes the next `redraw` rebuild the
// list (redraw.js): what it sets follows from the layout, which the same markup lays out the same.
function flFitLabels() {
  for (const l of document.querySelectorAll("#fleetlist .fsegl")) l.classList.toggle("tight", l.scrollWidth > l.parentElement.clientWidth);
}
window.addEventListener("resize", () => { if (NX.place === "fleet") flFitLabels(); });
// The queue (`fleetQueue`), numbered in the order the jobs will start.
function flQueue(q) {
  if (!q.lines.length) return `<div class="note fqnone">Nothing waiting.</div>`;
  return `<ol class="fqueue" aria-label="Waiting, in the order they start">` + q.lines.map(l => `<li class="fq" data-job="${esc(l.key)}"${flHue(l.hue)}>`
    + `<span class="fqn">${l.n}.</span><span class="fqt"><span class="fqh"><span class="fsw fhue"></span>`
    + `<span title="${esc(l.command)}">${esc(l.head)}</span></span>`
    + (l.why || l.when ? `<span class="fqw">${esc([l.why, l.when].filter(Boolean).join(" · "))}</span>` : "")
    + `</span><span class="fqb">${flFront(l)}${flStop(l, "Cancel")}</span></li>`).join("") + `</ol>`;
}
// A box's own jobs, under its row in the table (`fleetBoxJobs`).
function flBoxJobs(lines) {
  if (!lines || !lines.length) return "";
  return `<div class="fbjobs">` + lines.map(l => `<div class="fbj ${l.kind}" data-job="${esc(l.key)}"${flHue(l.hue)}>`
    + `<span class="fsw fhue"></span><span class="fcmd" title="${esc(l.command)}">${esc(l.cmd)}</span>`
    + `<span class="fbjt">${esc(l.text)}</span>`
    + (l.kind === "waiting" ? "" : flStop(l, "Stop")) + `</div>`).join("") + `</div>`;
}
// What finished in the last hour, each led by how it ended, in that ending's colour.
function flFinishedLine(l) {
  return `<div class="fjob" data-job="${esc(l.key)}"><div class="fjt">`
    + `<span class="fjc"><span class="fcmd" title="${esc(l.command)}">${esc(l.cmd)}</span><span class="fwhere">${esc(l.where)}</span></span>`
    + `<span class="fjl"><span class="fend${l.tone ? ` ${l.tone}` : ""}">${esc(l.end)}</span> · ${esc(l.rest)}</span></div>`
    + `<span class="dim fago">${esc(l.ago)}</span></div>`;
}
// The loops skein runs by itself, at the foot of the page (SKEIN-1523): one plain line each, what
// it keeps and how its last pass went, and for one on a clock of its own why it is
// (`fleetReconcilers`, cockpit/src/fleet.mjs).
function flReconcilers() {
  const lines = fleetReconcilers(NX.reconcilers, Date.now());
  if (!lines.length) return "";
  return `<div class="fjhead freconhead"><span class="fjtitle">Kept by skein</span><span class="dim">checked by itself, nobody waiting</span></div>`
    + lines.map(r => `<div class="fjob frecon" data-reconciler="${esc(r.name)}"><div class="fjt">`
      + `<span class="fjc"><span class="fcmd">${esc(r.name)}</span><span class="fwhere">${esc(r.keeps)}</span></span>`
      + `<span class="fjl"><span class="fend${r.tone ? ` ${r.tone}` : ""}">${esc(r.said)}</span>`
      + (r.ago ? ` · last ran ${esc(r.ago)}` : "")
      + (r.why ? ` · <span class="dim" data-why>on a clock of its own: ${esc(r.why)}</span>` : "")
      + `</span></div></div>`).join("");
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
    + `${busy ? "Moving…" : "Start first"}</button>`;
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
  redraw(el, html);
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
    loadMachineName().then(m => { FL.machineAsked = !!m; drawFleetMachine(); });
  }
  drawFleetMachine();
  const list = document.getElementById("fleetlist");
  document.getElementById("fleetsub").textContent = fleetSummary(NX.boxes, NX.res, !!NX.boxesAt);
  for (const b of document.querySelectorAll("#fleetby [data-by]")) b.setAttribute("aria-pressed", String(b.dataset.by === FL.by));
  if (NX.place === "fleet" && FL.loads === null) loadFleet();

  // What the sandbox's pulse says (SKEIN-1613), first, since it is about everything under it.
  const ps = fleetSandbox(NX.jobs);
  const pulse = ps
    ? `<div class="fpulse${ps.tone ? ` ${ps.tone}` : ""}" role="status"><b>${esc(ps.title)}</b>`
      + `<span>${esc(ps.text)}</span>${ps.todo ? `<span class="dim">${esc(ps.todo)}</span>` : ""}</div>`
    : "";

  // The heavy jobs: the cores bar, then the queue.
  const q = fleetQueue(NX.jobs);
  const heavy = `<section class="fheavy" aria-label="Heavy jobs">`
    + `<div class="fhtitle"><span class="fjtitle">Heavy jobs</span>`
    + `<span class="dim">A box runs heavy work with <code>skein-job run -- &lt;command&gt;</code>; a job never uses more than its grant while another runs or waits.</span></div>`
    + (q.stale && !(ps && ps.tone) ? `<div class="note fstale">The queue is not running: skein has not looked at it for a while, so this may be out of date.</div>` : "")
    + (NX.jobs && NX.jobs.unread ? `<div class="note fstale" id="fqueueunread">${esc(cannotRead(NX.jobs.unread))}</div>` : "")
    + flBar(fleetCoresBar(NX.jobs, NX.res))
    + (FL.jobSaid ? `<div class="note fstale" id="fleetjobsaid" role="status">${esc(FL.jobSaid)}</div>` : "")
    + `<div class="fsub"><span class="lab">Waiting</span><span class="dim fcount">${q.lines.length}</span></div>`
    + flQueue(q) + `</section>`;

  // Memory, the same way: what each box holds against the machine (SKEIN-2025).
  const memory = `<section class="fheavy fmemory" aria-label="Memory">`
    + `<div class="fhtitle"><span class="fjtitle">Memory</span>`
    + `<span class="dim">What each box holds that the kernel cannot take back, which is the memory that runs out. File cache is not counted.</span></div>`
    + flMemBar(fleetMemBar(NX.res, FL.loads)) + `</section>`;

  // The boxes, each with its own jobs under it; a job whose box is not in the list (another
  // machine's, run here in a visiting box) gets a row of its own, so nothing running is missed.
  const rows = fleetRows(NX.boxes, FL.loads || [], NX.res, { groupOf, labelOf, engineState: boxEngineState, stamp: localStamp, now: Date.now(), by: FL.by });
  const own = fleetBoxJobs(NX.jobs);
  const head = `<div class="frow fhead">${["Box", "Doing now", "CPU cores", "Memory", "Disk", "Last report"]
    .map((t, i) => `<span class="lab"${i === 5 ? ' style="text-align:right"' : ""}>${t}</span>`).join("")}</div>`;
  const boxes = rows.length
    ? rows.map(r => `<div class="frow" data-row="${esc(r.name)}">`
      + `<div class="fcell"><button type="button" class="fn" data-box="${esc(r.name)}"><span class="dot ${railDot(NX.boxes.find(b => b.name === r.name)?.state, groupOf)}"></span>${esc(r.name)}</button>`
      + `<span class="fw">${esc(r.where)}</span></div>`
      + `<div class="fcell"><span class="fst ${r.tone}">${esc(r.label)}</span><span class="fs" title="${esc(r.doing)}">${esc(r.doing)}</span>`
      + (r.hint ? `<span class="fs fhint">${esc(r.hint)}</span>` : "") + `</div>`
      + flUse(r.cpu) + flUse(r.mem) + flUse(r.disk)
      + `<span class="fa">${esc(r.age)}</span>${flBoxJobs(own[r.name])}</div>`).join("")
    : NX.unread.boxes && !NX.boxesAt ? unreadNote("the boxes", NX.unread.boxes)
    : `<div class="note">${NX.boxesAt ? "No boxes yet." : "Reading the fleet…"}</div>`;
  const listed = new Set(rows.map(r => r.name));
  const strays = Object.keys(own).filter(b => NX.boxesAt && !listed.has(b)).sort().map(b => `<div class="frow fstray" data-row="${esc(b)}">`
    + `<div class="fcell"><span class="fn">${esc(b)}</span><span class="fw">not one of this machine's boxes</span></div>`
    + `${flBoxJobs(own[b])}</div>`).join("");
  const measuring = NX.boxes.length && FL.loads === null ? `<div class="note fmeasure">Measuring each box…</div>` : "";

  // What finished in the last hour, folded until opened.
  const done = fleetFinished(NX.jobs);
  const finished = `<div class="ffin"><button type="button" class="ffold" data-finished aria-expanded="${FL.finishedOpen}">`
    + `<span class="chev">${FL.finishedOpen ? "▾" : "▸"}</span><span class="lab">Finished in the last hour</span><span class="dim fcount">${done.length}</span></button>`
    + (FL.finishedOpen ? `<div class="ffinlist">${done.length ? done.map(flFinishedLine).join("") : `<div class="note">Nothing finished in the last hour.</div>`}</div>` : "")
    + `</div>`;

  redraw(list, `<div class="fpage">${pulse}${heavy}${memory}${leftRunningPart()}<div class="fscroll">${head}${boxes}${strays}</div>${measuring}${finished}${flReconcilers()}</div>`);
  flFitLabels();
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
// On a clock: each box's load is a half-second sample nothing takes unless asked, and a stalled
// queue is its tick not turning, which no event from it can say (loadFleet, above).
setInterval(() => { if (NX.place === "fleet" && !document.hidden) loadFleet(); }, 5000);

// Send the owner's press on a job, and answer what to say of it: the server's reason when it
// refused, `slow` when it took the press and the queue has not acted on it yet, else nothing.
// `did` is the field of the answer that says the queue has.
async function flJobPress(send, did, not, slow) {
  try {
    const d = await send();
    return d && d[did] === false ? slow : "";
  } catch (e) { return `${not}: ${e.message}`; }
}
document.getElementById("fleetlist").addEventListener("click", async e => {
  if (e.target.closest("[data-finished]")) { FL.finishedOpen = !FL.finishedOpen; renderFleet(); return; }
  const b = e.target.closest("[data-box]:not([data-stop]):not([data-front])");
  if (b) { openBox(b.dataset.box); return; }
  const front = e.target.closest("button[data-front]");
  if (front) {
    const key = `${front.dataset.box}/${front.dataset.id}`;
    FL.fronting.add(key);
    FL.jobSaid = "";
    renderFleet();
    FL.jobSaid = await flJobPress(
      () => ask(`/api/fleet/jobs/${encodeURIComponent(front.dataset.box)}/${encodeURIComponent(front.dataset.id)}/front`, { method: "POST" }),
      "moved", `The job of ${front.dataset.box} was not moved`,
      `The queue has not moved the job of ${front.dataset.box} yet. It does when it next looks.`);
    FL.fronting.delete(key);
    loadFleet();
    return;
  }
  const stop = e.target.closest("button[data-stop]");
  if (!stop) return;
  const key = `${stop.dataset.box}/${stop.dataset.id}`;
  FL.stopping.add(key);
  FL.jobSaid = "";
  renderFleet();
  FL.jobSaid = await flJobPress(
    () => ask(`/api/fleet/jobs/${encodeURIComponent(stop.dataset.box)}/${encodeURIComponent(stop.dataset.id)}/stop`, { method: "POST" }),
    "stopped", `The job of ${stop.dataset.box} was not stopped`,
    `The queue has not stopped the job of ${stop.dataset.box} yet. It does when it next looks.`);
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
