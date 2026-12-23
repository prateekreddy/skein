// ---------- the agent's own sign-in, in a terminal (SKEIN-1725) ----------
//
// One terminal for every place that asks for a login: the first run's sign-in step and the Inbox's
// login items. It runs over `GET /api/login/<runtime>/terminal`, a WebSocket the server bridges to
// a terminal running the runtime's interactive login in the sandbox. The socket closing is the end
// of the flow, success or not, whether the login exited or the person closed it, so both leave
// through one door: the surface goes and the caller is told what the server last said
// (`loginOutcome`, cockpit/src/login.mjs), to read health again and say what became of it.
const LG = { open: null };   // { ws, term, runtime, said, done } while the terminal is open
const lgShell = document.getElementById("loginterm");
const lgHost = document.getElementById("loginterm-host");

function openLogin(runtime, done) {
  if (LG.open) return;   // one login at a time; a second press while one is open does nothing
  lgShell.hidden = false;
  lgHost.innerHTML = "";
  const term = new Terminal({ fontFamily: "ui-monospace,'JetBrains Mono','SF Mono',Menlo,monospace", fontSize: 13,
    cursorBlink: false, customGlyphs: true, scrollback: 8000,
    theme: { background: "#06080a", foreground: "#e6edf3", cursor: "#7c7cf0" } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(lgHost);
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(keyed(`${proto}://${location.host}/api/login/${encodeURIComponent(runtime)}/terminal`));
  ws.binaryType = "arraybuffer";
  const st = LG.open = { ws, term, runtime, said: "", done };
  const size = () => { if (ws.readyState === 1) ws.send(JSON.stringify({ resize: { cols: term.cols, rows: term.rows } })); };
  ws.onopen = () => requestAnimationFrame(() => { fit.fit(); size(); term.focus(); });
  ws.onmessage = e => {
    // The terminal's bytes come as binary frames; a text frame is the server's own voice.
    if (typeof e.data === "string") {
      const said = loginOutcome(e.data);
      if (said) st.said = said;
      term.write(e.data);
    } else term.write(new Uint8Array(e.data));
  };
  ws.onclose = () => {
    if (LG.open !== st) return;
    LG.open = null;
    try { term.dispose(); } catch { /* already gone */ }
    lgShell.hidden = true;
    lgHost.innerHTML = "";
    if (st.done) st.done(st.said);
  };
  term.onData(d => { if (ws.readyState === 1) ws.send(new TextEncoder().encode(d)); });
  term.onResize(size);
}
// Close: closing the socket is how the flow ends, and the cleanup is `onclose`'s. Called here too,
// because a socket that never opened may never say it closed.
function closeLogin() {
  const st = LG.open;
  if (st) { try { st.ws.close(); } catch { /* closing anyway */ } st.ws.onclose && st.ws.onclose(); }
}
document.getElementById("loginterm-close").addEventListener("click", closeLogin);
