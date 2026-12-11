// ---------- a box: its header line, its tabs, and its terminals (SKEIN-1593) ----------
//
// Screen 2: one header line, then the tabs Agent, Shell, Files, Transcript and Rules, and the box's
// settings beside them when opened (screen 12). Which tab is which, and what the header says of a
// state, is cockpit/src/boxview.mjs; this draws and acts.
//
// The terminal is the current cockpit's (`createSession`, src/web/app/board.js), moved rather than
// redesigned: the same socket (`/api/boxes/<name>/terminal?agent=<runtime>`, or `?shell=1` for the
// box's shell), the same binary PTY frames one way and keystrokes the other, the same
// `{"resize":{"cols","rows"}}` frame the server's terminal route parses, the same OSC 52 copy, and
// the same Shift+Enter that sends Ctrl+J to an agent (SKEIN-1243). What is not carried yet is the
// old page's recovery machinery around it (automatic retries, the waiting-for-a-slot strip); a
// dropped terminal says so and a click reconnects it.
//
// The header carries Restart (SKEIN-1720: skein picks the agent alone or the whole box, and asks in
// the page when a restart costs something) and Attach (box-attach.js, SKEIN-1721).
const NX_CLOSE_NOTHING_TO_RECONNECT = 4001;   // the server's close code for a session that ended
const terms = new Map();                       // box name -> its agent's terminal session
const shells = new Map();                      // box name -> its shell's terminal session
const termsEl = document.getElementById("terms");
let nxClipboard = "";

// Which tab each box has open, kept across a reload as a convenience.
const NX_BOX_PANES = "skein.next.boxpanes";
const boxPanes = (() => {
  try { return JSON.parse(localStorage.getItem(NX_BOX_PANES) || "{}") || {}; } catch { return {}; }
})();
const paneOf = name => boxPane(boxPanes[name]);
function setPane(name, pane) {
  boxPanes[name] = pane;
  try { localStorage.setItem(NX_BOX_PANES, JSON.stringify(boxPanes)); } catch { /* a convenience */ }
}

function renderBoxHead() {
  const head = document.getElementById("boxhead");
  const name = NX.box;
  const b = boxNamed(name);
  if (!b) {
    head.innerHTML = `<span class="dot stop"></span><span class="bname">${esc(name || "")}</span>`
      + `<span class="bstate">${NX.boxesAt ? "not in the fleet" : ""}</span>`;
    renderBoxTabs();
    return;
  }
  const st = boxHeadState(b, Date.now(), { groupOf, labelOf, railDot });
  const rs = boxRestartPlan(b, groupOf);
  const mine = boxRestart.name === name ? boxRestart : null;
  // The header is drawn afresh on every change the fleet reports, so the focus inside it (the
  // confirmation's Cancel, most of all) is put back where it was.
  const focused = head.contains(document.activeElement) ? document.activeElement.id : "";
  head.innerHTML = `<span class="dot ${st.dot}"></span><span class="bname">${esc(b.name)}</span>`
    + (b.repo ? `<span class="dim">${esc(b.repo)}</span>` : "")
    + (b.branch ? `<span class="mono" style="color:var(--text-2)">${esc(b.branch)}</span>` : "")
    + `<span class="bstate${st.tone ? ` ${st.tone}` : ""}" id="boxstate">${esc(st.word)}</span>`
    + `<span class="grow"></span>`
    + `<button type="button" class="btn" id="boxattachbtn" title="Attach files to this box's agent (shift-click for a folder). Pasting or dropping a file does the same.">Attach</button>`
    + `<button type="button" class="btn" id="boxrestartbtn" title="${esc(rs.can ? rs.title : "It is not running, so there is nothing to restart.")}"`
    + `${rs.can && !(mine && (mine.busy || mine.asking)) ? "" : " disabled"}>${mine && mine.busy ? "Restarting…" : "Restart"}</button>`
    + `<button type="button" class="btn${boxSetOpen ? " on" : ""}" id="boxsetbtn" aria-pressed="${boxSetOpen}" title="This box's settings">Settings</button>`
    + (st.detail ? `<div class="bdetail${st.tone === "attn" ? " bad" : ""}" id="boxdetail">${esc(st.detail)}</div>` : "")
    // Where a start is, or where a failed one stopped and what that leaves to do.
    + (st.step ? `<div class="bdetail" id="boxstep">${esc(st.step)}</div>` : "")
    + (st.todo ? `<div class="bdetail" id="boxtodo">${esc(st.todo)}</div>` : "")
    + restartLine(mine);
  if (focused) document.getElementById(focused)?.focus();
  renderBoxTabs();
}
// The confirmation, built into the page rather than `confirm()`, whose buttons say OK and Cancel:
// the button that does it says what it does. Or, after a press, what became of it.
function restartLine(r) {
  if (!r) return "";
  if (r.asking) {
    return `<div class="bdetail" id="boxrestartask" role="group" aria-label="${esc(r.plan.question)}">`
      + `<b>${esc(r.plan.question)}</b> <span id="boxrestartsays">${esc(r.plan.says)}</span> `
      + `<button type="button" class="btn" id="boxrestartno">Cancel</button> `
      + `<button type="button" class="btn primary" id="boxrestartyes">${esc(r.plan.button)}</button></div>`;
  }
  return r.said ? `<div class="bdetail${r.tone === "bad" ? " bad" : ""}" id="boxrestartsaid" aria-live="polite">${esc(r.said)}</div>` : "";
}
document.getElementById("boxhead").addEventListener("click", e => {
  if (e.target.closest("#boxsetbtn")) toggleBoxSettings();
  else if (e.target.closest("#boxattachbtn")) pickAttachment(NX.box, e.shiftKey);
  else if (e.target.closest("#boxrestartbtn")) pressBoxRestart(NX.box);
  else if (e.target.closest("#boxrestartno")) cancelBoxRestart();
  else if (e.target.closest("#boxrestartyes") && boxRestart.asking) restartBoxNow(boxRestart.name, boxRestart.plan);
});
document.getElementById("boxhead").addEventListener("keydown", e => {
  if (e.key === "Escape" && boxRestart.asking) { e.preventDefault(); cancelBoxRestart(); }
});

