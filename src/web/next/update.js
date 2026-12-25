// ---------- Settings → Update: skein's own build, and the versions boxes start on (SKEIN-1724) ----------
//
// What it decides is cockpit/src/update.mjs; this draws, polls and acts. A confirmation is a line
// drawn in the row it is about, with its two buttons, never `confirm()`, and a result is said in the
// pane rather than in a toast.
//
// Everything that polls stops when the pane is not on screen, except a build's log tail: a build
// that is running ends by replacing this server, and the page has to be there to reload onto it.
// The remote check is not polled: the server names `/api/update` on the event stream when its
// reading lands, and boot.js's `NX_STALE` reads the pane again then (SKEIN-1523).
const updEl = document.getElementById("update");
const UPD = {
  state: null,      // the last `/api/update` reading
  error: "",        // why it could not be read
  logAt: 0,         // bytes of the build log already shown
  saw: "",          // the log as shown, so a redraw keeps it
  run: "",          // which run the log belongs to: Cancel hands it back (SKEIN-1037)
  quiet: 0,         // seconds the log has gone unwritten, once that counts as no progress
  ended: "",        // "cancelled" after a Cancel, so the pane says what to do next
  tail: 0,          // the log poll while a build runs
  starting: false, cancelling: false,
  restart: null,    // what Restart on new build last said: { tone, text, cmd, busy }
  rollAsk: false,   // the Roll back confirmation is open (SKEIN-1877)
  roll: null,       // what Roll back or forward last said: { tone, text, cmd, declined, busy }
  sealAsk: false,   // the Seal update confirmation is open (TARGET.md 1c)
  sealSaid: null,   // what Seal update last said: { tone, text, busy }
  versions: null,   // the last `/api/fleet/versions`
  ask: null,        // the confirmation open in a version row: { act, c, k, e }
  busy: "",         // the version row whose press is in flight
  said: null,       // what the last version press said: { tone, text }
  oldKey: "",       // the server-new-boxes-old line as last drawn, so a new box list redraws only on a change
};
const updShown = () => settingShown("update");

// `showSetting("update")` comes here.
function showUpdate() {
  drawUpdate();
  loadUpdate(false);
}

// A new box list (boot.js's `renderAll`) redraws the pane only when the server-new-boxes-old line it
// draws from that list changed (SKEIN-1557): the list moves on every tick, and a redraw replaces the
// pane's buttons under a pointer.
function updBoxesMoved() {
  if (!UPD.state || !updShown()) return;
  const old = updBoxesOld(NX.boxes, (UPD.state.skein || {}).release);
  if ((old ? old.text : "") !== UPD.oldKey) drawUpdate();
}

async function loadUpdate(again) {
  if (!again) loadVersions();
  try {
    const r = await fetch("/api/update", { headers: { accept: "application/json" } });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().slice(0, 200));
    UPD.state = await r.json();
    UPD.error = "";
  } catch (e) {
    UPD.error = e.message;
  }
  drawUpdate();
  // A build already going when the pane opens (a reload during one, or a second tab): pick it up
  // rather than offering a button that would be refused.
  if (UPD.state && UPD.state.running && !UPD.tail) tailUpdate();
}

async function loadVersions() {
  try {
    const r = await fetch("/api/fleet/versions", { headers: { accept: "application/json" } });
    if (!r.ok) return;
    UPD.versions = await r.json();
  } catch { return; /* the last answer stays up */ }
  drawUpdate();
}

const updMb = bytes => fmtGb(Math.ceil((Number(bytes) || 0) / 1048576));

