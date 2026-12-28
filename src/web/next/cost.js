// ---------- Settings → Cost (screen 8, SKEIN-1623) ----------
//
// One table, what each repo and each of its boxes spent in one period, chosen with the picker. It is
// `/api/usage?from=&to=` for that period; the all-time answer is asked for too, once, for how far
// back Earlier goes. What the figures and the picker say is cockpit/src/usage.mjs (`costTable`,
// `costPeriod`); this asks and draws.
//
// Nothing is read on page load: the first ask is when Settings is opened, as on the current page,
// because the first reading on a host scans every transcript.
const CO = {
  kind: "week",
  anchor: null,     // a day inside the chosen period; null is the owner's today
  all: null,        // the all-time answer
  cur: null,        // the answer for `shown`
  shown: null,      // the period `cur` answers, which is what every figure on screen is for
  asking: 0,        // a ticket, so an answer for a period no longer chosen is dropped
  reading: false,
  refreshing: false,
  error: "",
};
try {
  const k = localStorage.getItem("skein.next.costkind");
  if (COST_KINDS.some(x => x.kind === k)) CO.kind = k;
} catch { /* a convenience */ }
const coEl = document.getElementById("cost");
const coToday = () => costLocalDay(Date.now(), new Date().getTimezoneOffset());
const coSel = () => costPeriod(CO.kind, CO.anchor || coToday());
const coSame = (a, b) => !!a && !!b && a.kind === b.kind && a.from === b.from && a.to === b.to;

async function coAsk(q) {
  return ask(`/api/usage${q}`);
}
async function loadCost(refresh) {
  const sel = coSel();
  const ticket = ++CO.asking;
  CO.reading = true;
  CO.refreshing = !!refresh;
  CO.error = "";
  drawCost();
  try {
    if (refresh || !CO.all) CO.all = await coAsk(refresh ? "?refresh=1" : "");
    const q = costQuery(sel);
    const cur = q ? await coAsk(q) : CO.all;
    if (ticket !== CO.asking) return;
    CO.cur = cur;
    CO.shown = sel;
  } catch (e) {
    if (ticket === CO.asking) CO.error = `skein could not read the fleet's usage: ${e.message}`;
  } finally {
    if (ticket === CO.asking) { CO.reading = false; CO.refreshing = false; drawCost(); }
  }
}
// Called by `go` whenever Settings comes on screen: asks for the chosen period if what is on screen
// is not it, and draws.
function renderCost() {
  if (NX.place !== "settings") return;
  if (!CO.reading && (!CO.all || !coSame(CO.shown, coSel()))) { loadCost(false); return; }
  drawCost();
}
function coChoose(kind, anchor) {
  CO.kind = kind;
  CO.anchor = anchor;
  try { localStorage.setItem("skein.next.costkind", kind); } catch { /* a convenience */ }
  loadCost(false);
}