// ---------- Restart (SKEIN-1720) ----------
//
// Which restart, and whether to ask, is cockpit/src/boxview.mjs's `boxRestartPlan`; this asks and
// sends. One restart at a time per box: the button is disabled while one is asked or in flight,
// and what was agreed to is the plan the question showed, even if the box moved on meanwhile.
let boxRestart = { name: "", plan: null, asking: false, busy: false, said: "", tone: "" };
function pressBoxRestart(name) {
  const plan = boxRestartPlan(boxNamed(name), groupOf);
  if (!plan || !plan.can || (boxRestart.name === name && (boxRestart.busy || boxRestart.asking))) return;
  if (!plan.ask) { restartBoxNow(name, plan); return; }
  boxRestart = { name, plan, asking: true, busy: false, said: "", tone: "" };
  renderBoxHead();
  // Cancel has the focus, so a stray Enter costs nothing.
  document.getElementById("boxrestartno")?.focus();
}
function cancelBoxRestart() {
  boxRestart = { name: "", plan: null, asking: false, busy: false, said: "", tone: "" };
  renderBoxHead();
  const s = termOnScreen();
  if (s) s.term.focus();
}
// Whether a box's terminals are held closed: during a whole-box restart, whose stop ends their tmux
// server. A terminal left open would reconnect into the middle of the start, and the reconnect
// starts a box that has no session, which is the restart's own job.
const restartHolds = name => boxRestart.name === name && boxRestart.busy && !!boxRestart.plan?.whole;
async function restartBoxNow(name, plan) {
  boxRestart = { name, plan, asking: false, busy: true, said: plan.doing, tone: "" };
  if (plan.whole) { dropTerm(terms, name); dropTerm(shells, name); }
  if (NX.place === "box" && NX.box === name) showBox(name); else renderBoxHead();
  let d;
  try {
    const r = await fetch(`/api/boxes/${encodeURIComponent(name)}/${plan.path}`, plan.body
      ? { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(plan.body) }
      : { method: "POST" });
    d = await r.json().catch(() => ({ ok: false, error: r.statusText }));
  } catch (e) { d = { ok: false, error: e.message }; }
  boxRestart = { name, plan: null, asking: false, busy: false,
    said: d.ok ? plan.done : `${plan.failed}: ${d.error || "no reason given"}`, tone: d.ok ? "ok" : "bad" };
  // The agent's terminal was attached to the session that just ended: drop it, so showing the box
  // opens one onto the new session.
  if (d.ok && !plan.whole) dropTerm(terms, name);
  if (NX.place === "box" && NX.box === name) showBox(name); else renderBoxHead();
  loadBoxes();
}