function drawUpdate() {
  if (!updEl || !updShown()) return;
  const head = `<div class="phead"><h1>Update</h1><span class="pgrow"></span></div>`;
  if (!UPD.state) {
    redraw(updEl, head + `<div class="note${UPD.error ? " iderr" : ""}" id="updnote">${esc(UPD.error ? `Could not read the update state: ${UPD.error}` : "Reading…")}</div>`);
    return;
  }
  const s = UPD.state, u = s.skein || {};
  const v = updVerdict(u);
  const fell = updFellBack(u.release);
  const back = updRolledBack(u.release);
  const door = updDoorwayRestored(u.release);
  const old = updBoxesOld(NX.boxes, u.release);
  UPD.oldKey = old ? old.text : "";
  const rev = r => { const c = updRev(r); return c ? `<code>${esc(c)}</code>` : `<span class="dim">${esc(UPD_WORDS.unknown)}</span>`; };
  const row = (key, label, r, says) => `<tr data-rev="${key}"><th>${label}</th><td>${rev(r)}</td><td class="dim">${says}</td></tr>`;
  const running = !!s.running;
  const r = UPD.restart;
  const restart = (u.restartable ? `<div class="updrow"><button type="button" class="btn primary" id="updrestart"${r && r.busy ? " disabled" : ""}>`
      + `${esc(r && r.busy ? UPD_WORDS.restarting : UPD_WORDS.restart)}</button><span class="dim">${esc(UPD_WORDS.restartSays)}</span></div>` : "")
    + (r ? `<div class="updnote ${esc(r.tone || "")}" id="updrestartsaid">${esc(r.text)}`
      + (r.cmd ? `<pre class="updlog" id="updrestartcmd">${esc(r.cmd)}</pre><button type="button" class="btn" id="updcopy">${esc(UPD_WORDS.copy)}</button>` : "")
      + (r.declined ? `<div class="dim" id="updrestartdeclined">${esc(r.declined)}</div>` : "")
      + `</div>` : "");
  const log = updEl.querySelector("#updlog");
  const keepScroll = log && log.scrollTop + log.clientHeight < log.scrollHeight - 4 ? log.scrollTop : null;
  redraw(updEl, head + `<div class="updbody">`
    + `<div class="updnote ${esc(v.tone)}" id="updverdict">${esc(v.text)}</div>`
    + (fell ? `<div class="updnote warn" id="updfellback"><span id="updfellbackline">${esc(fell.text)}</span>`
      + (fell.why ? `<span class="dim">${esc(fell.why)}</span>` : "") + `</div>` : "")
    + (back ? `<div class="updnote warn" id="updrolledback"><span id="updrolledbackline">${esc(back.text)}</span>`
      + `<span class="dim">${esc(back.why)}</span></div>` : "")
    + (door ? `<div class="updnote warn" id="upddoorway"><span id="upddoorwayline">${esc(door.text)}</span>`
      + `<span class="dim">${esc(door.why)}</span></div>` : "")
    + (old ? `<div class="updnote warn" id="updboxesold"><span id="updboxesoldline">${esc(old.text)}</span>`
      + `<span class="dim">${esc(old.why)}</span></div>` : "")
    + rstUpdateHtml(old)
    + (u.token_refused ? `<div class="updnote warn" id="updtoken">${esc(UPD_WORDS.tokenRefused(s.token_source, s.set_gh_token))}</div>` : "")
    + `<table class="updrevs"><tbody>`
    + row("running", "running", u.running, esc(UPD_WORDS.rows.running) + (u.dirty ? `, ${esc(UPD_WORDS.rows.dirty)}` : ""))
    + row("source", "checkout", u.source, esc(UPD_WORDS.rows.source))
    + row("remote", "github", u.remote, esc(u.url || "") + (u.tracking ? ` @ ${esc(u.tracking)}` : ""))
    + (u.installed ? row("installed", "installed", u.installed, esc(UPD_WORDS.rows.installed)) : "")
    + `</tbody></table>`
    + restart
    + updRollHtml(u)
    + updSealHtml(s.seal)
    + `<div class="updrow"><button type="button" class="btn" id="updgo"${running || UPD.starting ? " disabled" : ""}>`
    + `${esc(UPD.starting ? UPD_WORDS.starting : running ? UPD_WORDS.updating : UPD_WORDS.update)}</button>`
    + `<span class="dim">${esc(UPD_WORDS.updateSays)}</span></div>`
    + (UPD.ended === "cancelled" && !running ? `<div class="updnote warn" id="updended">${esc(UPD_WORDS.cancelled)}</div>` : "")
    + updStallHtml()
    + `<pre class="updlog" id="updlog"${running || UPD.saw ? "" : " hidden"}>${esc(UPD.saw)}</pre>`
    + `</div>` + updVersionsHtml());
  rstTick();
  // Back at the end unless the reader had scrolled up: the stall notice points at the last lines.
  const now = updEl.querySelector("#updlog");
  if (now) now.scrollTop = keepScroll === null ? now.scrollHeight : keepScroll;
}

