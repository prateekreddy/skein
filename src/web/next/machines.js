// ---------- Settings → Other machines (SKEIN-2087) ----------
//
// The switch "Let my other machines reach this skein" (`/api/machine/let-in`), the line another
// machine pastes while it is on (`POST /api/machine/pair/offer`), and the field for another
// machine's line (`POST /api/machine/pair/join`). Turning the switch on makes a line at once. The
// code in a line is shown once, on this page.
//
// Then the machines this one is paired with. Each line carries its status with its age
// (SKEIN-1741), asked again when the server names the route, which way jobs can go between the two
// and what to do for the way that does not work, and Forget (SKEIN-1767), which asks in the page
// itself, saying what it costs, before `DELETE /api/machine/peers/:fleet_id` removes it here and
// tells the other machine when it can (SKEIN-1777). A machine that forgot this one is said in place
// of its row, with Dismiss.
//
// Last, Takes jobs from other machines (SKEIN-1739), one of `FLEETSET_ROWS`, drawn and saved by
// fleetset.js's functions. What everything here says is cockpit/src/letin.mjs and fleetset.mjs.
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js).
const OM = {
  asked: false, name: "",
  letin: null,       // letInOf /api/machine/let-in
  turning: false, turnFailed: "", stops: [],
  peers: [],         // GET /api/machine/peers, its `peers`
  peersUnread: null, // and its `peers_unread`, while it cannot read them
  forgottenBy: [],   // and its `forgotten_by`
  freshFor: 30, protocol: null,
  peersRead: false,  // whether they were ever read: the first reading makes no machine new
  // `offered` is the line made here; `said` is the join's, `offerSaid` the line's.
  pair: { offered: null, offerSaid: "", offerTone: "", said: "", tone: "", busy: false, ssh: false },
  forget: { id: "", busy: false, said: "", tone: "", tunnel: null }, // Forget on a paired machine's line; `tunnel` is fleetForgetTunnel's
};
let omTicket = 0;
const omEl = document.getElementById("othermachines");

function fsTakePeers(answer) {
  const v = fleetPeersOf(answer);
  // The line was used: another machine paired with it.
  const came = OM.pair.offered && answer && OM.peersRead ? newPeer(OM.peers, v.peers) : null;
  if (came) { OM.pair.offered = null; OM.pair.offerSaid = `Paired with ${came.name || "the other machine"}.`; OM.pair.offerTone = "ok"; }
  if (answer) OM.peersRead = true;
  OM.peers = v.peers; OM.peersUnread = v.unread; OM.forgottenBy = v.forgottenBy; OM.freshFor = v.freshFor; OM.protocol = v.protocol;
}

// The peers' statuses, asked again when the event stream names `/api/machine/peers` (SKEIN-1938):
// the server does at each look at the paired machines, which is what moves a row's "seen 12 s ago",
// when a machine asks this one, and when a pairing is made or forgotten from either side; nothing
// asks on a timer. Only while this page is on screen, and only their block redrawn, so a field
// being typed in elsewhere on the page keeps its focus and its text.
async function fsPeersAgain() {
  if (!omEl || omEl.hidden || !OM.asked || OM.forget.busy) return;
  const v = await readJson("/api/machine/peers").catch(() => null);
  if (!v || omEl.hidden) return;
  const had = OM.pair.offered;
  fsTakePeers(v);
  if (had !== OM.pair.offered) { drawMachines(); fsLoadTunnels(); return; }
  const el = document.getElementById("fspeers");
  if (el) redraw(el, fsPeersInner());
}