function renderBoxTabs() {
  const el = document.getElementById("boxtabs");
  const name = NX.box;
  const on = paneOf(name);
  el.innerHTML = BOX_PANES.map(p => {
    const n = p.key === "rules" ? rulesCount(rulesRead.get(name)) : "";
    return `<button type="button" class="btab${p.key === on ? " on" : ""}" role="tab" aria-selected="${p.key === on}" data-pane="${p.key}">`
      + `${esc(p.label)}${n ? `<span class="btn-n">${esc(n)}</span>` : ""}</button>`;
  }).join("");
}
document.getElementById("boxtabs").addEventListener("click", e => {
  const t = e.target.closest("[data-pane]");
  if (!t || !NX.box) return;
  setPane(NX.box, t.dataset.pane);
  showBox(NX.box);
});

function createTerm(name, kind) {
  const b = boxNamed(name);
  const runtime = (b && b.agent) || "claude";
  const host = document.createElement("div");
  host.className = "thost";
  host.dataset.box = name;
  host.dataset.kind = kind;
  termsEl.append(host);
  const disco = document.createElement("div");
  disco.className = "disco";
  disco.innerHTML = `<div class="disco-card"><div class="t">session not connected</div><div class="b">click to reconnect</div></div>`;
  disco.addEventListener("click", () => reconnectTerm(name, kind));
  host.append(disco);
  // cursorBlink off, as on the current cockpit: a blinking cursor reads as typing lag.
  const term = new Terminal({ fontFamily: "ui-monospace,'JetBrains Mono','SF Mono',Menlo,monospace", fontSize: 13,
    cursorBlink: false, customGlyphs: true, scrollback: 8000,
    theme: { background: "#06080a", foreground: "#e6edf3", cursor: "#7c7cf0" } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(host);
  // OSC 52: a TUI copies by emitting it; xterm ignores it unless told. Stashed for ⌘C as well,
  // because a write outside a user gesture is refused by some browsers.
  term.parser.registerOscHandler(52, data => {
    const semi = data.indexOf(";");
    const payload = semi === -1 ? data : data.slice(semi + 1);
    if (!payload || payload === "?") return true;
    try {
      const text = new TextDecoder().decode(Uint8Array.from(atob(payload), c => c.charCodeAt(0)));
      if (!text) return true;
      nxClipboard = text;
      if (navigator.clipboard?.writeText) navigator.clipboard.writeText(text).catch(() => {});
    } catch { /* not base64: nothing to copy */ }
    return true;
  });
  const proto = location.protocol === "https:" ? "wss" : "ws";
  // The shell is the route's `?shell=1`: a plain shell in the box (`sandbox::shell_argv`, or
  // `$SKEIN_SHELL_CMD`), beside the agent's session rather than in it.
  const ws = kind === "shell"
    ? new WebSocket(`${proto}://${location.host}/api/boxes/${encodeURIComponent(name)}/terminal?shell=1`)
    : new WebSocket(`${proto}://${location.host}/api/boxes/${encodeURIComponent(name)}/terminal?agent=${encodeURIComponent(runtime)}`);
  ws.binaryType = "arraybuffer";
  const s = { name, kind, term, fit, ws, host, dead: false, ended: false };
  (kind === "shell" ? shells : terms).set(name, s);
  ws.onopen = () => {
    if (NX.place === "box" && NX.box === name && paneOf(name) === kind) fitTerm(s);
    // An attachment that waited for this terminal (box-attach.js) is handed over now.
    flushAttach(attachSid(name, kind));
  };
  ws.onmessage = e => term.write(typeof e.data === "string" ? e.data : new Uint8Array(e.data));
  // A session that ended (4001) is not covered: its last words are the explanation. Anything else
  // is a terminal that dropped, and the cover offers to reconnect it.
  ws.onclose = e => {
    s.dead = true;
    s.ended = e.code === NX_CLOSE_NOTHING_TO_RECONNECT;
    host.classList.add("dead");
    host.classList.toggle("ended", s.ended);
  };
  term.attachCustomKeyEventHandler(e => {
    // The tab keys belong to the page even inside a terminal; the page's capture listener acts on
    // them, and xterm must not also send them.
    if (tabShortcutFor(e)) return false;
    if (["palette", "new-box"].includes(shortcutFor(e, { inTerm: true, boxOpen: true }))) return false;
    if (e.key !== "Enter" || !e.shiftKey || e.ctrlKey || e.altKey || e.metaKey || e.isComposing) return true;
    if (e.type === "keydown") {
      e.preventDefault();
      if (ws.readyState === 1) ws.send(new TextEncoder().encode("\n"));
    }
    return false;
  });
  term.onData(d => { if (ws.readyState === 1) ws.send(new TextEncoder().encode(d)); });
  term.onResize(() => sendSize(s));
  return s;
}
function sendSize(s) {
  if (s.ws.readyState === 1) s.ws.send(JSON.stringify({ resize: { cols: s.term.cols, rows: s.term.rows } }));
}
function fitTerm(s) {
  try { s.fit.fit(); } catch { /* not laid out yet */ }
  sendSize(s);
}
function dropTerm(map, name) {
  const s = map.get(name);
  if (!s) return;
  try { s.ws.close(); } catch { /* already closed */ }
  s.term.dispose(); s.host.remove(); map.delete(name);
}
function reconnectTerm(name, kind) {
  dropTerm(kind === "shell" ? shells : terms, name);
  showBox(name);
}
// The terminal on screen, if the open tab is one.
function termOnScreen() {
  if (NX.place !== "box" || !NX.box) return null;
  const pane = paneOf(NX.box);
  return pane === "agent" ? terms.get(NX.box) : pane === "shell" ? shells.get(NX.box) : null;
}
// Show a box with its open tab. A terminal is made the first time its tab is shown and kept, so
// switching tabs never drops a session; the other tabs ask the box again each time they are shown.
function showBox(name) {
  renderBoxHead();
  renderAttachSaid();
  const pane = paneOf(name);
  const isTerm = pane === "agent" || pane === "shell";
  termsEl.classList.toggle("on", isTerm);
  for (const el of document.querySelectorAll("#place-box .bpane")) el.classList.toggle("on", el.id === `bp-${pane}`);
  let s = null;
  if (isTerm && !restartHolds(name)) s = (pane === "shell" ? shells : terms).get(name) || createTerm(name, pane);
  for (const t of [...terms.values(), ...shells.values()]) t.host.classList.toggle("on", t === s);
  if (s) requestAnimationFrame(() => { fitTerm(s); s.term.focus(); });
  else if (pane === "files") showFiles(name);
  else if (pane === "transcript") showTranscript(name);
  else if (pane === "rules") showRules(name);
  if (!rulesRead.has(name)) loadRules(name);
  if (boxSetOpen) loadBoxSettings(name);
}
// The name the frame calls: going to a box shows it.
const showTerm = showBox;
// Open a box: a tab for it if it has none, then go to it.
function openBox(name) {
  if (!NX.tabs.includes(name)) NX.tabs.push(name);
  go("box", name);
}
function closeBox(name) {
  const i = NX.tabs.indexOf(name);
  if (i < 0) return;
  NX.tabs.splice(i, 1);
  dropTerm(terms, name);
  dropTerm(shells, name);
  if (NX.place === "box" && NX.box === name) {
    const next = NX.tabs[Math.min(i, NX.tabs.length - 1)];
    if (next) go("box", next); else go("inbox");
  } else {
    renderTabs(); renderRail(); saveView();
  }
}
new ResizeObserver(() => {
  const s = termOnScreen();
  if (s) fitTerm(s);
}).observe(termsEl);
document.addEventListener("copy", e => {
  if (!nxClipboard || !e.target.closest?.(".thost")) return;
  e.clipboardData.setData("text/plain", nxClipboard);
  e.preventDefault();
  nxClipboard = "";
});