// Roll back, or Roll forward after one (SKEIN-1877): a button, its confirmation drawn in its place,
// and what the press said. Offered from `updRoll`, which decides which, if either.
function updRollHtml(u) {
  const o = updRoll(u), r = UPD.roll;
  let html = "";
  if (o && UPD.rollAsk) {
    html += `<div class="updask" role="group" aria-label="Confirm" id="updrollask"><span>${esc(o.ask)}</span>`
      + `<span class="updacts"><button type="button" class="btn" id="updrollkeep">${esc(UPD_WORDS.keep)}</button>`
      + `<button type="button" class="btn primary" id="updrollgo"${r && r.busy ? " disabled" : ""}>${esc(o.label)}</button></span></div>`;
  } else if (o) {
    html += `<div class="updrow"><button type="button" class="btn" id="updroll"${r && r.busy ? " disabled" : ""}>${esc(r && r.busy ? UPD_WORDS.restarting : o.label)}</button></div>`;
  }
  if (r) {
    html += `<div class="updnote ${esc(r.tone || "")}" id="updrollsaid">${esc(r.text)}`
      + (r.cmd ? `<pre class="updlog" id="updrollcmd">${esc(r.cmd)}</pre>` : "")
      + (r.declined ? `<div class="dim">${esc(r.declined)}</div>` : "") + `</div>`;
  }
  return html;
}

// Seal update (TARGET.md 1c): the schema changes this build held back, the one-way button, its
// confirmation drawn in its place, and what the press said. Offered from `updSeal`.
function updSealHtml(seal) {
  const o = updSeal(seal), r = UPD.sealSaid;
  let html = "";
  if (o) {
    html += `<div class="updnote warn" id="updseal"><span id="updsealline">${esc(o.text)}</span><span class="dim">${esc(o.why)}</span></div>`;
    html += UPD.sealAsk
      ? `<div class="updask" role="group" aria-label="Confirm" id="updsealask"><span>${esc(o.ask)}</span>`
        + `<span class="updacts"><button type="button" class="btn" id="updsealkeep">${esc(UPD_WORDS.keep)}</button>`
        + `<button type="button" class="btn primary" id="updsealgo"${r && r.busy ? " disabled" : ""}>${esc(UPD_WORDS.seal)}</button></span></div>`
      : `<div class="updrow"><button type="button" class="btn" id="updsealbtn">${esc(UPD_WORDS.seal)}</button></div>`;
  }
  if (r && !r.busy) html += `<div class="updnote ${esc(r.tone || "")}" id="updsealsaid">${esc(r.text)}</div>`;
  return html;
}

async function pressSeal() {
  const o = updSeal(UPD.state && UPD.state.seal);
  if (!o) return;
  UPD.sealSaid = { busy: true };
  drawUpdate();
  let r;
  try { r = await updSend("/api/update/seal", { method: "POST", body: { to: o.to } }); } catch (e) { r = { ok: false, error: e.message }; }
  UPD.sealAsk = false;
  UPD.sealSaid = updSealSaid(r);
  loadUpdate(false);
}

function updStallHtml() {
  if (!UPD.quiet) return "";
  return `<div class="updnote warn" id="updstall"><span id="updstallline">${esc(UPD_WORDS.stalled(updStalledMinutes(UPD.quiet)))}</span>`
    + `<span class="dim">${esc(UPD_WORDS.stalledWhy)}</span><span class="dim">${esc(UPD_WORDS.cancelCost)}</span>`
    + `<span><button type="button" class="btn" id="updcancel"${UPD.cancelling ? " disabled" : ""}>${esc(UPD.cancelling ? UPD_WORDS.cancelling : UPD_WORDS.cancel)}</button></span></div>`;
}

