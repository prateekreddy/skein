// ---------- a box: its header line, its tabs, and its terminals (SKEIN-1593) ----------
//
// Screen 2: one header line, then the tabs Agent, Shell, Files, Transcript and Rules, and the box's
// settings beside them when opened (screen 12). Which tab is which, and what the header says of a
// state, is cockpit/src/boxview.mjs; this draws and acts.
//
// A terminal is one socket (`/api/boxes/<name>/terminal?agent=<runtime>`, or `?shell=1` for the
// box's shell): binary PTY frames one way and keystrokes the other, a
// `{"resize":{"cols","rows"}}` frame the server's terminal route parses, OSC 52 for copy, and
// Shift+Enter sent to an agent as Ctrl+J (SKEIN-1243).
//
// A closed terminal recovers by itself (SKEIN-1730): what each close means and what the pane says
// meanwhile is cockpit/src/reconnect.mjs; the timers and the sockets are here. A dropped connection
// is tried again at 3s, 10s, 30s, 60s and 120s under a card that says so, then offers Try again; a
// refusal for the terminal cap or a missing box is tried again when the fleet says the slot or the
// box is there; skein's own failure is tried on the same backoff, said in the header; a finished
// command is left alone, its last words uncovered, until the person opens the box again: its tab or
// its row clicked, or Enter in the ended terminal, makes a fresh terminal, which starts a box that
// is not running (`showBox`'s `asked`, SKEIN-2084).
//
// The header carries Restart (SKEIN-1720: skein picks the agent alone or the whole box, and asks in
// the page when a restart costs something) and Attach (box-attach.js, SKEIN-1721).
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
    redraw(head, `<span class="dot ${tabDotOf(null)}"></span><span class="bname">${esc(name || "")}</span>`
      + `<span class="bstate">${nxLostAt ? nxStarting ? "skein is starting" : "skein is not answering" : NX.boxesAt ? "not in the fleet" : ""}</span>` + termLine());
    renderBoxTabs();
    return;
  }
  const st = boxHeadState(b, Date.now(), { groupOf, labelOf, railDot, asked: inboxAsking(NX.queue).includes(b.name),
    held: limHeldSays(b.held_mail, Date.now() / 1000) });
  const rs = boxRestartPlan(b, groupOf, loginRestartAlso(b.name, NX.health));
  const mine = boxRestarts.get(name) || null;
  // The header is drawn afresh on every change the fleet reports, so the focus inside it (the
  // confirmation's Cancel, most of all) is put back where it was.
  const focused = head.contains(document.activeElement) ? document.activeElement.id : "";
  redraw(head, `<span class="dot ${st.dot}"></span><span class="bname">${esc(b.name)}</span>`
    + (b.repo ? `<span class="dim">${esc(b.repo)}</span>` : "")
    + (b.branch ? `<span class="mono" style="color:var(--text-2)">${esc(b.branch)}</span>` : "")
    + `<span class="bstate${st.tone ? ` ${st.tone}` : ""}" id="boxstate">${esc(st.word)}</span>`
    + `<span class="grow"></span>`
    + `<button type="button" class="btn" id="boxattachbtn" title="Attach files to this box's agent (shift-click for a folder). Pasting or dropping a file does the same.">Attach</button>`
    + `<button type="button" class="btn" id="boxrestartbtn" title="${esc(rs.can ? rs.title : rs.why)}"`
    + `${rs.can && !(mine && (mine.busy || mine.asking)) ? "" : " disabled"}>${mine && mine.busy ? "Restarting…" : "Restart"}</button>`
    + `<button type="button" class="btn${boxSetOpen ? " on" : ""}" id="boxsetbtn" aria-pressed="${boxSetOpen}" title="This box's settings">Settings</button>`
    + (st.detail ? `<div class="bdetail${st.tone === "attn" ? " bad" : ""}" id="boxdetail">${esc(st.detail)}</div>` : "")
    // Where a start is, or where a failed one stopped and what that leaves to do.
    + (st.step ? `<div class="bdetail" id="boxstep">${esc(st.step)}</div>` : "")
    + (st.todo ? `<div class="bdetail" id="boxtodo">${esc(st.todo)}</div>` : "")
    // Why Restart is held back, in words beside it rather than only in its tooltip (SKEIN-2011).
    + (!rs.can && rs.why ? `<div class="bdetail" id="boxrestartwhy">${esc(rs.why)}</div>` : "")
    + restartLine(mine)
    + termLine());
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
  else if (e.target.closest("#boxrestartno")) cancelBoxRestart(NX.box);
  else if (e.target.closest("#boxtermretry")) { const s = termOnScreen(); if (s) reconnectTerm(s.name, s.kind); }
  else if (e.target.closest("#boxrestartyes") && boxRestarts.get(NX.box)?.asking) restartBoxNow(NX.box, boxRestarts.get(NX.box).plan);
});
document.getElementById("boxhead").addEventListener("keydown", e => {
  if (e.key === "Escape" && boxRestarts.get(NX.box)?.asking) { e.preventDefault(); cancelBoxRestart(NX.box); }
});