const fsDay = s => new Date(s * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" });
const fsTime = s => new Date(s * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

// One paired machine's line, with Forget; asked, the line says what forgetting costs and what the
// other machine keeps, and only the button under that acts. No confirm(): the question is the page's.
function fsPeerHtml(p) {
  const id = String(p.fleet_id || "");
  const F = OM.forget;
  const heard = fleetPeerHeard(p, fsTime, OM.freshFor, OM.protocol);
  const ways = peerWays(p, OM.letin, OM.freshFor, !!(FS.settings && FS.settings.takes_jobs));
  let html = `<div class="ompeer" data-peer="${esc(id)}"><span class="mono">${esc(fleetPeerLine(p, fsDay))}</span> `
    + (F.id === id ? "" : `<button type="button" class="btn" data-fsforget="${esc(id)}">Forget</button>`)
    + `<div class="bshint${heard.fresh ? "" : " dim"}" data-peerheard="${esc(id)}">${esc(heard.line)}</div>`
    + (ways.line ? `<div class="bshint" data-peerways="${esc(id)}">${esc(ways.line)}${ways.fix ? ` <span class="dim">${esc(ways.fix)}</span>` : ""}</div>` : "")
    + (heard.why ? `<div class="bshint dim" data-peerwhy="${esc(id)}">${esc(heard.why)}</div>` : "");
  if (F.id === id) {
    const l = fleetForgetLines(p);
    html += `<div class="bshint" data-fsforgetask="${esc(id)}"><strong>${esc(l.ask)}</strong> ${esc(l.cost)}</div>`
      + `<div class="bshint dim">${esc(l.other)}</div>`
      + `<div class="bsv"><button type="button" class="btn" data-fsforgetgo="${esc(id)}"${F.busy ? " disabled" : ""}>${esc(F.busy ? "Forgetting…" : l.go)}</button> `
      + `<button type="button" class="btn" data-fsforgetkeep="${esc(id)}"${F.busy ? " disabled" : ""}>Keep it</button></div>`;
  }
  return html + `</div>`;
}

async function fsForget(id) {
  const F = OM.forget;
  if (F.busy) return;
  const peer = OM.peers.find(p => p.fleet_id === id) || {};
  F.busy = true; F.said = ""; F.tone = ""; F.tunnel = null;
  drawMachines();
  try {
    const r = await fetch(`/api/machine/peers/${encodeURIComponent(id)}`, { method: "DELETE" }).catch(unanswered);
    const text = await r.text().catch(() => "");
    if (!r.ok) { F.said = fleetForgetRefused(r.status, text || r.statusText); F.tone = "bad"; }
    else {
      let answer = {};
      try { answer = JSON.parse(text); } catch { /* said as a forget without its told */ }
      if (answer.dismissed) F.said = "";
      else { F.said = fleetForgetDone(peer, answer); F.tone = (answer.told && answer.told.told === "unreachable") || fleetForgetKept(answer).length ? "bad" : "ok"; F.tunnel = fleetForgetTunnel(answer); fsForgetWatch(); }
      F.id = "";
    }
  } catch (e) {
    F.said = `Not forgotten: ${e.message}`; F.tone = "bad";
  }
  const v = await readJson("/api/machine/peers").catch(() => null);
  if (v) fsTakePeers(v);
  F.busy = false;
  drawMachines();
}

// The paired machines' lines, and under them each machine that forgot this one, with Dismiss.
function fsPeersInner() {
  const notes = OM.forgottenBy.map(n => `<div data-forgottenby="${esc(String(n.fleet_id || ""))}">`
    + `<span>${esc(fleetForgottenByLine(n, fsDay, fsTime))}</span> `
    + `<button type="button" class="btn" data-fsdismiss="${esc(String(n.fleet_id || ""))}">Dismiss</button></div>`).join("");
  if (OM.peersUnread) return `<div class="bssaid bad" id="fspeersunread">${esc(cannotRead(OM.peersUnread))}</div>` + notes;
  if (!OM.peers.length) return notes || `<span class="dim">None yet.</span>`;
  return OM.peers.map(fsPeerHtml).join("") + notes;
}

// The switch, what it says, and the command for the computer around the fleet where skein cannot
// open the port itself.
function omSwitchHtml() {
  const l = OM.letin || letInOf(null);
  const s = letInSaid(l);
  const undo = letInUndo(l);
  let html = `<div class="bsrow" data-row="letin"><div class="bsk"><span class="bsl">Let my other machines reach this skein</span>`
    + `<span class="bswhen">Applies at once, and a restart keeps it.</span></div>`
    + `<div class="bsv"><button type="button" class="sw${l.on ? " on" : ""}" role="switch" aria-checked="${l.on}" id="omswitch" aria-label="Let my other machines reach this skein"${OM.turning || !l.known ? " disabled" : ""}><span></span></button></div>`
    + `<div class="bssaid${s.tone ? ` ${s.tone}` : ""}" id="omsaid" aria-live="polite">${esc(OM.turning ? "Asking…" : s.said)}</div>`;
  if (OM.turnFailed) html += `<div class="bssaid bad" id="omturnfailed">${esc(OM.turnFailed)}</div>`;
  if (l.on && l.command && !l.problem) {
    html += omCopyHtml("command", l.command) + `<div class="bshint dim">${esc(undo ? undo.after : "")}</div>`;
  }
  if (!l.on && OM.stops.length) {
    html += `<div class="bshint" id="omstops">${OM.stops.map(x => `<div>${esc(x)}</div>`).join("")}</div>`;
    if (undo) html += `<div class="bshint">${esc(undo.said)}</div>` + omCopyHtml("undo", undo.command);
  }
  return html + `</div>`;
}
function omCopyHtml(key, text) {
  return `<div class="omcopy"><code class="mono" data-omtext="${key}">${esc(text)}</code>`
    + `<button type="button" class="btn" data-omcopy="${key}">Copy</button></div>`;
}

// The line another machine pastes, while the port is open: the address in it is the person's to
// pick when this computer has several, and to type where skein cannot see the computer it is on.
function omLineHtml() {
  const l = OM.letin;
  if (!l || !l.open) return "";
  const P = OM.pair;
  const made = letInLine(P.offered, Date.now() / 1000, fsTime);
  const at = (made && made.address) || l.address;
  let html = `<div class="bsrow" data-row="line"><div class="bsk"><span class="bsl">The line for another machine</span>`
    + `<span class="bswhen">Paste it into the other machine's Settings, Other machines.</span></div><div class="bsv">`;
  if (l.addresses.length > 1) {
    html += `<select id="omaddr" aria-label="The address in the line">`
      + l.addresses.map(r => `<option value="${esc(r.address)}"${r.address === at ? " selected" : ""}>${esc(`${r.address}, ${r.label}`)}</option>`).join("") + `</select> `;
  } else if (!l.addresses.length) {
    html += `<input id="omaddr" value="${esc(at)}" placeholder="192.168.1.20" spellcheck="false" autocomplete="off" aria-label="This computer's address, as your other machines reach it"> `;
  }
  html += `<button type="button" class="btn" id="omnew"${P.busy ? " disabled" : ""}>${made ? "Make a new line" : "Make a line"}</button></div>`;
  if (!l.addresses.length) html += `<div class="bshint dim">This computer's address, as your other machines reach it. skein cannot see it from in here.</div>`;
  if (made) html += omCopyHtml("line", made.line) + `<div class="bshint dim" id="omlinesaid">${esc(made.said)}</div>`;
  return html + `<div class="bssaid${P.offerTone ? ` ${P.offerTone}` : ""}" id="omoffersaid" aria-live="polite">${esc(P.offerSaid)}</div></div>`;
}

function omJoinHtml() {
  const P = OM.pair;
  let html = `<div class="bsrow" data-row="join"><div class="bsk"><span class="bsl">Pair with another machine</span>`
    + `<span class="bswhen">Turn the switch on there, and paste its line here.</span></div>`
    + `<div class="omjoin"><input id="omjoinline" placeholder="skein-pair://…" aria-label="The other machine's line" spellcheck="false" autocomplete="off">`
    + `<button type="button" class="btn" id="omjoingo"${P.busy ? " disabled" : ""}>Pair</button></div>`;
  html += `<div class="bshint"><button type="button" class="btn quiet" id="omsshopen" aria-expanded="${P.ssh}">This machine reaches it through SSH</button></div>`;
  if (P.ssh) html += `<div class="omjoin"><input id="omssh" placeholder="ssh://user@host" aria-label="The other machine's SSH destination" spellcheck="false" autocomplete="off"></div>`
    + `<div class="bshint dim">Used in place of the address in the line. The switch still has to be on there.</div>`;
  return html + fsJoinTunnelHtml()
    + `<div class="bssaid${P.tone ? ` ${P.tone}` : ""}" id="fspairsaid" aria-live="polite">${esc(P.said)}</div></div>`;
}

function omPeersHtml() {
  return `<div class="bsrow" data-row="peers"><div class="bshint" id="fspeers">${fsPeersInner()}</div>` + fsTunnelsHtml()
    + `<div class="bssaid${OM.forget.tone ? ` ${OM.forget.tone}` : ""}" id="fsforgetsaid" aria-live="polite">${esc(OM.forget.said)}</div>`
    + fsForgetTunnelHtml() + `</div>`;
}

function drawMachines() {
  if (!omEl || omEl.hidden) return;
  let html = `<div class="phead"><h1>Other machines</h1><span class="dim">${esc(OM.name ? `this one is ${OM.name}` : "")}</span></div>`;
  if (!OM.asked) { redraw(omEl, html + `<div class="note">asking…</div>`); return; }
  html += `<div class="bsrows">${omSwitchHtml()}${omLineHtml()}${omJoinHtml()}</div>`
    + `<div class="bshead"><h2>Paired machines</h2></div><div class="bsrows">${omPeersHtml()}</div>`;
  const takes = FS.settings && fleetSetRows(FS.settings).find(x => x.key === "takes_jobs");
  if (takes) html += `<div class="bshead"><h2>Jobs</h2></div><div class="bsrows">${fsRow(takes)}</div>`;
  redraw(omEl, html);
}

async function loadMachines() {
  const ticket = ++omTicket;
  const [settings, machine, letin, peers] = await Promise.all([
    readJson("/api/settings").catch(() => null),
    readJson("/api/machine/status").catch(() => null),
    readJson("/api/machine/let-in").catch(() => null),
    readJson("/api/machine/peers").catch(() => null),
  ]);
  if (ticket !== omTicket) return;
  if (settings) FS.settings = settings;
  OM.name = machine && typeof machine.machine === "string" ? machine.machine.trim() : "";
  if (!OM.turning) OM.letin = letInOf(letin);
  OM.asked = true;
  fsTakePeers(peers);
  drawMachines();
  fsLoadTunnels();
}

// The switch's answer, asked again when the stream names it: the computer around the VM opened or
// closed the port, or another page turned it.
async function omLetInAgain() {
  if (!omEl || omEl.hidden || !OM.asked || OM.turning) return;
  const v = await readJson("/api/machine/let-in").catch(() => null);
  if (!v || OM.turning) return;
  OM.letin = letInOf(v);
  if (!OM.letin.open) OM.pair.offered = null;
  drawMachines();
}

// Turned on, a line is made at once when the address to put in it is known.
async function omTurn(on) {
  if (OM.turning) return;
  OM.turning = true; OM.turnFailed = ""; OM.stops = [];
  OM.pair.offered = null; OM.pair.offerSaid = ""; OM.pair.offerTone = "";
  drawMachines();
  try {
    const r = await fetch("/api/machine/let-in", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ on }),
    }).catch(unanswered);
    const text = await r.text().catch(() => "");
    if (!r.ok) OM.turnFailed = fleetPairRefused(r.status, text || r.statusText).replace(/^Not paired/, "Not changed");
    else { OM.letin = letInOf(JSON.parse(text)); OM.stops = OM.letin.stops; }
  } catch (e) {
    OM.turnFailed = `Not changed: ${e.message}`;
  }
  OM.turning = false;
  drawMachines();
  if (on && OM.letin && OM.letin.open && OM.letin.address) omOffer(OM.letin.address);
}

