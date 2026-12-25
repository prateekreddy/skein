// ---------- a box's settings, beside its tabs (screen 12, SKEIN-1593) ----------
//
// The existing routes: `GET /api/boxes/<name>/settings` for what is set and what is in force, and
// one POST per setting (`tracking`, `identity`, `disk`, `privileged`, `uncovered`, the Start
// uncovered switch drawn under Mount cover only for a box that matches no repo, SKEIN-863, and
// `gh-broker`, GitHub through the broker, SKEIN-2002). Each change is
// saved as it is made, alone, and its row says whether it saved or the server's reason it did not.
// Each setting says when it takes effect; which is which is cockpit/src/boxview.mjs's
// `BOX_SETTING_WHEN`, from the code that reads each one.
//
// Below them, Stop and Delete (plan 1.10, SKEIN-1596). Delete first says what goes with the box,
// from `GET /api/boxes/<name>/unpushed` (asked of a running box, read from a stopped one's
// checkout), offers the safe step, asking its agent to push, as a control of its own, and deletes
// only once the box's name is typed: `POST /api/boxes/<name>/destroy` with `{"name": <typed>}`,
// which the server refuses otherwise. The words are cockpit/src/boxview.mjs's `destroyLoss`.
//
// Beside the push offer, "Save to this Mac" (SKEIN-1658): `POST /api/boxes/<name>/bundle` answers
// a git bundle of the branches no remote has and the browser saves it (`saveBoxToMac`, which the
// repo page's Remove uses too). It is its own press and its own state: Delete neither waits on it
// nor asks for it.
// Under Work tracking, Wire up (SKEIN-1723): choosing a connection mints nothing
// (`tracking::set_box_tracking` records the choice, and revokes a token minted elsewhere), so the
// box is given its own token by `POST /api/boxes/<name>/sync`, a press of its own on a running box.
// Its agent reads its MCP servers as it starts, so the answer offers
// `POST /api/boxes/<name>/restart-agent`; a box out of date is asked about whole (`askIfOlder`).
// What the button says is cockpit/src/tracking.mjs's `trkBoxWire`.
//
// Not here yet: renaming a box (no route renames one), and starting the agent with the sandbox (no
// setting holds it).
const boxSetEl = document.getElementById("boxset");
let boxSetOpen = false;
let boxSetTicket = 0;
let boxSetFor = "";
// What was last said under each setting of the box on the panel: `{ text, tone }` by its key.
let boxSetSaid = {};
// Stop and Delete's own state, for the box the panel is showing: whether Delete is open, what the
// loss route said (`undefined` while asking), what was typed, a press in flight, and the last
// thing said. A press keeps the state it was made on, by box name while it runs (`boxEnding`), so
// what comes of it is said of that box, whichever box's panel is open by then.
const boxEndFresh = name => ({ name, open: false, loss: undefined, typed: "", busy: "", asking: null, said: "", tone: "" });
let boxEnd = boxEndFresh("");
const boxEnding = new Map();
let boxLossTicket = 0;
// A save in flight for the box on screen, kept apart from `boxEnd.busy` so Stop and Delete stay
// pressable while the file is made.
let boxSaving = "";
// What the settings route last said of the box on the panel, and Wire up's own state: a press in
// flight, what it said, and whether to offer the agent's restart.
let boxSetCur = null;
let boxWiring = { name: "", busy: "", said: "", tone: "", restart: false };

