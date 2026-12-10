// ---------- Settings → Cost (screen 8, SKEIN-1623) ----------
//
// One period, chosen with the picker or by clicking a bar or a day, and every figure on the page
// is `/api/usage?from=&to=` for it. The all-time answer is asked for too, once, for the two things
// that are not the period's own: the chart of periods around it and the comparison with the one
// before. What each figure says is cockpit/src/usage.mjs (`costPeriod`, `costBars`, `costCompare`,
// `costBoxes`, `costRepos`, `costModels`, `costOwn`, `costDays`, `costTokenMix`); this asks and draws.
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
  const r = await fetch(`/api/usage${q}`, { headers: { accept: "application/json" } });
  if (r.status !== 200) throw new Error((await r.text().catch(() => "")) || `the server answered ${r.status}`);
  return r.json();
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

const coBar = (pct, cls = "") => `<span class="cbar${cls ? ` ${cls}` : ""}"><i style="width:${Math.max(0, Math.min(100, pct))}%"></i></span>`;
const coSub = (title, note = "", right = "") =>
  `<div class="csub"><span class="lab">${esc(title)}</span>${note ? `<span class="dim">${esc(note)}</span>` : ""}<span class="grow"></span>${right}</div>`;
const coStat = (key, title, value, note) =>
  `<div class="cstat" data-stat="${key}"><span class="dim">${esc(title)}</span><span class="cv">${esc(value)}</span><span class="cn">${esc(note)}</span></div>`;

