// ---------- Settings → Fleet (SKEIN-1729, the swap's step 1 item 9) ----------
//
// What this sandbox has, measured inside it (`GET /api/fleet/resources`); what the next sandbox is
// made with and the host line that makes it (`GET /api/fleet/plan`); and the settings every box
// shares that the owner kept (the swap's Q3): per-box memory ceilings with "Apply to running
// boxes" (`POST /api/fleet/limits`), the default disk share, the two day counts, the browser
// store budget with what the store holds now (`GET /api/fleet/browsers`), skein in every agent's
// session, and Claude Code's telemetry plugin (SKEIN-1784). Every field is `GET /api/settings`, and each is saved alone as it is changed,
// its key and nothing else (`POST /api/settings` merges). What each row says, what a save sends
// and what is said after is cockpit/src/fleetset.mjs; this asks and draws.
//
// Above them, this machine's switch, Holds repos and boxes (SKEIN-1739), under the name `GET /api/machine/status` gives it. Turning Holds off over held
// repos is refused with a 409 naming them, and each is offered as a button to its page, where it
// is removed (and, once a repo can move, moved). The other machines, and whether this one takes their
// jobs, are Settings → Other machines (machines.js).
//
// Not here, by the owner's answers of 2026-12-11: AI enrichment (Q4), saving every box's work
// (Q5), the cleaning buttons (Q6) and Diagnostics (Q7).
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js), which makes its nav button and
// its body and calls `drawFleetSet` and `loadFleetSet` when it is chosen.
const FS = {
  settings: null, plan: null, res: null, browsers: null, machine: null,
  held: [],          // the repos a refused Holds off named
  asked: false, error: "",
  said: {},          // by row key, and "apply": { text, tone }
  pending: Promise.resolve(),
  applying: false,
};
let fsTicket = 0;
const fsEl = document.getElementById("fleetset");

async function loadFleetSet() {
  const ticket = ++fsTicket;
  const [settings, plan, res, browsers, machine] = await Promise.all([
    readJson("/api/settings").catch(() => null),
    readJson("/api/fleet/plan").catch(() => null),
    readJson("/api/fleet/resources").catch(() => null),
    readJson("/api/fleet/browsers").catch(() => null),
    readJson("/api/machine/status").catch(() => null),
  ]);
  if (ticket !== fsTicket) return;
  FS.asked = true;
  FS.error = settings ? "" : "skein could not read the fleet's settings.";
  if (settings) FS.settings = settings;
  FS.plan = plan; FS.res = res; FS.browsers = browsers; FS.machine = machine;
  drawFleetSet();
}

function fsControl(r) {
  if (r.kind === "switch") {
    return `<button type="button" class="sw${r.value ? " on" : ""}" role="switch" aria-checked="${r.value}" data-fs="${r.key}" aria-label="${esc(r.label)}"><span></span></button>`;
  }
  const num = r.kind === "days" ? ` inputmode="numeric"` : "";
  return `<input type="text" data-fs="${r.key}" data-keep="settings/${r.key}" value="${esc(r.value)}" placeholder="${esc(r.placeholder || "")}" spellcheck="false" autocomplete="off" aria-label="${esc(r.label)}"${num}>`;
}
function fsSaidHtml(key) {
  const s = FS.said[key];
  return `<div class="bssaid${s && s.tone ? ` ${s.tone}` : ""}" data-fssaid="${key}" aria-live="polite">${esc(s ? s.text : "")}</div>`;
}
function fsRow(r) {
  const held = r.key === "box_plugin" && FS.settings ? heldNote(r.key, FS.settings.held) : "";
  return `<div class="bsrow" data-row="${r.key}"><div class="bsk"><span class="bsl">${esc(r.label)}</span>`
    + `<span class="bswhen">${esc(r.when)}</span>${held ? `<span class="bswhen" data-held="${r.key}">${held}</span>` : ""}</div>`
    + `<div class="bsv">${fsControl(r)}</div>`
    + `<div class="bshint dim">${esc(r.hint)}</div>${fsSaidHtml(r.key)}`
    + (r.key === "holds_repos" ? `<div class="bsv" data-fsheld="holds_repos">${fsHeldHtml()}</div>` : "")
    + `</div>`;
}
// The repos a refused Holds off named, each a button to its page.
function fsHeldHtml() {
  return FS.held.map(id => `<button type="button" class="btn" data-fsrepo="${esc(id)}">Open ${esc(id)} to move or remove it</button>`).join(" ");
}
function fsShowHeld(repos) {
  FS.held = repos;
  const el = fsEl && fsEl.querySelector('[data-fsheld="holds_repos"]');
  if (el) redraw(el, fsHeldHtml());
}