// ---------- Restart (SKEIN-1720) ----------
//
// Which restart, and whether to ask, is cockpit/src/boxview.mjs's `boxRestartPlan`, with what a box
// at the sign-in screen adds to it (`loginRestartAlso`, cockpit/src/login.mjs); this asks and
// sends. One restart at a time per box: the button is disabled while one is asked or in flight,
// and what was agreed to is the plan the question showed, even if the box moved on meanwhile.
// Each box's own, box name -> { plan, asking, busy, said, tone }: two boxes can be restarting at
// once, and each keeps its question, its hold on its terminals and its answer (SKEIN-2059).
const boxRestarts = new Map();
function pressBoxRestart(name) {
  const plan = boxRestartPlan(boxNamed(name), groupOf, loginRestartAlso(name, NX.health));
  const mine = boxRestarts.get(name);
  if (!plan || !plan.can || (mine && (mine.busy || mine.asking))) return;
  if (!plan.ask) { restartBoxNow(name, plan); return; }
  askBoxRestart(name, plan);
}
function askBoxRestart(name, plan) {
  boxRestarts.set(name, { plan, asking: true, busy: false, said: "", tone: "" });
  renderBoxHead();
  // Cancel has the focus, so a stray Enter costs nothing. Only on this box's own page: the server
  // can be what makes it ask, after the person has gone to another.
  if (NX.place === "box" && NX.box === name) document.getElementById("boxrestartno")?.focus();
}
// Ask about the whole box when `answer`, from `restart-agent`, says it is out of date, or that its
// last start did not finish. Whether it did.
function askIfOlder(name, answer) {
  const plan = boxRestartOlder(boxNamed(name), answer, groupOf, loginRestartAlso(name, NX.health));
  if (!plan) return false;
  askBoxRestart(name, plan);
  loadBoxes();
  return true;
}
function cancelBoxRestart(name) {
  boxRestarts.delete(name);
  renderBoxHead();
  const s = termOnScreen();
  if (s) s.term.focus();
}
// Whether a box's terminals are held closed: during a whole-box restart, whose stop ends their tmux
// server. One left open would reconnect into the middle of the start and wait there for the restart
// to finish (`fleet::hold_start`), under a card about a lost connection.
const restartHolds = name => { const r = boxRestarts.get(name); return !!r && r.busy && !!r.plan?.whole; };
async function restartBoxNow(name, plan) {
  boxRestarts.set(name, { plan, asking: false, busy: true, said: plan.doing, tone: "" });
  if (plan.whole) { dropTerm(terms, name); dropTerm(shells, name); }
  if (NX.place === "box" && NX.box === name) showBox(name); else renderBoxHead();
  const d = await askEither(`/api/boxes/${encodeURIComponent(name)}/${plan.path}`, { method: "POST", json: plan.body });
  if (askIfOlder(name, d)) return;
  if (d.ok && plan.whole) wiredBoxRestarted(name);
  boxRestarts.set(name, { plan: null, asking: false, busy: false,
    said: d.ok ? plan.done : `${plan.failed}: ${d.error}`, tone: d.ok ? "ok" : "bad" });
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
  redraw(el, BOX_PANES.map(p => {
    const n = p.key === "rules" ? rulesCount(rulesRead.get(name)) : "";
    return `<button type="button" class="btab${p.key === on ? " on" : ""}" role="tab" aria-selected="${p.key === on}" data-pane="${p.key}">`
      + `${esc(p.label)}${n ? `<span class="btn-n">${esc(n)}</span>` : ""}</button>`;
  }).join(""));
}
document.getElementById("boxtabs").addEventListener("click", e => {
  const t = e.target.closest("[data-pane]");
  if (!t || !NX.box) return;
  setPane(NX.box, t.dataset.pane);
  boxMovedTo = "";
  showBox(NX.box, true);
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
  // Drawn by `drawTermState` once the socket closes. Only its Try again button acts: a card that
  // says it reconnects by itself is not also asking to be pressed.
  disco.addEventListener("click", e => { if (e.target.closest(".disco-go")) reconnectTerm(name, kind); });
  host.append(disco);
  // cursorBlink off: a blinking cursor reads as typing lag.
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
    ? new WebSocket(keyed(`${proto}://${location.host}/api/boxes/${encodeURIComponent(name)}/terminal?shell=1`))
    : new WebSocket(keyed(`${proto}://${location.host}/api/boxes/${encodeURIComponent(name)}/terminal?agent=${encodeURIComponent(runtime)}`));
  ws.binaryType = "arraybuffer";
  const s = { name, kind, term, fit, ws, host, disco, dead: false, ended: false, live: false,
    after: "", next: null, retryAt: 0, madeAt: Date.now(), rowAt: b?.state || "", asked: false, saidFailed: false, carried: false };
  (kind === "shell" ? shells : terms).set(name, s);
  ws.onopen = () => {
    if (NX.place === "box" && NX.box === name && paneOf(name) === kind) fitTerm(s);
    // An attachment that waited for this terminal (box-attach.js) is handed over now.
    flushAttach(attachSid(name, kind));
  };
  ws.onmessage = e => {
    // PTY bytes arrive binary and a refusal's sentence as text, so the first binary frame is the
    // terminal live again: the end of any run of tries, counted when it closes (below).
    // Under what the closed one showed, it says it is connected again only then, and not over words
    // of skein's own, which say what this opening met.
    if (typeof e.data === "string") s.carried = false;
    else {
      if (s.carried) { s.carried = false; term.write("\x1b[2m── reconnected ──\x1b[0m\r\n"); }
      s.live = true;
    }
    term.write(typeof e.data === "string" ? e.data : new Uint8Array(e.data));
  };
  // A close skein wrote (4001, or 4003 for a page on an origin it refuses) is not covered: what the
  // terminal last said is the explanation. Any other close is the connection gone, and the card says
  // it is being reconnected.
  ws.onclose = e => {
    // A terminal the page let go of on purpose (a tab closed, a whole-box restart) is not recovered.
    if ((kind === "shell" ? shells : terms).get(name) !== s) return;
    s.dead = true;
    s.after = termAfterClose(e.code, e.reason);
    s.ended = s.after !== "drop";
    host.classList.add("dead");
    host.classList.toggle("ended", s.ended);
    const key = termKey(name, kind);
    // Except an attach to a session that could not be restored (SKEIN-1821): it prints its own
    // failure as PTY bytes before it exits, and counting that as live would restart the backoff on
    // every try, so it would try every 3s for ever and never offer the button.
    if (s.live && s.after !== "not-restored") termTries.delete(key);
    const tries = termTries.get(key) || 0;
    s.next = termNext(s.after, tries);
    if (s.next.retryIn) {
      termTries.set(key, tries + 1);
      s.retryAt = Date.now() + s.next.retryIn;
      clearTimeout(termTimers.get(key));
      termTimers.set(key, setTimeout(() => { termTimers.delete(key); tryTermAgain(s); }, s.next.retryIn));
    }
    if (s.after === "child-ended") term.write(`\r\n\x1b[2m── ${termEndedLine(kind)} ──\x1b[0m\r\n`);
    if (s.after === "wait-box" && boxNamed(name)?.state === "failed") {
      s.saidFailed = true;
      if (s.asked) createAgain(s); else term.write(`\r\n\x1b[2m── ${termFailedLine(kind)} ──\x1b[0m\r\n`);
    }
    drawTermState(s);
    // What it waits for can have come between the server's refusal and this close, and is not said
    // again: a slot freed since the socket was made, or the box's row changed since.
    if (s.after === "wait-pty" && ptyFreedAt >= s.madeAt) termWaiting(s, "wait-pty");
    if (s.after === "wait-box" && (boxNamed(name)?.state || "") !== s.rowAt) termWaiting(s, "wait-box");
  };
  term.attachCustomKeyEventHandler(e => {
    // Enter in an ended terminal opens the box again. A key held down from before it ended does not.
    if (s.ended && e.key === "Enter" && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey && !e.isComposing) {
      if (e.type === "keydown") { e.preventDefault(); if (!e.repeat) showBox(name, true); }
      return false;
    }
    // The tab keys belong to the page even inside a terminal; the page's capture listener acts on
    // them, and xterm must not also send them.
    if (tabShortcutFor(e)) return false;
    if (["palette", "new-box"].includes(shortcutFor(e, { inTerm: true, boxOpen: true }))) return false;
    // Shift+Enter is a new line in an agent's prompt; a shell is sent it as Enter, as xterm would.
    if (kind !== "agent" || e.key !== "Enter" || !e.shiftKey || e.ctrlKey || e.altKey || e.metaKey || e.isComposing) return true;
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
  const key = termKey(name, s.kind);
  clearTimeout(termTimers.get(key)); termTimers.delete(key);
  map.delete(name);
  try { s.ws.close(); } catch { /* already closed */ }
  s.term.dispose(); s.host.remove();
}
// A person reconnecting (Try again, an attachment for a dead terminal): a fresh run of tries, since
// pressing it is somebody saying the cause is fixed.
function reconnectTerm(name, kind) {
  termTries.delete(termKey(name, kind));
  dropTerm(kind === "shell" ? shells : terms, name);
  showBox(name);
}

// The person opened a box whose first start failed: there is no box to attach to, so its create is
// sent again (`fleet::admit_again`), on the branch and with the task it was given. The pane then
// waits for the box as any other does, and its header says which step the start is on.
const createsAgain = new Set();   // names with that request in flight
async function createAgain(s) {
  if (createsAgain.has(s.name)) return;
  createsAgain.add(s.name);
  const say = text => s.term.write(`\r\n\x1b[2m── ${text.replace(/\r?\n/g, "\r\n")} ──\x1b[0m\r\n`);
  say("Starting it again.");
  try {
    await ask(`/api/boxes/${encodeURIComponent(s.name)}/create`, { method: "POST", json: { again: true } });
  } catch (e) {
    say(`It was not started again: ${e.message}`);
  } finally {
    createsAgain.delete(s.name);
  }
  await loadBoxes();
}
// ---------- recovery (SKEIN-1730) ----------
//
// Per terminal (`<kind>:<box>`), so the count outlives the session object each try replaces.
const termKey = (name, kind) => `${kind}:${name}`;
const termTries = new Map();     // automatic tries since the terminal was last live
const termTimers = new Map();    // the pending timed try
const termTriedAt = new Map();   // when the last automatic try went, for the floor
// An automatic try: a fresh socket in place of the closed one, keeping what the old one showed so
// the refusal that explains the gap stays above. It does not bring the box to the front; it is
// shown only if it already was.
function tryTermAgain(s) {
  const map = s.kind === "shell" ? shells : terms;
  if (map.get(s.name) !== s || !s.dead || restartHolds(s.name)) return;
  termTriedAt.set(termKey(s.name, s.kind), Date.now());
  const carried = termText(s);
  dropTerm(map, s.name);
  const t = createTerm(s.name, s.kind);
  if (carried) { t.term.write(carried + "\r\n"); t.carried = true; }
  if (NX.place === "box" && NX.box === s.name) showBox(s.name);
}
function termText(s) {
  try {
    const buf = s.term.buffer.active, lines = [];
    for (let i = 0; i < buf.length; i++) lines.push(buf.getLine(i)?.translateToString(true) ?? "");
    while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
    return lines.slice(-2000).join("\r\n");
  } catch { return ""; }
}
// The fleet said what a refused terminal waits for: a slot came free (`pty-freed` on the events
// stream), or the box list was read again (`wait-box`, tried only for a box now on it). Or skein
// answers again (`skein`): a terminal with a timed try to come goes now.
function termsWaiting(what) {
  for (const s of [...terms.values(), ...shells.values()]) termWaiting(s, what);
}
function termWaiting(s, what) {
  if (!s.dead || (what === "skein" ? !s.next?.retryIn : s.next?.waitFor !== what)) return;
  if (what === "wait-box") {
    // Not while the box is still starting, and once for each failure, to say its reason.
    const row = boxNamed(s.name);
    if (row?.state === "starting") s.saidFailed = false;
    if (!row || row.state === "starting" || (row.state === "failed" && s.saidFailed)) return;
  }
  const key = termKey(s.name, s.kind);
  const wait = termTryIn(termTriedAt.get(key), Date.now());
  if (!wait) { tryTermAgain(s); return; }
  if (what === "skein") s.retryAt = Date.now() + wait;
  clearTimeout(termTimers.get(key));
  termTimers.set(key, setTimeout(() => { termTimers.delete(key); termWaiting(s, what); }, wait));
}
// A slot came free, or may have while this page could not hear it.
let ptyFreedAt = 0;
function ptyFreed() {
  ptyFreedAt = Date.now();
  termsWaiting("wait-pty");
}
// What a closed terminal says: on its card for a drop, in the box's header for the rest.
function termSaid(s) {
  if (!s || !s.dead || !s.next) return null;
  return termSays(s.after, s.next, termTries.get(termKey(s.name, s.kind)) || 0, s.retryAt, Date.now(), location);
}
function drawTermState(s) {
  const said = termSaid(s);
  s.disco.innerHTML = said && s.after === "drop"
    ? `<div class="disco-card"><div class="t">${esc(said.title)}</div><div class="b">${esc(said.body)}</div>`
      + (said.offer ? `<button type="button" class="btn disco-go">Try again</button>` : "") + `</div>`
    : "";
  if (s === termOnScreen()) renderBoxHead();
}
function termLine() {
  const s = termOnScreen();
  const said = s && s.after !== "drop" ? termSaid(s) : null;
  if (!said) return "";
  return `<div class="bdetail${said.offer ? " bad" : ""}" id="boxtermsaid" aria-live="polite"><b>${esc(said.title)}</b> `
    + `<span id="boxtermwhen">${esc(said.body)}</span>`
    + (said.offer ? ` <button type="button" class="btn" id="boxtermretry">Try again</button>` : "") + `</div>`;
}
// The countdowns, a second at a time, in place: the card's line and the header's.
setInterval(() => {
  for (const s of [...terms.values(), ...shells.values()]) {
    if (!s.dead || !s.next?.retryIn) continue;
    const said = termSaid(s);
    if (!said) continue;
    const el = s.after === "drop" ? s.disco.querySelector(".b") : s === termOnScreen() ? document.getElementById("boxtermwhen") : null;
    if (el) el.textContent = said.body;
  }
}, 1000);
// How long an agent has been starting, or a box has not reported, is counted from the clock and no
// event moves it, so what says it is drawn again while one is.
setInterval(() => {
  if (document.hidden) return;
  const counts = b => b && ["agent-starting", "not-reporting"].includes(b.state);
  if (NX.place === "box" && counts(boxNamed(NX.box))) renderBoxHead();
  if (NX.boxes.some(counts)) renderRail();
}, 1000);
// The terminal on screen, if the open tab is one.
function termOnScreen() {
  if (NX.place !== "box" || !NX.box) return null;
  const pane = paneOf(NX.box);
  return pane === "agent" ? terms.get(NX.box) : pane === "shell" ? shells.get(NX.box) : null;
}
// The box the page went to by itself, because the one on screen was deleted. Its terminal is not
// given the focus until the person goes to it, or the keys they type next would reach its agent.
let boxMovedTo = "";
// Show a box with its open tab. A terminal is made the first time its tab is shown and kept, so
// switching tabs never drops a session; the other tabs ask the box again each time they are shown.
//
// `asked` is a person opening the box: an ended terminal is then replaced by a fresh one, and the
// server starts a box that is not running as that one opens. Without it an ended terminal stays as
// it is, so a box that was stopped is not started by the page drawing it.
function showBox(name, asked = false) {
  renderBoxHead();
  renderAttachSaid();
  const pane = paneOf(name);
  const isTerm = pane === "agent" || pane === "shell";
  termsEl.classList.toggle("on", isTerm);
  for (const el of document.querySelectorAll("#place-box .bpane")) el.classList.toggle("on", el.id === `bp-${pane}`);
  let s = null;
  if (isTerm && !restartHolds(name)) {
    const map = pane === "shell" ? shells : terms;
    if (asked && map.get(name)?.ended) { termTries.delete(termKey(name, pane)); dropTerm(map, name); }
    s = map.get(name) || createTerm(name, pane);
    if (asked) s.asked = true;
  }
  for (const t of [...terms.values(), ...shells.values()]) t.host.classList.toggle("on", t === s);
  if (s) requestAnimationFrame(() => { fitTerm(s); if (boxMovedTo !== name) s.term.focus(); });
  else if (pane === "files") showFiles(name);
  else if (pane === "transcript") showTranscript(name);
  else if (pane === "rules") showRules(name);
  if (!rulesRead.has(name)) loadRules(name);
  if (boxSetOpen) loadBoxSettings(name);
}
// The name the frame calls: going to a box shows it.
const showTerm = showBox;
// A person opening a box: a tab for it if it has none, then go to it.
function openBox(name) {
  if (!NX.tabs.includes(name)) NX.tabs.push(name);
  go("box", name, true);
}
// Close a box's tab. `gone` when the box is, rather than the person closing its tab.
function closeBox(name, gone = false) {
  const i = NX.tabs.indexOf(name);
  if (i < 0) return;
  NX.tabs.splice(i, 1);
  dropTerm(terms, name);
  dropTerm(shells, name);
  for (const kind of ["agent", "shell"]) termTries.delete(termKey(name, kind));
  // Its question or its last answer goes with its tab; one under way still holds its terminals.
  if (!boxRestarts.get(name)?.busy) boxRestarts.delete(name);
  if (NX.place === "box" && NX.box === name) {
    const next = NX.tabs[Math.min(i, NX.tabs.length - 1)];
    if (next) go("box", next); else go("inbox");
    // Read once the box is shown, on the next frame; with no box left, the Inbox's item was not
    // chosen either.
    if (gone && next) boxMovedTo = next;
    else if (gone) { IB.moved = true; renderInbox(); }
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