function drawCost() {
  const sel = coSel();
  const today = coToday();
  const year = today ? Number(today.slice(0, 4)) : undefined;
  const u = CO.cur;
  const shown = CO.shown;
  const read = u ? usageRead(u.read_at, u.fresh, Date.now()) : null;

  const head = `<div class="phead"><h1>Cost</h1>`
    + `<span class="dim cread${read && read.stale ? " stale" : ""}" id="costread">${esc(read
      ? `${read.text[0].toUpperCase()}${read.text.slice(1)}, from each box's own transcripts.`
      : CO.reading ? "Reading each box's transcripts…" : "Not read yet.")}</span>`
    + `<span class="pgrow"></span>${u && u.prices_as_of ? `<span class="dim">List prices as of ${esc(u.prices_as_of)}</span>` : ""}`
    + `<button type="button" class="btn" id="costrefresh"${CO.reading ? " disabled" : ""}>${CO.refreshing ? "Reading…" : "Refresh"}</button></div>`;

  // The picker. Later stops at the period that holds today; Earlier at the first day with spend.
  const run = costRunning(sel, today);
  const first = CO.all && Array.isArray(CO.all.daily) ? CO.all.daily.map(d => d.day).sort()[0] : null;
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
    coEl.innerHTML = head + picker + body;
    return;
  }

  // Every figure below is `u`'s, which answers `shown`. While another period is being asked for,
  // the figures stay up dimmed and say which period they are, rather than wear the new label.
  const pending = !coSame(shown, sel);
  const t = u.totals || {};
  const srun = costRunning(shown, today);
  const sOne = COST_KINDS.find(k => k.kind === shown.kind).one;
  // The period in words that end a sentence: "today", "this week", "on Wed 2 Dec", "in December 2026".
  const inWhat = shown.kind === "all" ? "so far"
    : srun.state === "running" ? (shown.kind === "day" ? "today" : `this ${sOne}`)
    : `${shown.kind === "day" ? "on" : "in"} ${costLabel(shown, year)}`;
  const spentTitle = shown.kind === "all" ? "Spent in all" : `Spent ${inWhat}`;
  const cmp = costCompare(CO.all, shown, today);
  const boxes = costBoxes(u, CO.all, shown, today);
  const busiest = boxes.rows[0];
  const mix = costTokenMix(u);
  const own = costOwn(u, CO.all, shown);
  const stats = `<div class="cstats">`
    + coStat("spent", spentTitle, usd(t.cost), "At list prices")
    + (cmp ? coStat("against", cmp.title, cmp.value, cmp.note) : "")
    + coStat("tokens", "Tokens", fmtTok(t.tokens), mix.slice(0, 3).map(m => `${m.share} ${m.label}`).join(" · "))
    + coStat("busiest", "Busiest", busiest ? busiest.name : "—", busiest ? `${usd(busiest.cost)} · ${usagePct(busiest.cost, t.cost)} of the ${sOne || "total"}` : "No box spent anything")
    + coStat("own", "skein's own calls", usd(own.cost), `${fmtExact(own.calls)} call${own.calls === 1 ? "" : "s"}`)
    + `</div>`;

  const bars = costBars(CO.all, shown, today);
  const topBar = Math.max(0, ...bars.map(b => b.cost));
  const barKind = shown.kind === "all" ? "month" : shown.kind;
  const chart = bars.length
    ? coSub(`${COST_KINDS.find(k => k.kind === barKind).label} by ${barKind}`, `click a bar to show that ${barKind}`)
      + `<div class="cchart" id="costchart">${bars.map(b => `<button type="button" class="cb${b.on ? " on" : ""}" data-kind="${b.kind}" data-from="${b.from}"`
        + ` aria-label="${esc(b.long)}, ${esc(usd(b.cost))}${b.running ? ", so far" : ""}"${b.on ? ' aria-current="true"' : ""}>`
        + `<span class="cbv">${esc(usd(b.cost).replace(/\.\d\d$/, ""))}</span>`
        + `<span class="cbb" style="height:${topBar > 0 ? Math.max(b.cost > 0 ? 2 : 0, Math.round((b.cost / topBar) * 96)) : 0}px"></span>`
        + `<span class="cbl">${esc(b.label)}</span></button>`).join("")}</div>`
    : "";

  const days = costDays(u, shown, today);
  const topDay = Math.max(0, ...days.rows.map(d => d.cost));
  const dayList = days.rows.length
    ? coSub(`Days in this ${sOne}`, "click a day to show it alone")
      + `<div id="costdays">${days.rows.map(d => `<button type="button" class="crow cday" data-day="${d.day}">`
        + `<span class="cnm">${esc(d.label)}</span>${coBar(topDay > 0 ? d.pct : 0)}<span class="cnum">${esc(usd(d.cost))}</span>`
        + `<span class="cmix">${esc(d.mix)}</span></button>`).join("")}</div>`
      + (days.ahead ? `<div class="cfoot dim">${days.ahead === 1 ? "One day has" : `${days.ahead} days have`} not happened yet.</div>` : "")
    : "";

  const boxList = coSub("By box", inWhat)
    + `<div id="costboxes">${boxes.rows.length ? boxes.rows.map(b => `<div class="cbox" data-box="${esc(b.name)}">`
      + `<div class="cboxl"><span class="cbn">${esc(b.name)}</span><span class="cbr">${esc(b.repo)}</span>${coBar(b.pct)}`
      + `<span class="cnum">${esc(usd(b.cost))}</span><span class="cnum ctok">${esc(fmtTok(b.tokens))} tokens</span></div>`
      + `<span class="cmix">Active ${esc(b.active)}${b.mix ? ` · ${esc(b.mix)}` : ""}</span></div>`).join("")
      : `<div class="note">No box spent anything ${esc(inWhat)}.</div>`}</div>`
    + (boxes.idle.length ? `<div class="cfoot dim" id="costidle">${esc(boxes.idle.join(", "))} spent nothing ${esc(inWhat)}.</div>` : "");

  const frow = (name, pct, cost, extra, cls = "") => `<div class="crow${cls ? ` ${cls}` : ""}"><span class="cnm">${esc(name)}</span>${coBar(pct, cls)}`
    + `<span class="cnum">${esc(cost)}</span><span class="cnum cx">${esc(extra)}</span></div>`;
  const repos = costRepos(u);
  const models = costModels(u);
  const un = Array.isArray(u.unpriced) ? u.unpriced : [];
  const aside = `<aside class="cside" aria-label="Cost by repo, model and skein's own calls">`
    + coSub("By repo", inWhat)
    + `<div id="costrepos">${repos.length ? repos.map(r => frow(r.repo, r.pct, usd(r.cost), r.share)).join("") : `<div class="note">No repo's box spent anything.</div>`}</div>`
    + coSub("By model", inWhat)
    + `<div id="costmodels">${models.length ? models.map(m => frow(m.model, m.pct, m.priced ? usd(m.cost) : "no price", `${fmtTok(m.tokens)}`, "model")).join("") : `<div class="note">No model was used.</div>`}</div>`
    + coSub("skein's own calls", `${usd(own.cost)} · ${fmtExact(own.calls)} call${own.calls === 1 ? "" : "s"}`)
    + `<div id="costown">${own.rows.length ? own.rows.map(s => frow(s.words, s.pct, usd(s.cost), fmtExact(s.calls), "own")).join("") : `<div class="note">skein made no calls of its own ${esc(inWhat)}.</div>`}`
    + own.lines.map(l => `<div class="cline">${esc(l)}</div>`).join("") + `</div>`
    + coSub("What the tokens were", inWhat)
    + `<div class="cmixbar" id="costmix">${mix.map(m => `<i class="${m.key}" style="width:${m.width.toFixed(2)}%"></i>`).join("")}</div>`
    + `<div class="cline">${mix.map(m => `${esc(m.share)} ${esc(m.label)}`).join(" · ")}. Nearly all of a turn's tokens are usually the conversation so far, sent again on every turn, so the cost follows how much context a turn carries and how many turns there are.</div>`
    + (un.length
      ? `<div class="ccheck bad" id="costprice"><span>!</span><span>${un.length === 1 ? "One model had" : `${un.length} models had`} no price, so its tokens are counted and its dollars are not: ${esc(un.map(m => `${m.model} (${fmtExact(m.tokens)} tokens)`).join(", "))}. The figures above are short by its share.</span></div>`
      : `<div class="ccheck ok" id="costprice"><span>✓</span><span>Every model used ${esc(inWhat)} had a price, so no tokens are counted at zero.</span></div>`)
    + `</aside>`;

  const showing = pending ? `<div class="note cpending" id="costpending">${CO.reading ? `Asking for ${esc(costLabel(sel, year))}. ` : ""}Below is still ${esc(costLabel(shown, year))}.</div>` : "";
  const err = CO.error ? `<div class="note cerr" id="costerr">${esc(CO.error)}</div>` : "";
  coEl.innerHTML = head + picker + err + showing
    + `<div class="cbody${pending ? " pending" : ""}">${stats}<div class="cwrap"><div class="cmain">${chart}${dayList}${boxList}</div>${aside}</div></div>`;
}

coEl.addEventListener("click", e => {
  if (e.target.closest("#costrefresh")) { loadCost(true); return; }
  const kind = e.target.closest("#costkind [data-kind]");
  if (kind) { coChoose(kind.dataset.kind, CO.anchor); return; }
  const sel = coSel();
  if (e.target.closest("#costearlier")) { coChoose(sel.kind, costStep(sel, -1).from); return; }
  if (e.target.closest("#costlater")) { coChoose(sel.kind, costStep(sel, 1).from); return; }
  const bar = e.target.closest("#costchart [data-from]");
  if (bar) { coChoose(bar.dataset.kind, bar.dataset.from); return; }
  const day = e.target.closest("#costdays [data-day]");
  if (day) coChoose("day", day.dataset.day);
});