function drawFleetSet() {
  if (!fsEl || fsEl.hidden) return;
  let html = `<div class="phead"><h1>Fleet</h1><span class="dim">the sandbox, and what every box shares</span></div>`;
  if (!FS.settings) {
    redraw(fsEl, html + `<div class="note" id="fsnote">${esc(FS.error || "asking for the fleet's settings…")}</div>`);
    return;
  }
  const size = sandboxSize(FS.res, fmtGb) || "not measured yet: the sandbox has not answered";
  html += `<div class="bsrows"><div class="bsrow" data-row="has"><div class="bsk"><span class="bsl">This sandbox has</span>`
    + `<span class="bswhen">Measured inside it, now.</span></div><div class="bsv"><span class="mono" id="fshas">${esc(size)}</span></div></div></div>`;
  const { groups, rows } = fleetSizeSaid(FS.plan, FLEETSET_GROUPS, fleetSetRows(FS.settings));
  const host = fleetHostLine(FS.plan);
  // Words from before a reload, put back in a field of a page that otherwise saves as it goes.
  for (const r of rows) {
    if (!FS.said[r.key] && twUnsaved(`settings/${r.key}`, String(r.value))) FS.said[r.key] = { text: NOT_SAVED_YET, tone: "" };
  }
  for (const g of groups) {
    const sub = g.key === "machine" ? fleetMachineSub(FS.machine) : g.sub;
    html += `<div class="bshead" data-group="${g.key}"><h2>${esc(g.title)}</h2>${sub ? `<span class="dim">${esc(sub)}</span>` : ""}</div><div class="bsrows">`;
    for (const r of rows.filter(x => x.group === g.key)) html += fsRow(r);
    if (g.key === "next") {
      html += `<div class="bsrow" data-row="host"><div class="bsk"><span class="bsl">${esc(host.title)}</span>`
        + `<span class="bswhen">${esc(host.why)}</span></div>`
        + (host.line ? `<div id="fshostline">${fleetHostParts(host.line).map((par, n) => `<div class="bshint">${par.map((p, i) => p.command ? repoCommand(`fshostcmd-${n}-${i}`, p.command) : `<span>${esc(p.text).replace(/`([^`]+)`/g, `<span class="mono">$1</span>`)}</span>`).join("")}</div>`).join("")}</div>` : "")
        + (host.sizedBy ? `<div class="bshint" id="fshostsize">${esc(host.sizedBy)}</div>` : "")
        + `</div>`;
    }
    if (g.key === "boxes") {
      html += `<div class="bsrow" data-row="apply"><div class="bsk"><span class="bsl">Apply the memory ceilings to running boxes</span>`
        + `<span class="bswhen">Changes the cap and throttle of every running box now, with nothing restarted.</span></div>`
        + `<div class="bsv"><button type="button" class="btn" id="fsapply"${FS.applying ? " disabled" : ""}>${FS.applying ? "Applying…" : "Apply to running boxes"}</button></div>`
        + fsSaidHtml("apply") + `</div>`;
    }
    if (g.key === "browsers") {
      html += `<div class="bsrow" data-row="browseruse"><div class="bshint dim" id="fsbrowseruse">${esc(fleetBrowserUse(FS.browsers, fmtGB))}</div></div>`;
    }
    html += `</div>`;
  }
  html += `<div class="bsfoot dim">Each change is saved as you make it.</div>`;
  redraw(fsEl, html);
}

// One row's line, redrawn alone, so a save does not take the focus from the field typed in next.
function fsSays(key, text, tone) {
  FS.said[key] = { text, tone: tone || "" };
  const el = document.querySelector(`[data-fssaid="${key}"]`);
  if (el) { el.textContent = text; el.className = `bssaid${tone ? ` ${tone}` : ""}`; }
}

// `field` is the one typed in, for a row that has one: what is typed in it while the save is out
// stays (`rdSent`, redraw.js), a value refused here included.
function fsSave(key, raw, field) {
  const settle = rdSent(field ? [field] : []);
  const w = fleetSetWrite(key, raw);
  if (w.error) { fsSays(key, w.error, "bad"); return FS.pending; }
  const run = async () => {
    const before = FS.settings ? FS.settings[key] : undefined;
    try {
      FS.settings = await ask("/api/settings", { method: "POST", json: w.body });
      settle(true);
      // A read of the settings asked before this save is older than its answer.
      fsTicket++; omTicket++;
      if (FORM_WORDS.get(`settings/${key}`) === raw) FORM_WORDS.delete(`settings/${key}`);
    } catch (e) {
      fsSays(key, `Not saved: ${e.message}`, "bad");
      if (e.status && key === "holds_repos") fsShowHeld(fleetHeldRepos(e.answer));
      return;
    }
    if (key === "holds_repos") fsShowHeld([]);
    fsSays(key, fleetSetSaid(key, before, FS.settings[key]), "ok");
    const row = FLEETSET_ROWS.find(x => x.key === key);
    if (row.group === "others") { drawMachines(); return; }
    drawFleetSet();
    if (row.group === "browsers") {
      const v = await readJson("/api/fleet/browsers").catch(() => null);
      if (v) FS.browsers = v;
      const use = document.getElementById("fsbrowseruse");
      if (use) use.textContent = fleetBrowserUse(FS.browsers, fmtGB);
    }
  };
  FS.pending = FS.pending.then(run);
  return FS.pending;
}

// The ceilings applied are the stored ones, so a save still on its way is waited for first.
async function fsApply() {
  if (FS.applying) return;
  FS.applying = true;
  fsSays("apply", "");
  drawFleetSet();
  try {
    await FS.pending;
    const a = fleetLimitsApplied(await ask("/api/fleet/limits", { method: "POST" }));
    FS.said.apply = { text: a.said, tone: a.tone === "warn" ? "bad" : "ok" };
  } catch (e) {
    FS.said.apply = { text: `Not applied: ${e.message}`, tone: "bad" };
  }
  FS.applying = false;
  drawFleetSet();
}

if (fsEl) {
  fsEl.addEventListener("change", e => {
    const t = e.target;
    if (t.dataset && t.dataset.fs) fsSave(t.dataset.fs, t.value, t);
  });
  fsEl.addEventListener("keydown", e => {
    if (e.key === "Enter" && e.target.dataset && e.target.dataset.fs && e.target.tagName === "INPUT") e.target.blur();
  });
  fsEl.addEventListener("click", e => {
    const sw = e.target.closest("button[data-fs]");
    if (sw) { fsSave(sw.dataset.fs, sw.getAttribute("aria-checked") !== "true"); return; }
    const held = e.target.closest("button[data-fsrepo]");
    if (held) { openRepo(held.dataset.fsrepo); return; }
    if (e.target.closest("#fsapply")) fsApply();
  });
}