// Make a line with `address` in it. One made before stops working.
let omLineTimer = 0;
async function omOffer(address) {
  const P = OM.pair;
  if (P.busy) return;
  P.busy = true; P.offerSaid = ""; P.offerTone = "";
  drawMachines();
  try {
    const r = await fetch("/api/machine/pair/offer", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ address }),
    }).catch(unanswered);
    const text = await r.text().catch(() => "");
    if (r.ok) {
      P.offered = JSON.parse(text);
      clearTimeout(omLineTimer);
      omLineTimer = setTimeout(() => {
        if (letInLine(P.offered, Date.now() / 1000)) return;
        P.offered = null; P.offerSaid = "That line's time is over. Make a new one when you need it.";
        drawMachines();
      }, Math.max(0, P.offered.expires_at * 1000 - Date.now()) + 500);
    } else { P.offerSaid = fleetPairRefused(r.status, text || r.statusText).replace(/^Not paired/, "No line was made"); P.offerTone = "bad"; }
  } catch (e) {
    P.offerSaid = `No line was made: ${e.message}`; P.offerTone = "bad";
  }
  P.busy = false;
  drawMachines();
}

// `again` is a join sent once more when its tunnel is up, as it was first sent. What is in the
// fields is the person's: they are read as the button is pressed, and the line is emptied only once
// it has paired, when it is used up.
async function fsPair(again = null) {
  const P = OM.pair;
  if (P.busy) return;
  const field = document.getElementById("omjoinline");
  const body = again || letInJoin(field && field.value, (document.getElementById("omssh") || {}).value);
  P.busy = true; P.said = "Pairing…"; P.tone = "";
  drawMachines();
  try {
    const r = await fetch("/api/machine/pair/join", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    }).catch(unanswered);
    const text = await r.text().catch(() => "");
    if (fsJoinNeedsTunnel(r.status, text, body)) { P.said = ""; }
    else if (!r.ok) { P.said = fleetPairRefused(r.status, text || r.statusText); P.tone = "bad"; }
    else {
      const peer = (JSON.parse(text) || {}).peer || {};
      P.said = `Paired with ${peer.name || "the other machine"}.`; P.tone = "ok";
      const now = document.getElementById("omjoinline");
      if (now && now.value.trim() === body.line) now.value = "";
      const v = await readJson("/api/machine/peers").catch(() => null);
      if (v) fsTakePeers(v);
    }
  } catch (e) {
    P.said = `Not paired: ${e.message}`; P.tone = "bad";
  }
  P.busy = false;
  drawMachines();
}