function updVersionsHtml() {
  const m = updVersionView(UPD.versions);
  if (!m.components.length && !m.typescript) return "";
  let html = `<div class="updver" id="updversions"><div class="csub"><span class="lab">${esc(UPD_WORDS.versions)}</span></div>`;
  if (UPD.said) html += `<div class="updnote ${esc(UPD.said.tone)}" id="updversaid">${esc(UPD.said.text)}</div>`;
  for (const c of m.components) {
    html += `<div class="updcomp" data-component="${esc(c.component)}"><div class="updnote"><b>${esc(c.title)}</b> · ${esc(c.line)}</div>`;
    if (c.floor) html += `<div class="updnote dim updfloor">${esc(c.floor)}</div>`;
    if (c.waiting.length) html += `<div class="updnote updbehind"><span class="updcount">${esc(waitingCount(c.waiting))}</span>`
      + c.waiting.map(w => `<span class="updwhy" data-box="${esc(w.name)}">${esc(waitingReason(w))}</span>`).join("") + `</div>`;
    for (const f of c.failed) html += `<div class="updnote warn updfailed" data-entry="${esc(f.name)}"><span>${esc(f.line)}</span><pre class="updlog">${esc(f.why)}</pre></div>`;
    for (const e of c.entries) {
      const ask = UPD.ask && UPD.ask.c === c.component && UPD.ask.e === e.name ? UPD.ask : null;
      const busy = UPD.busy === `${c.component}/${e.name}`;
      html += `<div class="updentry" data-entry="${esc(e.name)}"><div class="updline"><code>${esc(e.name)}</code>`
        + `<span class="dim">${esc(e.status)} · ${esc(updMb(e.bytes))}${e.boxes.length ? ` · used by ${esc(e.boxes.join(", "))}` : ""}</span>`
        + (e.rollout && !ask ? `<button type="button" class="btn" data-upd="rollout" data-c="${esc(c.component)}" data-k="${esc(c.kind)}" data-e="${esc(e.name)}"${busy ? " disabled" : ""}>${esc(UPD_WORDS.rollout)}</button>` : "")
        + (e.remove && !ask ? `<button type="button" class="btn quiet" data-upd="remove" data-c="${esc(c.component)}" data-k="${esc(c.kind)}" data-e="${esc(e.name)}"${busy ? " disabled" : ""}>${esc(UPD_WORDS.remove)}</button>` : "")
        + `</div>`;
      if (ask) {
        html += `<div class="updask" role="group" aria-label="Confirm"><span>${esc(ask.act === "rollout" ? UPD_WORDS.askRollout(e.name) : UPD_WORDS.askRemove(e.name))}</span>`
          + `<span class="updacts"><button type="button" class="btn" data-upd="keep">${esc(UPD_WORDS.keep)}</button>`
          + `<button type="button" class="btn primary" data-upd="${ask.act}-go"${busy ? " disabled" : ""}>${esc(ask.act === "rollout" ? UPD_WORDS.rollout : UPD_WORDS.remove)}</button></span></div>`;
      }
      html += `</div>`;
    }
    html += `</div>`;
  }
  if (m.typescript) html += `<div class="updnote updts"><b>${esc(UPD_WORDS.typescriptTitle)}</b> · ${esc(m.typescript)}</div>`;
  return html + `</div>`;
}