function toggleBoxSettings() {
  boxSetOpen = !boxSetOpen;
  boxSetEl.hidden = !boxSetOpen;
  // Opened afresh, Delete starts closed: a loss read before the panel was closed may be stale.
  if (boxSetOpen) boxEnd = boxEndFresh("");
  renderBoxHead();
  if (boxSetOpen) loadBoxSettings(NX.box);
  const s = termOnScreen();
  if (s) requestAnimationFrame(() => fitTerm(s));
}
// `again` is a read after a save: one that fails leaves the panel, and what is being typed in it, as
// it is, and answers why.
async function loadBoxSettings(name, again = false) {
  if (!name) return;
  const ticket = ++boxSetTicket;
  if (boxSetFor !== name) boxSetEl.innerHTML = `<div class="bshead"><h2>Settings</h2></div><div class="note">asking for this box's settings…</div>`;
  if (!again) boxSetSaid = {};
  boxSetFor = name;
  if (boxEnd.name !== name) boxEnd = boxEnding.get(name) || boxEndFresh(name);
  let cur, sync;
  try {
    [cur, sync] = await Promise.all([
      boxAsk(`/api/boxes/${encodeURIComponent(name)}/settings`),
      boxAsk("/api/sync").catch(() => ({ connections: [] })),
    ]);
  } catch (e) {
    if (again) return e.message;
    if (ticket === boxSetTicket) boxSetEl.innerHTML = `<div class="bshead"><h2>Settings</h2></div><div class="note" id="bsnote">could not read ${esc(name)}'s settings: ${esc(e.message)}</div>`;
    return;
  }
  if (ticket !== boxSetTicket) return;
  boxSetCur = cur;
  if (boxWiring.name !== name) boxWiring = { name, busy: "", said: "", tone: "", restart: false };
  renderBoxSettings(name, boxSettingRows(cur, (sync && sync.connections) || []));
}
function settingControl(r) {
  const dis = r.disabled ? " disabled" : "";
  if (r.kind === "select") {
    return `<select data-set="${r.key}"${dis}>${r.options.map(o => `<option value="${esc(o.value)}"${o.value === r.value ? " selected" : ""}>${esc(o.label)}</option>`).join("")}</select>`;
  }
  if (r.kind === "text") return `<input type="text" data-set="${r.key}" value="${esc(r.value)}" placeholder="${esc(r.placeholder)}" spellcheck="false"${dis}>`;
  if (r.kind === "pair") {
    return `<span class="bspair"><input type="text" data-set="${r.key}" data-i="0" value="${esc(r.value[0])}" placeholder="${esc(r.placeholder[0])}" spellcheck="false" aria-label="Name">`
      + `<input type="text" data-set="${r.key}" data-i="1" value="${esc(r.value[1])}" placeholder="${esc(r.placeholder[1])}" spellcheck="false" aria-label="Email"></span>`;
  }
  if (r.kind === "switch") return `<button type="button" class="sw${r.value ? " on" : ""}" role="switch" aria-checked="${r.value}" data-set="${r.key}"${dis}><span></span></button>`;
  return `<span class="mono">${esc(r.value)}</span>`;
}
function boxSetSaidHtml(key) {
  const s = boxSetSaid[key];
  return `<div class="bssaid${s && s.tone ? ` ${s.tone}` : ""}" data-said="${key}" aria-live="polite">${esc(s ? s.text : "")}</div>`;
}
function boxSetSays(key, text, tone) {
  boxSetSaid[key] = { text, tone: tone || "" };
  const el = boxSetEl.querySelector(`[data-said="${key}"]`);
  if (el) { el.textContent = text; el.className = `bssaid${tone ? ` ${tone}` : ""}`; }
}
function renderBoxSettings(name, rows) {
  redraw(boxSetEl, `<div class="bshead"><h2>Settings</h2><span class="dim mono">${esc(name)}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" id="bsclose" aria-label="Close the settings">×</button></div>`
    + `<div class="bsrows">${rows.map(r => `<div class="bsrow" data-row="${r.key}"><div class="bsk"><span class="bsl">${esc(r.label)}</span>`
      + `<span class="bswhen">${esc(r.when)}</span></div><div class="bsv">${settingControl(r)}</div>`
      + (r.hint ? `<div class="bshint dim">${esc(r.hint)}</div>` : "")
      + `${boxSetSaidHtml(r.key)}${r.key === "tracking" ? `<div id="bswire"></div>` : ""}</div>`).join("")}</div>`
    + `<div class="bsfoot dim">Each change is saved as you make it.</div>`
    + `<div class="bsend" id="bsend" data-subject="${esc(name)}">${boxEndHtml()}</div>`, name);
  renderBoxEnd();
  renderBoxWire();
}