// ---------- A machine reached through SSH (SKEIN-1752) ----------
//
// A paired machine may be reached through an SSH tunnel this Mac keeps (`machine::tunnel`). The
// warden keeps it when it can; otherwise the person is given the line to run here, with Copy, and
// the page looks for the tunnel every two seconds and carries on when it answers: a join is sent
// again by itself, and a paired machine's line turns to up. What each line says is
// cockpit/src/fleetset.mjs (`fleetTunnel*`); this asks and draws, into `#fstunnels` and
// `#fsjointunnel` alone, so the fields typed in around them keep their focus and values.
const FT = {
  tunnels: [],       // GET /api/machine/tunnels
  join: null,        // { prompt, body, said } while a join waits for its tunnel
  said: {},          // by fleet id: { said, tone, prompt } after Open the tunnel
  busy: "",          // the fleet id being opened
  timer: 0,
};

async function fsLoadTunnels() {
  const v = await readJson("/api/machine/tunnels").catch(() => null);
  FT.tunnels = Array.isArray(v) ? v : [];
  fsDrawTunnels();
  fsTunnelWatch();
}

function fsTunnelPromptHtml(p, key) {
  if (!p) return "";
  return `<div class="bshint"><span class="mono" data-fstline="${esc(key)}">${esc(p.command)}</span> `
    + `<button type="button" class="btn" data-fstcopy="${esc(key)}">Copy</button></div>`
    + (p.why ? `<div class="bshint dim">${esc(p.why)}</div>` : "")
    + (p.ifDeclined ? `<div class="bshint dim">If you don't: ${esc(p.ifDeclined)}</div>` : "");
}