// Read a refusal's text: the version routes answer a refusal as plain text with a 409. The method
// is written at each call, as the other pages' helpers do, so the route gate reads what is sent.
async function updSend(url, { method, body } = {}) {
  let r;
  try {
    r = await fetch(url, { method, headers: { "Content-Type": "application/json" }, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch { throw new Error("the host is not answering"); }
  if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0].slice(0, 300));
  return r.json();
}

async function updVersionPress(act, a) {
  UPD.busy = `${a.c}/${a.e}`;
  drawUpdate();
  try {
    if (act === "rollout") {
      await updSend("/api/fleet/versions/rollout", { method: "POST", body: { component: a.c, entry: a.e } });
      UPD.said = { tone: "ok", text: UPD_WORDS.rolled(a.e) };
    } else {
      const d = await updSend("/api/fleet/versions/clean", { method: "POST", body: { kind: a.k, names: [a.e] } });
      UPD.said = { tone: "ok", text: UPD_WORDS.removed(a.e, updMb(d && d.freed)) };
    }
  } catch (e) {
    UPD.said = { tone: "bad", text: act === "rollout" ? UPD_WORDS.rolloutFailed(a.e, e.message) : UPD_WORDS.removeFailed(a.e, e.message) };
  }
  UPD.busy = "";
  UPD.ask = null;
  loadVersions();
}

// The press. It ends by replacing the process serving this page, so nothing waits for a result:
// it starts the run and tails the log.
async function pressUpdateSkein() {
  UPD.saw = ""; UPD.logAt = 0; UPD.ended = ""; UPD.quiet = 0; UPD.starting = true;
  drawUpdate();
  let r;
  try { r = await updSend("/api/update/start", { method: "POST" }); } catch (e) { r = { ok: false, error: e.message }; }
  UPD.starting = false;
  if (!r.ok) { notice(UPD_WORDS.startFailed(r.error || "no reason given"), "warn"); drawUpdate(); return; }
  if (UPD.state) UPD.state.running = true;
  drawUpdate();
  tailUpdate();
}

// The page as the build now serving it has it, after `did` (what the notice says happened). Never
// over what is typed or picked on it, or a dialog that is open: the reload is then the person's press.
function updReload(did = UPD_WORDS.updated) {
  const free = () => !rdPageTyped && !ibPicked() && !dlgOpen();
  const said = free() ? notice(UPD_WORDS.reloading(did)) : 0;
  // After a beat: the new binary has to be the one that answers the reload.
  setTimeout(() => {
    if (free()) { location.reload(); return; }
    closeNotice(said);
    notice(UPD_WORDS.reloadHeld(did), "", { label: UPD_WORDS.reload, run: () => location.reload() });
  }, 2500);
}

// Read the log by offset until it says the run ended. A failed poll is not a failed build: the
// last thing a good update does is replace this server, so the poll in flight then dies, and the
// next one carries on from the offset whichever binary answers it.
function tailUpdate() {
  clearTimeout(UPD.tail);
  const step = async () => {
    let r;
    try {
      const res = await fetch(`/api/update/log?from=${UPD.logAt}`, { headers: { accept: "application/json" } });
      if (!res.ok) throw new Error(res.statusText);
      r = await res.json();
    } catch {
      UPD.tail = setTimeout(step, 1500);
      return;
    }
    if (r.text) UPD.saw += r.text;
    UPD.logAt = r.at;
    if (r.run) UPD.run = r.run;
    UPD.quiet = updQuiet(r);
    if (r.done) {
      UPD.tail = 0;
      UPD.cancelling = false;
      if (UPD.state) UPD.state.running = false;
      if (r.cancelled) { UPD.ended = "cancelled"; loadUpdate(false); return; }
      if (r.ok) {
        updReload();
      } else {
        notice(UPD_WORDS.failed, "warn");
      }
      loadUpdate(false);
      return;
    }
    updDrawTail();
    UPD.tail = setTimeout(step, 800);
  };
  step();
}
// A poll changes the log and the stall notice only, so a Cancel press in flight and the reader's
// place in the log are left alone.
function updDrawTail() {
  if (!updShown()) return;
  const log = updEl.querySelector("#updlog");
  if (log) {
    const atEnd = log.scrollTop + log.clientHeight >= log.scrollHeight - 4;
    log.hidden = false;
    if (log.textContent !== UPD.saw) log.textContent = UPD.saw;
    if (atEnd) log.scrollTop = log.scrollHeight;
  }
  const stall = updEl.querySelector("#updstall");
  if (!UPD.quiet) { if (stall) stall.remove(); return; }
  if (stall) { stall.querySelector("#updstallline").textContent = UPD_WORDS.stalled(updStalledMinutes(UPD.quiet)); return; }
  if (log) log.insertAdjacentHTML("beforebegin", updStallHtml());
}

// It names the run the pane is showing, so it can only stop that one. The tail still polling is
// what ends the state, on its next beat, by reading the marker Cancel writes.
async function pressCancelUpdate() {
  UPD.cancelling = true;
  const b = updEl.querySelector("#updcancel");
  if (b) { b.disabled = true; b.textContent = UPD_WORDS.cancelling; }
  let r;
  try { r = await updSend("/api/update/cancel", { method: "POST", body: { run: UPD.run } }); } catch (e) { r = { ok: false, error: e.message }; }
  if (!r.ok) {
    UPD.cancelling = false;
    notice(UPD_WORDS.cancelFailed(r.error || "no reason given"), "warn");
    if (b) { b.disabled = false; b.textContent = UPD_WORDS.cancel; }
    return;
  }
  if (r.ended === "cancelled") UPD.ended = "cancelled";
}

// Ask for the reload, then watch `/api/health`'s `build` until it is the installed one. A poll that
// fails is the swap itself, so it is asked again rather than reported.
const UPD_RESTART_WAIT_MS = 30000;
async function pressRestartBuild() {
  const want = (UPD.state && UPD.state.skein || {}).installed || "";
  UPD.restart = { tone: "", text: UPD_WORDS.restarting, busy: true };
  drawUpdate();
  let r;
  try { r = await updSend("/api/update/restart", { method: "POST" }); } catch (e) { r = { ok: false, error: e.message }; }
  if (!r.ok) { UPD.restart = updRestartRefused(r); loadUpdate(false); return; }
  UPD.restart = { tone: "", text: UPD_WORDS.waiting(want), busy: true };
  drawUpdate();
  const began = Date.now();
  while (Date.now() - began < UPD_RESTART_WAIT_MS) {
    await new Promise(res => setTimeout(res, 1000));
    let build = "";
    try { build = (await fetch("/api/health", { signal: AbortSignal.timeout(5000) }).then(x => x.json())).build || ""; } catch { /* the swap */ }
    if (build && build === want) { UPD.restart = { tone: "ok", text: UPD_WORDS.nowRunning(build) }; loadUpdate(false); updReload(UPD_WORDS.nowRunning(build)); return; }
  }
  let holder = null;
  try { holder = await fetch("/api/update/restart", { signal: AbortSignal.timeout(5000) }).then(x => x.json()); } catch { /* nothing answered */ }
  UPD.restart = { tone: "warn", text: UPD_WORDS.didNotTake(holder, want, Math.round(UPD_RESTART_WAIT_MS / 1000)), cmd: (holder || r.holder || {}).look || "" };
  loadUpdate(false);
}

// The confirmed press: the links change places and the doorway reloads, so this server goes; then
// `/api/health` is watched until another build answers, as a restart is watched.
const UPD_ROLL_WAIT_MS = 60000;
async function pressRoll() {
  const o = updRoll((UPD.state && UPD.state.skein) || {});
  if (!o) return;
  const was = (UPD.state && UPD.state.skein || {}).running || "";
  UPD.roll = { tone: "", text: UPD_WORDS.restarting, busy: true };
  drawUpdate();
  let r;
  try { r = await updSend("/api/update/rollback", { method: "POST", body: { to: o.to } }); } catch (e) { r = { ok: false, error: e.message }; }
  UPD.rollAsk = false;
  if (!r.ok) { UPD.roll = updRollRefused(r); loadUpdate(false); return; }
  const began = Date.now();
  while (Date.now() - began < UPD_ROLL_WAIT_MS) {
    await new Promise(res => setTimeout(res, 1000));
    let build = "";
    try { build = (await fetch("/api/health", { signal: AbortSignal.timeout(5000) }).then(x => x.json())).build || ""; } catch { /* the swap */ }
    if (build && build !== was) { UPD.roll = { tone: "ok", text: UPD_WORDS.nowRunning(build) }; loadUpdate(false); updReload(UPD_WORDS.nowRunning(build)); return; }
  }
  let holder = null;
  try { holder = await fetch("/api/update/restart", { signal: AbortSignal.timeout(5000) }).then(x => x.json()); } catch { /* nothing answered */ }
  UPD.roll = { tone: "warn", text: UPD_WORDS.didNotTake(holder, o.to, Math.round(UPD_ROLL_WAIT_MS / 1000)), cmd: (holder || {}).look || "" };
  loadUpdate(false);
}

updEl.addEventListener("click", e => {
  if (e.target.closest("#updgo")) { pressUpdateSkein(); return; }
  if (e.target.closest("#updroll")) { UPD.rollAsk = true; UPD.roll = null; drawUpdate(); return; }
  if (e.target.closest("#updrollkeep")) { UPD.rollAsk = false; drawUpdate(); return; }
  if (e.target.closest("#updrollgo")) { pressRoll(); return; }
  if (e.target.closest("#updsealbtn")) { UPD.sealAsk = true; UPD.sealSaid = null; drawUpdate(); return; }
  if (e.target.closest("#updsealkeep")) { UPD.sealAsk = false; drawUpdate(); return; }
  if (e.target.closest("#updsealgo")) { pressSeal(); return; }
  if (e.target.closest("#updcancel")) { pressCancelUpdate(); return; }
  if (e.target.closest("#updrestart")) { pressRestartBuild(); return; }
  const copy = e.target.closest("#updcopy");
  if (copy) {
    const cmd = UPD.restart && UPD.restart.cmd;
    if (cmd && navigator.clipboard?.writeText) navigator.clipboard.writeText(cmd).then(() => { copy.textContent = UPD_WORDS.copied; }, () => {});
    return;
  }
  const b = e.target.closest("[data-upd]");
  if (!b) return;
  const act = b.dataset.upd;
  if (act === "rollout" || act === "remove") { UPD.ask = { act, c: b.dataset.c, k: b.dataset.k, e: b.dataset.e }; UPD.said = null; drawUpdate(); return; }
  if (act === "keep") { UPD.ask = null; drawUpdate(); return; }
  if ((act === "rollout-go" || act === "remove-go") && UPD.ask) updVersionPress(UPD.ask.act, UPD.ask);
});