// ---------- Wire up ----------
// What Wire up was last drawn from, so the board's read redraws it only when that changed.
let boxWireDrawn = "";
function renderBoxWire() {
  const el = document.getElementById("bswire");
  if (!el) return;
  const name = boxSetFor;
  const w = trkBoxWire(boxSetCur, boxCanStop(boxNamed(name), groupOf), boxNamed(name)?.state);
  const busy = boxWiring.busy;
  boxWireDrawn = JSON.stringify([name, w, busy, boxWiring.said, boxWiring.restart]);
  redraw(el, `<div class="bsv"><button type="button" class="btn" id="bswirego"${w.disabled || busy ? " disabled" : ""}>`
    + `${esc(busy === "wiring" ? "Wiring…" : w.label)}</button></div>`
    + `<div class="bshint dim" id="bswiresays">${esc(w.says)}</div>`
    + `<div class="bssaid${boxWiring.tone ? ` ${boxWiring.tone}` : ""}" id="bswiresaid" aria-live="polite">${esc(boxWiring.said)}</div>`
    + (boxWiring.restart ? `<div class="bsv"><button type="button" class="btn" id="bsrestartagent"${busy ? " disabled" : ""}>`
      + `${esc(busy === "restarting" ? "Restarting…" : "Restart its agent now")}</button><span class="dim">It stops what it is doing.</span></div>` : ""), name);
}
// Every read of the box list (boot.js's `loadBoxes`): a box that was not running when the panel
// was drawn says "start it first" with Wire up held back, and once the board reads it running the
// button is offered without the panel being opened again (SKEIN-1827). Redrawn only when what it
// would say changed, so a tick never takes the button from under a press.
function boxWireOnBoard() {
  if (!boxSetOpen || !document.getElementById("bswire")) return;
  const w = trkBoxWire(boxSetCur, boxCanStop(boxNamed(boxSetFor), groupOf), boxNamed(boxSetFor)?.state);
  if (JSON.stringify([boxSetFor, w, boxWiring.busy, boxWiring.said, boxWiring.restart]) !== boxWireDrawn) renderBoxWire();
}
async function wireBox(name) {
  if (boxWiring.busy) return;
  boxWiring = { name, busy: "wiring", said: "", tone: "", restart: false };
  renderBoxWire();
  let d = {};
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/sync`, { method: "POST" });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    d = await r.json().catch(() => ({}));
  } catch (e) {
    if (boxWiring.name !== name) return;
    boxWiring = { name, busy: "", said: `Not wired: ${e.message}`, tone: "bad", restart: false };
    renderBoxWire();
    return;
  }
  if (boxWiring.name !== name) return;
  boxWiring = { name, busy: "", said: d.note || `${name} is wired up.`, tone: "ok", restart: !!d.restart_agent };
  // Read again, so the button says what pressing it would now do.
  if (boxSetFor === name) await loadBoxSettings(name);
}
async function restartWiredAgent(name) {
  if (boxWiring.busy) return;
  boxWiring.busy = "restarting";
  renderBoxWire();
  let d = {};
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/restart-agent`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ runtime: (boxSetCur && boxSetCur.agent) || "" }),
    });
    d = await r.json().catch(() => ({}));
    if (!d.ok) throw new Error(d.error || r.statusText || "no reason given");
  } catch (e) {
    // Out of date: its page asks about the whole box, whose start loads the tracker's tools too.
    if (!boxRestarts.get(name)?.busy) askIfOlder(name, d);
    if (boxWiring.name !== name) return;
    boxWiring = { ...boxWiring, busy: "", said: `Its agent was not restarted: ${e.message}`, tone: "bad" };
    renderBoxWire();
    return;
  }
  if (boxWiring.name !== name) return;
  boxWiring = { name, busy: "", said: "Its agent restarted, with the tracker's tools.", tone: "ok", restart: false };
  renderBoxWire();
}