// What became of a forgotten machine's tunnel, and the line to end its ssh when nobody did.
function fsForgetTunnelHtml() {
  const T = OM.forget.tunnel;
  if (!T) return `<div id="fsforgettunnel"></div>`;
  return `<div id="fsforgettunnel"><div class="bssaid ${T.tone}">${esc(T.said)}</div>`
    + fsTunnelPromptHtml(T.prompt, "forget")
    + (T.prompt && T.prompt.wardenSaid ? `<div class="bshint dim">The warden was asked first: ${esc(T.prompt.wardenSaid)}</div>` : "")
    + `</div>`;
}

// After the line to end a forgotten machine's ssh is shown, the page looks through the tunnel every
// two seconds and replaces the line once nothing holds its port (SKEIN-1515), the way a join waits for a
// tunnel to come up. Only while this page is on screen and the line is still the one shown.
let fsForgetTimer = 0;
function fsForgetWatch() {
  if (fsForgetTimer || !(OM.forget.tunnel && OM.forget.tunnel.watch)) return;
  // On a clock: a handshake at the tunnel's near end, answered only when asked, about an ssh the
  // person ends in their own terminal, which nothing of skein's sees.
  fsForgetTimer = setInterval(async () => {
    const T = OM.forget.tunnel;
    if (!T || !T.watch || !omEl || omEl.hidden) { clearInterval(fsForgetTimer); fsForgetTimer = 0; return; }
    const r = await fetch("/api/machine/tunnel/up", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(T.watch),
    }).then(x => x.json()).catch(() => null);
    if (OM.forget.tunnel !== T) return;
    const w = fleetForgetTunnelWatched(r);
    if (!w.done) return;
    OM.forget.tunnel = { said: w.said, prompt: null, tone: w.tone };
    clearInterval(fsForgetTimer); fsForgetTimer = 0;
    const el = document.getElementById("fsforgettunnel");
    if (el) el.outerHTML = fsForgetTunnelHtml();
  }, 2000);
}