function drawCost() {
  const sel = coSel();
  const today = coToday();
  const year = today ? Number(today.slice(0, 4)) : undefined;
  const u = CO.cur;
  const shown = CO.shown;
  const read = u ? usageRead(u.read_at, u.fresh, Date.now()) : null;

  const head = `<div class="phead"><h1>Cost</h1>`
    + `<span class="dim cread psub${read && read.stale ? " stale" : ""}" id="costread">${esc(read
      ? `${read.text[0].toUpperCase()}${read.text.slice(1)}, from each box's own transcripts.`
      : CO.reading ? "Reading each box's transcripts…" : "Not read yet.")}</span>`
    // Drawn empty until the answer names the prices, so in a narrow window its line is there from
    // the start (next.css, `.psub`).
    + `<span class="pgrow"></span><span class="dim psub psubone" id="costprices">${u && u.prices_as_of ? `List prices as of ${esc(u.prices_as_of)}` : ""}</span>`
    + `<button type="button" class="btn" id="costrefresh"${CO.reading ? " disabled" : ""}>${CO.refreshing ? "Reading…" : "Refresh"}</button></div>`;

  // The picker. Later stops at the period that holds today; Earlier at the first day with spend.
  const run = costRunning(sel, today);
  const first = CO.all && Array.isArray(CO.all.cells) ? CO.all.cells.map(c => c.day).sort()[0] : null;
  const later = costStep(sel, 1);
  const canLater = sel.kind !== "all" && later && later.from <= today;
  const canEarlier = sel.kind !== "all" && (!first || sel.from > first);
  const one = COST_KINDS.find(k => k.kind === sel.kind);
  const runNote = sel.kind === "all" ? ""
    : run.state === "running" ? (sel.kind === "day" ? "today, so far" : `so far, ${run.daysIn} day${run.daysIn === 1 ? "" : "s"} in`) : "";
  const forWhat = sel.kind === "all" ? "all time"
    : run.state === "running" ? (sel.kind === "day" ? "today" : `this ${one.one}`) : costLabel(sel, year);
  const picker = `<div class="cpick">`
    + `<span class="dim">Show</span><span class="seg" id="costkind" role="group" aria-label="Period">${COST_KINDS.map(k =>
      `<button type="button" data-kind="${k.kind}" aria-pressed="${k.kind === sel.kind}">${esc(k.label)}</button>`).join("")}</span>`
    + (sel.kind === "all" ? "" : `<button type="button" class="cstep" id="costearlier" aria-label="Earlier"${canEarlier ? "" : " disabled"}>‹</button>`)
    + `<span class="cperiod" id="costperiod">${esc(costLabel(sel, year))}</span>`
    + (runNote ? `<span class="crun">${esc(runNote)}</span>` : "")
    + (sel.kind === "all" ? "" : `<button type="button" class="cstep" id="costlater" aria-label="Later"${canLater ? "" : " disabled"}>›</button>`)
    + `<span class="grow"></span><span class="dim cfor" id="costfor">Everything below is for ${esc(forWhat)}.${
      sel.kind === "week" ? " Weeks run Monday to Sunday." : ""} Days are counted in UTC.</span></div>`;

  if (!u) {
    const body = CO.error ? `<div class="note cerr" id="costerr">${esc(CO.error)}</div>`
      : `<div class="note">${CO.reading ? "Asking for the cost…" : ""}</div>`;
    redraw(coEl, head + picker + body);
    return;
  }

  // Every figure below is `u`'s, which answers `shown`. While another period is being asked for,
  // the figures stay up dimmed and say which period they are, rather than wear the new label.
  const pending = !coSame(shown, sel);
  const t = u.totals || {};
  const row = (cls, attr, name, r) => `<tr class="${cls}" ${attr}><th scope="row" title="${esc(name)}">${esc(name)}</th>`
    + `<td>${esc(usd(r.cost))}</td><td>${esc(fmtTok(r.tokens))}</td></tr>`;
  const repos = costTable(u);
  const table = repos.length
    ? `<table class="ctable" id="costtable"><thead><tr><th scope="col">Repo and box</th><th scope="col">Cost</th><th scope="col">Tokens</th></tr></thead>`
      + repos.map(r => `<tbody>${row("crepo", `data-repo="${esc(r.repo)}"`, r.repo, r)}${
        r.boxes.map(b => row("cbox", `data-box="${esc(b.box)}"`, b.box, b)).join("")}</tbody>`).join("")
      + `<tfoot>${row("ctotal", "data-total", "Total", t)}</tfoot></table>`
    : `<div class="note" id="costtable">No box spent anything.</div>`;
  const un = Array.isArray(u.unpriced) ? u.unpriced : [];
  const short = un.length
    ? `<div class="note" id="costprice">${un.length === 1 ? "One model had" : `${un.length} models had`} no price, so its tokens are counted and its dollars are not: ${
      esc(un.map(m => `${m.model} (${fmtExact(m.tokens)} tokens)`).join(", "))}. The figures above are short by its share.</div>`
    : "";

  const showing = pending ? `<div class="note cpending" id="costpending">${CO.reading ? `Asking for ${esc(costLabel(sel, year))}. ` : ""}Below is still ${esc(costLabel(shown, year))}.</div>` : "";
  const err = CO.error ? `<div class="note cerr" id="costerr">${esc(CO.error)}</div>` : "";
  redraw(coEl, head + picker + err + showing
    + `<div class="cbody${pending ? " pending" : ""}">${table}${short}</div>`);
}

coEl.addEventListener("click", e => {
  if (e.target.closest("#costrefresh")) { loadCost(true); return; }
  const kind = e.target.closest("#costkind [data-kind]");
  if (kind) { coChoose(kind.dataset.kind, CO.anchor); return; }
  const sel = coSel();
  if (e.target.closest("#costearlier")) { coChoose(sel.kind, costStep(sel, -1).from); return; }
  if (e.target.closest("#costlater")) coChoose(sel.kind, costStep(sel, 1).from);
});