// The whole box restarted, its agent with it, so the agent's restart is no longer offered.
function wiredBoxRestarted(name) {
  if (boxWiring.name !== name || !boxWiring.restart) return;
  boxWiring = { name, busy: "", said: "Its agent restarted, with the tracker's tools.", tone: "ok", restart: false };
  renderBoxWire();
}

// ---------- Stop and Delete ----------
// Whether Stop was last drawn offered, and why not, so the board's read redraws it when that changed.
let boxEndDrawn = "";
const boxEndKey = name => JSON.stringify([name, boxNotUpWhy(boxNamed(name), groupOf, "stop")]);
function renderBoxEnd() {
  const el = document.getElementById("bsend");
  if (!el) return;
  boxEndDrawn = boxEndKey(boxEnd.name);
  redraw(el, boxEndHtml(), boxEnd.name);
}
function boxEndHtml() {
  const name = boxEnd.name;
  const b = boxNamed(name);
  const canStop = boxCanStop(b, groupOf);
  const busy = !!boxEnd.busy;
  // Each disabled button says why (SKEIN-2011): Stop on a box that is not up by `boxNotUpWhy`
  // beside it, and the one waiting on the other's press by `boxEndWait`, under them both.
  const wait = boxEndWait(name, boxEnd.busy);
  let html = `<div class="bsrow" data-row="stop"><div class="bsk"><span class="bsl">Stop</span>`
    + `<span class="bswhen" id="bsstopwhen">${esc(canStop ? BOX_STOP_SAYS : boxNotUpWhy(b, groupOf, "stop"))}</span></div>`
    + `<div class="bsv"><button type="button" class="btn" id="bsstop"${canStop && !busy ? "" : ` disabled title="${esc(canStop ? wait : boxNotUpWhy(b, groupOf, "stop"))}"`}>${boxEnd.busy === "stopping" ? "Stopping…" : "Stop"}</button></div>`
    // Asked first of a box at work, in Restart's own form (`boxStopAsk`).
    + (boxEnd.asking && canStop ? `<div class="bsask" id="bsstopask" role="group" aria-label="${esc(boxEnd.asking.question)}"><b>${esc(boxEnd.asking.question)}</b> <span>${esc(boxEnd.asking.says)}</span> `
      + `<button type="button" class="btn" id="bsstopno">Cancel</button> <button type="button" class="btn primary" id="bsstopyes">${esc(boxEnd.asking.button)}</button></div>` : "")
    + `</div>`;
  html += `<div class="bsrow" data-row="delete"><div class="bsk"><span class="bsl">Delete</span>`
    + `<span class="bswhen">Removes the box and its checkout. It cannot be undone.</span></div>`
    + `<div class="bsv"><button type="button" class="btn danger" id="bsdel" aria-expanded="${boxEnd.open}"${busy ? ` disabled title="${esc(wait)}"` : ""}>Delete…</button></div>`;
  if (boxEnd.open) {
    if (boxEnd.loss === undefined) {
      html += `<div class="bsloss" id="bsloss">asking ${esc(name)} what it has not pushed…</div>`;
    } else {
      const l = destroyLoss(name, boxEnd.loss);
      const running = canStop;
      html += `<div class="bsloss ${l.tone}" id="bsloss"><div id="bslosssays">${esc(l.says)}</div>`
        + (l.from ? `<div class="dim" id="bslossfrom">${esc(l.from)}</div>` : "")
        + `<div class="bsoffer">`
        + (l.push && running ? `<button type="button" class="btn" id="bspush">Ask its agent to push first</button>` : "")
        + (l.push && !running ? `<span class="dim" id="bspushnote">To push it first, start it again and push from inside it.</span>` : "")
        + (saveOffered(boxEnd.loss) ? `<button type="button" class="btn" id="bssave" title="${esc(SAVE_SAYS)}"${boxSaving === name ? " disabled" : ""}>${boxSaving === name ? "Saving…" : "Save to this Mac"}</button>` : "")
        + `<button type="button" class="btn quiet" id="bsrecheck">Check again</button></div>`
        + (saveOffered(boxEnd.loss) ? `<div class="dim" id="bssavesays">${esc(SAVE_SAYS)}</div>` : "")
        + `</div>`
        + `<label class="bstype">Type <span class="mono">${esc(name)}</span> to delete it`
        + `<input type="text" id="bstyped" value="${esc(boxEnd.typed)}" spellcheck="false" autocomplete="off" aria-label="The box's name"></label>`
        + `<button type="button" class="btn danger" id="bsdelgo"${destroyArmed(name, boxEnd.typed) && !busy ? "" : " disabled"}>`
        + `${esc(boxEnd.busy === "deleting" ? "Deleting…" : l.button)}</button>`;
    }
  }
  html += `<div class="bssaid${boxEnd.tone ? ` ${boxEnd.tone}` : ""}" id="bsendsaid" aria-live="polite">${esc(boxEnd.said || wait)}</div></div>`;
  return html;
}
// Every read of the box list (boot.js's `takeBoxes`): a box that stopped, or came up, while its
// settings were open has Stop offered or held back, with its reason, without the panel being opened
// again (SKEIN-2011). Not while a press is in flight, and only when it changed, so a tick never
// takes a button, or the focus in the typed name, from under a person.
function boxEndOnBoard() {
  if (!boxSetOpen || !document.getElementById("bsend") || boxEnd.busy || boxEndKey(boxEnd.name) === boxEndDrawn) return;
  renderBoxEnd();
}
function endSays(end, said, tone) { end.said = said; end.tone = tone || ""; }
// What a press on `end` came to: on its box's own panel, or, with that panel no longer on screen, a
// refusal in a notice that names the box.
function endCame(end, said, tone) {
  end.busy = "";
  boxEnding.delete(end.name);
  endSays(end, said, tone);
  if (boxSetOpen && NX.place === "box" && boxEnd === end) renderBoxEnd();
  else if (tone === "bad") notice(`${end.name}: ${said}`, "warn");
}
async function askLoss(name) {
  const ticket = ++boxLossTicket;
  boxEnd.loss = undefined;
  renderBoxEnd();
  let u = null;
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/unpushed`);
    u = r.ok ? await r.json() : { known: false, why: ((await r.text()) || r.statusText).trim() };
  } catch (e) { u = { known: false, why: e.message }; }
  if (ticket !== boxLossTicket || boxEnd.name !== name) return;
  boxEnd.loss = u;
  renderBoxEnd();
}
// Stop as it is pressed: at once on a box with no turn to cut off, asked first on one at work.
function pressStop(name) {
  if (boxEnd.busy || boxEnd.asking) return;
  boxEnd.asking = boxStopAsk(boxNamed(name), groupOf);
  if (!boxEnd.asking) { stopBox(name); return; }
  endSays(boxEnd, "");
  renderBoxEnd();
  // Cancel has the focus, so a stray Enter costs nothing.
  document.getElementById("bsstopno")?.focus();
}
function cancelStop() {
  boxEnd.asking = null;
  renderBoxEnd();
  document.getElementById("bsstop")?.focus();
}
async function stopBox(name) {
  const end = boxEnd;
  end.asking = null;
  end.busy = "stopping"; endSays(end, "");
  boxEnding.set(name, end);
  renderBoxEnd();
  let came = ["Stopped. Its checkout is kept.", "ok"];
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/stop`, { method: "POST" });
    const d = await r.json().catch(() => ({}));
    if (!d.ok) throw new Error(d.error || r.statusText || "no reason given");
  } catch (e) { came = [`Not stopped: ${e.message}`, "bad"]; }
  await loadBoxes();
  endCame(end, ...came);
  if (boxEnd === end && end.open) askLoss(name);
}
async function deleteBox(name) {
  const end = boxEnd, typed = end.typed;
  if (!destroyArmed(name, typed) || end.busy) return;
  end.busy = "deleting"; endSays(end, "");
  boxEnding.set(name, end);
  renderBoxEnd();
  let d;
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/destroy`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: typed }),
    });
    d = await r.json().catch(() => ({}));
    if (!d.ok) throw new Error(d.error || r.statusText || "no reason given");
  } catch (e) { endCame(end, `Not deleted: ${e.message}`, "bad"); return; }
  // Gone, and its settings with it; another box's stay as they are. A warning is something left for
  // the person to do (a token not revoked, a clone left behind), so it is a notice the page draws,
  // which outlives the box's view (SKEIN-1651).
  boxEnding.delete(name);
  if (boxEnd === end) {
    boxEnd = boxEndFresh("");
    if (boxSetOpen) toggleBoxSettings();
  }
  closeBox(name, true);
  notice(destroyNotice(name, d), "warn");
  await loadBoxes();
}
// The safe step: the request typed into the agent's session and not sent, on the Agent tab, so
// the person reads what it will be asked and presses Enter. Check again reads the loss afresh.
async function askAgentToPush(name) {
  const end = boxEnd;
  if (end.asking) return;
  end.asking = true;
  endSays(end, "Waiting for its terminal to connect…");
  const asked = typeToAgent(name, DESTROY_PUSH_ASK);
  renderBoxEnd();
  const typed = await asked;
  end.asking = false;
  if (typed) endSays(end, "Typed into its Agent tab, not sent: read it there and press Enter. Once it has pushed, Check again.", "ok");
  else endSays(end, "Nothing was typed: its terminal is not connected. Once its Agent tab shows the agent again, press Ask its agent to push first again.", "bad");
  if (boxEnd === end) renderBoxEnd();
}
// ---------- Save to this Mac (SKEIN-1658) ----------
// The bundle fetched and handed to the browser as a download; answers what to say about it, or
// throws the server's reason. Shared with the repo page's Remove.
async function saveBoxToMac(name) {
  const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/bundle`, { method: "POST" });
  if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
  const { file, branches } = savedFile(name, r.headers.get("X-Skein-File"), r.headers.get("X-Skein-Branches"));
  const url = URL.createObjectURL(await r.blob());
  const a = document.createElement("a");
  a.href = url; a.download = file; a.hidden = true;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
  return savedSays(file, branches);
}
async function saveFromDelete(name) {
  if (boxSaving) return;
  const end = boxEnd;
  boxSaving = name; endSays(end, "");
  renderBoxEnd();
  try { endSays(end, await saveBoxToMac(name), "ok"); }
  catch (e) { endSays(end, `Not saved: ${e.message}`, "bad"); }
  boxSaving = "";
  if (boxEnd === end) renderBoxEnd();
  else if (end.tone === "bad") notice(`${name}: ${end.said}`, "warn");
}
// Save one setting: its write alone, then the panel read again so it shows what is now in force. One
// at a time, in the order they were made. `fields` are the ones it carries (`rdSent`, redraw.js), so
// what is typed in them meanwhile stays.
let boxSetSaving = Promise.resolve();
const boxSetLast = new Map();       // box and setting -> its latest save, the one the row speaks of
function saveBoxSetting(name, key, value, fields = []) {
  const w = boxSettingWrite(key, value);
  if (!w) return;
  const settle = rdSent(fields), row = `${name} ${key}`;
  boxSetLast.set(row, settle);
  boxSetSays(key, "saving…");
  boxSetSaving = boxSetSaving.then(async () => {
    const said = await sendBoxSetting(name, key, w, settle);
    if (boxSetLast.get(row) !== settle) return;
    boxSetLast.delete(row);
    if (boxSetFor === name) boxSetSays(key, said.text, said.tone);
    else if (said.tone === "bad") notice(`In ${name}'s settings: ${said.text}`, "warn");
  });
}
async function sendBoxSetting(name, key, w, settle) {
  let warning = "";
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/${w.path}`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(w.body),
    });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    if (r.status === 200) warning = ((await r.json().catch(() => ({}))).warning) || "";
  } catch (e) {
    settle(false);
    // The choice refused is drawn as the server has it.
    if (boxSetFor === name) await loadBoxSettings(name, true);
    return { text: `Not saved: ${e.message}`, tone: "bad" };
  }
  settle(true);
  const saved = warning ? { text: `Saved, but ${warning}`, tone: "bad" } : { text: "Saved.", tone: "ok" };
  if (boxSetFor !== name) return saved;
  // What Wire up last said was about the connection before this change.
  if (key === "tracking") boxWiring = { name, busy: "", said: "", tone: "", restart: false };
  const unread = await loadBoxSettings(name, true);
  return unread && !warning ? { text: `Saved, but skein could not read the settings again: ${unread}. Close and open Settings to see them.`, tone: "bad" } : saved;
}
boxSetEl.addEventListener("click", e => {
  if (e.target.closest("#bsclose")) { toggleBoxSettings(); return; }
  const name = boxEnd.name;
  if (e.target.closest("#bsstop")) { pressStop(name); return; }
  if (e.target.closest("#bsstopno")) { cancelStop(); return; }
  if (e.target.closest("#bsstopyes")) { if (boxEnd.asking) stopBox(name); return; }
  if (e.target.closest("#bswirego")) { wireBox(boxSetFor); return; }
  if (e.target.closest("#bsrestartagent")) { restartWiredAgent(boxSetFor); return; }
  if (e.target.closest("#bsdel")) {
    boxEnd.open = !boxEnd.open; endSays(boxEnd, "");
    if (boxEnd.open) askLoss(name); else renderBoxEnd();
    return;
  }
  if (e.target.closest("#bsrecheck")) { askLoss(name); return; }
  if (e.target.closest("#bspush")) { askAgentToPush(name); return; }
  if (e.target.closest("#bssave")) { saveFromDelete(name); return; }
  if (e.target.closest("#bsdelgo")) { deleteBox(name); return; }
  const sw = e.target.closest("button.sw[data-set]");
  if (sw && !sw.disabled) saveBoxSetting(boxSetFor, sw.dataset.set, !sw.classList.contains("on"));
});
// Typing the name arms the delete; the input is not redrawn, so it keeps its focus.
boxSetEl.addEventListener("input", e => {
  if (e.target.id !== "bstyped") return;
  boxEnd.typed = e.target.value;
  const go = document.getElementById("bsdelgo");
  if (go) go.disabled = !destroyArmed(boxEnd.name, boxEnd.typed) || !!boxEnd.busy;
});
boxSetEl.addEventListener("keydown", e => {
  if (e.key === "Escape" && boxEnd.asking) { e.preventDefault(); cancelStop(); return; }
  if (e.target.id === "bstyped" && e.key === "Enter") deleteBox(boxEnd.name);
});
boxSetEl.addEventListener("change", e => {
  const el = e.target.closest("[data-set]");
  if (!el) return;
  const key = el.dataset.set;
  if (key === "identity") {
    const [n, m] = boxSetEl.querySelectorAll('[data-set="identity"]');
    saveBoxSetting(boxSetFor, key, [n.value, m.value], [n, m]);
  } else saveBoxSetting(boxSetFor, key, el.value, [el]);
});