function fsTunnelsInner() {
  return FT.tunnels.map(t => {
    const id = String(t.fleet_id || "");
    const row = fleetTunnelRow(t);
    const done = FT.said[id];
    let html = `<div data-fstunnel="${esc(id)}"><div class="bssaid ${row.tone}">${esc(row.text)}</div>`;
    if (!t.up) {
      html += `<div class="bsv"><button type="button" class="btn" data-fstopen="${esc(id)}"${FT.busy === id ? " disabled" : ""}>${FT.busy === id ? "Asking the warden…" : "Open it with the warden"}</button></div>`
        + fsTunnelPromptHtml((done && done.prompt) || row.prompt, id);
    }
    if (done && done.said) html += `<div class="bssaid ${done.tone}">${esc(done.said)}</div>`;
    return html + `</div>`;
  }).join("");
}
function fsTunnelsHtml() {
  return `<div class="bshint" id="fstunnels">${fsTunnelsInner()}</div>`;
}

function fsJoinTunnelInner() {
  const J = FT.join;
  if (!J) return "";
  const lead = fleetJoinTunnelSaid();
  return `<div class="bssaid ${lead.tone}">${esc(lead.said)}</div>`
    + fsTunnelPromptHtml(J.prompt, "join")
    + (J.prompt.wardenSaid ? `<div class="bshint dim">The warden was asked first: ${esc(J.prompt.wardenSaid)}</div>` : "")
    + `<div class="bshint" id="fsjoinwait" aria-live="polite">${esc(J.said)}</div>`;
}
function fsJoinTunnelHtml() {
  return `<div id="fsjointunnel">${fsJoinTunnelInner()}</div>`;
}

function fsDrawTunnels() {
  const list = document.getElementById("fstunnels");
  if (list) redraw(list, fsTunnelsInner());
  const join = document.getElementById("fsjointunnel");
  if (join) redraw(join, fsJoinTunnelInner());
}

// A join answered with a tunnel to open first: keep what was typed, show the line, and watch.
function fsJoinNeedsTunnel(status, text, body) {
  const prompt = fleetJoinTunnel(status, text);
  if (!prompt) { FT.join = null; return false; }
  FT.join = { prompt, body, said: fleetTunnelWaiting(null).said };
  fsTunnelWatch();
  return true;
}

// Asked every two seconds while a tunnel is down or a join waits on one: whether it is up is a
// handshake at its near end (`machine::tunnel::up`), and the person opens it by running a line in
// their own terminal, so nothing skein runs writes the change and nothing could name it on the event
// stream (SKEIN-1938). It stops once every tunnel is up and no join waits, or this page is left.
function fsTunnelWatch() {
  if (FT.timer) return;
  // On a clock: a handshake at the tunnel's near end, as the comment above says.
  FT.timer = setInterval(fsTunnelTick, 2000);
}
async function fsTunnelTick() {
  const down = FT.tunnels.some(t => !t.up);
  if (!omEl || omEl.hidden || (!FT.join && !down)) { clearInterval(FT.timer); FT.timer = 0; return; }
  if (FT.join) {
    const J = FT.join;
    const r = await fetch("/api/machine/tunnel/up", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ address: J.body.address }),
    }).then(x => x.json()).catch(() => null);
    if (FT.join !== J) return;
    const w = fleetTunnelWaiting(r);
    J.said = w.said;
    fsDrawTunnels();
    if (w.done) {
      FT.join = null;
      fsPair(J.body);
    }
  }
  if (down) {
    const v = await readJson("/api/machine/tunnels").catch(() => null);
    if (Array.isArray(v)) { FT.tunnels = v; fsDrawTunnels(); }
  }
}

