// ---------- a box: its header line and its terminal ----------
//
// The terminal is the current cockpit's (`createSession`, src/web/app/board.js), moved rather than
// redesigned: the same socket (`/api/boxes/<name>/terminal?agent=<runtime>`), the same binary PTY
// frames one way and keystrokes the other, the same `{"resize":{"cols","rows"}}` frame the server's
// terminal route parses, the same OSC 52 copy, and the same Shift+Enter that sends Ctrl+J to an
// agent (SKEIN-1243). What is not carried yet is the old page's recovery machinery around it
// (automatic retries, the waiting-for-a-slot strip); a dropped terminal says so and a click
// reconnects it.
const NX_CLOSE_NOTHING_TO_RECONNECT = 4001;   // the server's close code for a session that ended
const terms = new Map();                       // box name -> its terminal session
const termsEl = document.getElementById("terms");
let nxClipboard = "";

function renderBoxHead() {
  const head = document.getElementById("boxhead");
  const name = NX.box;
  const b = boxNamed(name);
  if (!b) {
    head.innerHTML = `<span class="dot stop"></span><span class="bname">${esc(name || "")}</span>`
      + `<span class="bstate">${NX.boxesAt ? "not in the fleet" : ""}</span>`;
    return;
  }
  const dot = railDot(b.state, groupOf);
  head.innerHTML = `<span class="dot ${dot}"></span><span class="bname">${esc(b.name)}</span>`
    + (b.repo ? `<span class="dim">${esc(b.repo)}</span>` : "")
    + (b.branch ? `<span class="mono" style="color:var(--text-2)">${esc(b.branch)}</span>` : "")
    + `<span class="bstate${dot === "wait" || dot === "attn" ? " wait" : ""}">${esc(labelOf(b.state))}</span>`;
}

function createTerm(name) {
  const b = boxNamed(name);
  const runtime = (b && b.agent) || "claude";
  const host = document.createElement("div");
  host.className = "thost";
  host.dataset.box = name;
  termsEl.append(host);
  const disco = document.createElement("div");
  disco.className = "disco";
  disco.innerHTML = `<div class="disco-card"><div class="t">session not connected</div><div class="b">click to reconnect</div></div>`;
  disco.addEventListener("click", () => reconnectTerm(name));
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
  const ws = new WebSocket(`${proto}://${location.host}/api/boxes/${encodeURIComponent(name)}/terminal?agent=${encodeURIComponent(runtime)}`);
  ws.binaryType = "arraybuffer";
  const s = { name, term, fit, ws, host, dead: false, ended: false };
  terms.set(name, s);
  ws.onopen = () => { if (NX.place === "box" && NX.box === name) fitTerm(s); };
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
    if (shortcutFor(e, { inTerm: true, boxOpen: true }) === "palette") return false;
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
function reconnectTerm(name) {
  const s = terms.get(name);
  if (s) { try { s.ws.close(); } catch { /* already closed */ } s.term.dispose(); s.host.remove(); terms.delete(name); }
  showTerm(name);
}
function showTerm(name) {
  renderBoxHead();
  const s = terms.get(name) || createTerm(name);
  for (const t of terms.values()) t.host.classList.toggle("on", t === s);
  requestAnimationFrame(() => { fitTerm(s); s.term.focus(); });
}
// Open a box: a tab for it if it has none, then go to it.
function openBox(name) {
  if (!NX.tabs.includes(name)) NX.tabs.push(name);
  go("box", name);
}
function closeBox(name) {
  const i = NX.tabs.indexOf(name);
  if (i < 0) return;
  NX.tabs.splice(i, 1);
  const s = terms.get(name);
  if (s) { try { s.ws.close(); } catch { /* already closed */ } s.term.dispose(); s.host.remove(); terms.delete(name); }
  if (NX.place === "box" && NX.box === name) {
    const next = NX.tabs[Math.min(i, NX.tabs.length - 1)];
    if (next) go("box", next); else go("inbox");
  } else {
    renderTabs(); renderRail(); saveView();
  }
}
new ResizeObserver(() => {
  const s = NX.place === "box" ? terms.get(NX.box) : null;
  if (s) fitTerm(s);
}).observe(termsEl);
document.addEventListener("copy", e => {
  if (!nxClipboard || !e.target.closest?.(".thost")) return;
  e.clipboardData.setData("text/plain", nxClipboard);
  e.preventDefault();
  nxClipboard = "";
});
