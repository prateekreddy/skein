// ---------- "Restart them all" (SKEIN-1428) ----------
//
// The button and its confirmation on Settings, Update, and the run's one line there and at the top
// of the Inbox. What each says is cockpit/src/restarts.mjs. The server names `/api/restarts` on the
// event stream when the run changes; between two answers the time left counts down here.
const RST = {
  run: null,        // the last `/api/restarts` run, or null
  at: 0,            // when it was read
  asking: false,    // the confirmation is open
  boxes: null,      // what `/api/restarts/old` answered for it; null while it is read
  busy: false,      // a press is in flight
  said: "",         // why the last press was refused
};
const rstBar = document.getElementById("inboxrestarts");
const rstNow = () => restartsSaid(RST.run, (Date.now() - RST.at) / 1000);

async function loadRestarts() {
  try {
    const d = await readJson("/api/restarts");
    if (!d) return;
    rstTake(d.run);
  } catch { /* the last answer stays up */ }
}
function rstTake(run) {
  RST.run = run || null;
  RST.at = Date.now();
  rstDraw();
}
function rstDraw() {
  const said = rstNow();
  rstBar.hidden = !(said && said.standing);
  redraw(rstBar, said && said.standing ? rstLineHtml(said) : "");
  rstTick();
  drawUpdate();
}

// The run's line. Its words are put in by `rstTick`, so a second passing redraws no button.
function rstLineHtml(said) {
  const off = RST.busy ? " disabled" : "";
  return `<div class="updnote${said.bad ? " bad" : said.standing ? " warn" : " ok"}"><span data-rsttext></span>`
    + (said.waits ? `<span class="updacts"><button type="button" class="btn" data-rst="cancel"${off}>${esc(RST_WORDS.cancel)}</button>`
      + `<button type="button" class="btn" data-rst="now"${off}>${esc(RST_WORDS.now)}</button></span>` : "") + `</div>`;
}
function rstTick() {
  const said = rstNow();
  if (!said) return;
  for (const el of document.querySelectorAll("[data-rsttext]")) if (el.textContent !== said.text) el.textContent = said.text;
}
setInterval(() => { if (!document.hidden && RST.run && RST.run.standing) rstTick(); }, 1000);

// What Update draws under its line about old boxes; `old` is that line (updBoxesOld), or null.
function rstUpdateHtml(old) {
  const said = rstNow();
  let html = said ? `<div id="updrestarts">${rstLineHtml(said)}</div>` : "";
  if (RST.said) html += `<div class="updnote bad" id="updrestartsno">${esc(RST_WORDS.failed(RST.said))}</div>`;
  if (!old || (said && said.standing)) return html;
  if (!RST.asking) return html + `<div class="updrow"><button type="button" class="btn" data-rst="ask" id="updrestartall">${esc(RST_WORDS.all)}</button></div>`;
  const ask = RST.boxes && restartsAsk(RST.boxes);
  return html + `<div class="updask" role="group" aria-label="Confirm" id="updrestartask">`
    + `<span id="updrestarttext">${esc(ask ? ask.text : RST.boxes ? RST_WORDS.none : RST_WORDS.reading)}</span>`
    + (ask ? `<ul class="rstlist">${ask.rows.map(r => `<li data-box="${esc(r.name)}"><span class="mono">${esc(r.name)}</span> ${esc(r.says)}`
      + (r.warn ? `<span class="rstwarn">${esc(r.warn)}</span>` : "") + `</li>`).join("")}</ul>` : "")
    + `<span class="updacts"><button type="button" class="btn" data-rst="keep">${esc(RST_WORDS.keep)}</button>`
    + (ask ? `<button type="button" class="btn primary" data-rst="go"${RST.busy ? " disabled" : ""}>${esc(ask.go)}</button>` : "")
    + `</span></div>`;
}

async function rstAsk() {
  RST.asking = true; RST.boxes = null; RST.said = "";
  drawUpdate();
  try {
    const d = await updSend("/api/restarts/old");
    RST.boxes = d.boxes || [];
  } catch (e) {
    RST.asking = false; RST.said = e.message;
  }
  drawUpdate();
}
async function rstPress(send) {
  if (RST.busy) return;
  RST.busy = true; RST.said = "";
  rstDraw();
  try {
    RST.run = (await send()).run || null;
    RST.at = Date.now();
  } catch (e) {
    RST.said = e.message;
    if (!updShown()) notice(RST_WORDS.failed(e.message), "warn");
  }
  RST.busy = false; RST.asking = false;
  rstDraw();
}
document.addEventListener("click", e => {
  const b = e.target.closest("[data-rst]");
  if (!b) return;
  const act = b.dataset.rst;
  if (act === "ask") rstAsk();
  else if (act === "keep") { RST.asking = false; drawUpdate(); }
  else if (act === "now") rstPress(() => updSend("/api/restarts/now", { method: "POST" }));
  else if (act === "cancel") rstPress(() => updSend("/api/restarts/cancel", { method: "POST" }));
  else if (act === "go") {
    const names = (restartsAsk(RST.boxes) || {}).names || [];
    rstPress(() => updSend("/api/restarts", { method: "POST", body: { names } }));
  }
});