async function fsOpenTunnel(id) {
  if (FT.busy) return;
  FT.busy = id; delete FT.said[id];
  fsDrawTunnels();
  try {
    const r = await fetch(`/api/machine/tunnels/${encodeURIComponent(id)}`, { method: "POST" }).catch(unanswered);
    FT.said[id] = fleetTunnelOpened(r.status, await r.text().catch(() => ""));
  } catch (e) {
    FT.said[id] = { said: `Not opened: ${e.message}`, tone: "bad", prompt: null };
  }
  FT.busy = "";
  const v = await readJson("/api/machine/tunnels").catch(() => null);
  if (Array.isArray(v)) FT.tunnels = v;
  fsDrawTunnels();
  fsTunnelWatch();
}

// The tunnel's buttons; true when the click was one of them.
function fsTunnelClick(e) {
  const copy = e.target.closest("button[data-fstcopy]");
  if (copy) {
    const line = omEl.querySelector(`[data-fstline="${CSS.escape(copy.dataset.fstcopy)}"]`);
    try { navigator.clipboard?.writeText(line ? line.textContent : "").catch(() => {}); } catch { /* a convenience */ }
    copy.textContent = "Copied";
    return true;
  }
  const open = e.target.closest("button[data-fstopen]");
  if (open) { fsOpenTunnel(open.dataset.fstopen); return true; }
  return false;
}

if (omEl) {
  omEl.addEventListener("change", e => {
    // Another address is another line.
    if (e.target.id === "omaddr" && e.target.tagName === "SELECT") omOffer(e.target.value);
  });
  omEl.addEventListener("keydown", e => {
    if (e.key !== "Enter") return;
    if (e.target.id === "omjoinline" || e.target.id === "omssh") fsPair();
    if (e.target.id === "omaddr" && e.target.tagName === "INPUT") omOffer(e.target.value);
  });
  omEl.addEventListener("click", e => {
    if (fsTunnelClick(e)) return;
    const sw = e.target.closest("button[data-fs]");
    if (sw) { fsSave(sw.dataset.fs, sw.getAttribute("aria-checked") !== "true"); return; }
    if (e.target.closest("#omswitch")) { omTurn(!(OM.letin && OM.letin.on)); return; }
    if (e.target.closest("#omnew")) { omOffer((document.getElementById("omaddr") || {}).value || (OM.letin || {}).address || ""); return; }
    if (e.target.closest("#omsshopen")) { OM.pair.ssh = !OM.pair.ssh; drawMachines(); return; }
    if (e.target.closest("#omjoingo")) { fsPair(); return; }
    const copy = e.target.closest("button[data-omcopy]");
    if (copy) { omCopy(copy); return; }
    const forget = e.target.closest("button[data-fsforget]");
    if (forget) { Object.assign(OM.forget, { id: forget.dataset.fsforget, said: "", tone: "" }); drawMachines(); return; }
    const keep = e.target.closest("button[data-fsforgetkeep]");
    if (keep) { Object.assign(OM.forget, { id: "", said: "", tone: "" }); drawMachines(); return; }
    const go = e.target.closest("button[data-fsforgetgo]");
    if (go) { fsForget(go.dataset.fsforgetgo); return; }
    const dismiss = e.target.closest("button[data-fsdismiss]");
    if (dismiss) { fsForget(dismiss.dataset.fsdismiss); return; }
  });
}

// "Copied" only once it is; a page with no clipboard selects the text for the person's own copy.
function omCopy(button) {
  const text = omEl.querySelector(`[data-omtext="${button.dataset.omcopy}"]`);
  if (!text) return;
  const select = () => getSelection().selectAllChildren(text);
  if (!navigator.clipboard?.writeText) { select(); return; }
  navigator.clipboard.writeText(text.textContent).then(() => { button.textContent = "Copied"; }, select);
}
