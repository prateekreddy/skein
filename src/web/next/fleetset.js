// ---------- Settings → Fleet (SKEIN-1729, the swap's step 1 item 9) ----------
//
// What this sandbox has, measured inside it (`GET /api/fleet/resources`); what the next sandbox is
// made with and the host line that makes it (`GET /api/fleet/plan`); and the settings every box
// shares that the owner kept (the swap's Q3): per-box memory ceilings with "Apply to running
// boxes" (`POST /api/fleet/limits`), the default disk share, the two day counts, the browser
// store budget with what the store holds now (`GET /api/fleet/browsers`), skein in every agent's
// session, and Claude Code's telemetry plugin (SKEIN-1784). Every field is `GET /api/settings`, and each is saved alone as it is changed,
// its key and nothing else (`POST /api/settings` merges). What each row says, what a save sends
// and what is said after is cockpit/src/fleetset.mjs; this asks and draws.
//
// Above them, this machine's two switches, Holds repos and boxes and Takes jobs from other machines
// (SKEIN-1739), under the name `GET /api/machine/status` gives it. Turning Holds off over held
// repos is refused with a 409 naming them, and each is offered as a button to its page, where it
// is removed (and, once a repo can move, moved).
//
// Under them, the machines this one is paired with and Add a machine (SKEIN-1740): a code opened
// here for another machine to type, or the other machine's address and code typed here. The code
// is shown once, on this page, and the pair secret never reaches the page. Each paired machine
// has Forget (SKEIN-1767), which asks in the page itself, saying what it costs, before
// `DELETE /api/machine/peers/:fleet_id` removes it here and tells the other machine when it can
// (SKEIN-1777); the answer says whether it was told. Each paired machine's line carries its status
// with its age (SKEIN-1741), asked again every ten seconds while the page is on screen, which is
// the cadence the server looks at its peers on; and a machine that forgot this one is said in
// place of its row, with Dismiss.
//
// Not here, by the owner's answers of 2026-12-11: AI enrichment (Q4), saving every box's work
// (Q5), the cleaning buttons (Q6) and Diagnostics (Q7).
//
// Its place in Settings is its row in `SETTING_PAGES` (settings.js), which makes its nav button and
// its body and calls `drawFleetSet` and `loadFleetSet` when it is chosen.
const FS = {
  settings: null, plan: null, res: null, browsers: null, machine: null,
  held: [],          // the repos a refused Holds off named
  peers: [],         // GET /api/machine/peers, its `peers`
  peersUnread: null, // and its `peers_unread`, while it cannot read them
  forgottenBy: [],   // and its `forgotten_by`
  freshFor: 30, protocol: null,
  pair: { open: "", offered: null, said: "", tone: "", busy: false }, // Add a machine
  forget: { id: "", busy: false, said: "", tone: "", tunnel: null }, // Forget on a paired machine's line; `tunnel` is fleetForgetTunnel's
  asked: false, error: "",
  said: {},          // by row key, and "apply": { text, tone }
  pending: Promise.resolve(),
  applying: false,
};
let fsTicket = 0;
const fsEl = document.getElementById("fleetset");

async function loadFleetSet() {
  const ticket = ++fsTicket;
  const [settings, plan, res, browsers, machine, peers] = await Promise.all([
    readJson("/api/settings").catch(() => null),
    readJson("/api/fleet/plan").catch(() => null),
    readJson("/api/fleet/resources").catch(() => null),
    readJson("/api/fleet/browsers").catch(() => null),
    readJson("/api/machine/status").catch(() => null),
    readJson("/api/machine/peers").catch(() => null),
  ]);
  if (ticket !== fsTicket) return;
  FS.asked = true;
  FS.error = settings ? "" : "skein could not read the fleet's settings.";
  if (settings) FS.settings = settings;
  FS.plan = plan; FS.res = res; FS.browsers = browsers; FS.machine = machine;
  fsTakePeers(peers);
  drawFleetSet();
  fsLoadTunnels();
}

function fsTakePeers(answer) {
  const v = fleetPeersOf(answer);
  FS.peers = v.peers; FS.peersUnread = v.unread; FS.forgottenBy = v.forgottenBy; FS.freshFor = v.freshFor; FS.protocol = v.protocol;
}

// The peers' statuses, asked again when the event stream names `/api/machine/peers` (SKEIN-1938):
// the server does at each look at the paired machines, which is what moves a row's "seen 12 s ago",
// when a machine asks this one, and when a pairing is made or forgotten from either side; nothing
// asks on a timer. Only while Fleet is on screen, and only their block redrawn, so a field
// being typed in elsewhere on the page keeps its focus and its text.
async function fsPeersAgain() {
  if (!fsEl || fsEl.hidden || !FS.settings || FS.forget.busy) return;
  const v = await readJson("/api/machine/peers").catch(() => null);
  if (!v || fsEl.hidden) return;
  fsTakePeers(v);
  const el = document.getElementById("fspeers");
  if (el) redraw(el, fsPeersInner());
}

function fsControl(r) {
  if (r.kind === "switch") {
    return `<button type="button" class="sw${r.value ? " on" : ""}" role="switch" aria-checked="${r.value}" data-fs="${r.key}" aria-label="${esc(r.label)}"><span></span></button>`;
  }
  const num = r.kind === "days" ? ` inputmode="numeric"` : "";
  return `<input type="text" data-fs="${r.key}" value="${esc(r.value)}" placeholder="${esc(r.placeholder || "")}" spellcheck="false" autocomplete="off" aria-label="${esc(r.label)}"${num}>`;
}
function fsSaidHtml(key) {
  const s = FS.said[key];
  return `<div class="bssaid${s && s.tone ? ` ${s.tone}` : ""}" data-fssaid="${key}" aria-live="polite">${esc(s ? s.text : "")}</div>`;
}
function fsRow(r) {
  const held = r.key === "box_plugin" && FS.settings ? heldNote(r.key, FS.settings.held) : "";
  return `<div class="bsrow" data-row="${r.key}"><div class="bsk"><span class="bsl">${esc(r.label)}</span>`
    + `<span class="bswhen">${esc(r.when)}</span>${held ? `<span class="bswhen" data-held="${r.key}">${held}</span>` : ""}</div>`
    + `<div class="bsv">${fsControl(r)}</div>`
    + `<div class="bshint dim">${esc(r.hint)}</div>${fsSaidHtml(r.key)}`
    + (r.key === "holds_repos" ? `<div class="bsv" data-fsheld="holds_repos">${fsHeldHtml()}</div>` : "")
    + `</div>`;
}
// The repos a refused Holds off named, each a button to its page.
function fsHeldHtml() {
  return FS.held.map(id => `<button type="button" class="btn" data-fsrepo="${esc(id)}">Open ${esc(id)} to move or remove it</button>`).join(" ");
}
function fsShowHeld(repos) {
  FS.held = repos;
  const el = fsEl && fsEl.querySelector('[data-fsheld="holds_repos"]');
  if (el) redraw(el, fsHeldHtml());
}

const fsDay = s => new Date(s * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short" });
const fsTime = s => new Date(s * 1000).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });

// One paired machine's line, with Forget; asked, the line says what forgetting costs and what the
// other machine keeps, and only the button under that acts. No confirm(): the question is the page's.
function fsPeerHtml(p) {
  const id = String(p.fleet_id || "");
  const F = FS.forget;
  const heard = fleetPeerHeard(p, fsTime, FS.freshFor, FS.protocol);
  let html = `<div data-peer="${esc(id)}"><span class="mono">${esc(fleetPeerLine(p, fsDay))}</span> `
    + (F.id === id ? "" : `<button type="button" class="btn" data-fsforget="${esc(id)}">Forget</button>`)
    + `<div class="bshint${heard.fresh ? "" : " dim"}" data-peerheard="${esc(id)}">${esc(heard.line)}</div>`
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
  const F = FS.forget;
  if (F.busy) return;
  const peer = FS.peers.find(p => p.fleet_id === id) || {};
  F.busy = true; F.said = ""; F.tone = ""; F.tunnel = null;
  drawFleetSet();
  try {
    const r = await fetch(`/api/machine/peers/${encodeURIComponent(id)}`, { method: "DELETE" });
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
  drawFleetSet();
}

// The paired machines' lines, and under them each machine that forgot this one, with Dismiss.
function fsPeersInner() {
  const notes = FS.forgottenBy.map(n => `<div data-forgottenby="${esc(String(n.fleet_id || ""))}">`
    + `<span>${esc(fleetForgottenByLine(n, fsDay, fsTime))}</span> `
    + `<button type="button" class="btn" data-fsdismiss="${esc(String(n.fleet_id || ""))}">Dismiss</button></div>`).join("");
  if (FS.peersUnread) return `<div class="bssaid bad" id="fspeersunread">${esc(cannotRead(FS.peersUnread))}</div>` + notes;
  if (!FS.peers.length) return notes || `<span class="dim">None yet.</span>`;
  return FS.peers.map(fsPeerHtml).join("") + notes;
}

// The paired machines, and Add a machine with its two ways in.
function fsMachinesHtml() {
  const P = FS.pair;
  let html = `<div class="bsrow" data-row="peers"><div class="bsk"><span class="bsl">Paired machines</span>`
    + `<span class="bswhen">Each is its own skein. Pairing is done once, at both machines.</span></div>`
    + `<div class="bshint" id="fspeers">${fsPeersInner()}</div>` + fsTunnelsHtml()
    + `<div class="bssaid${FS.forget.tone ? ` ${FS.forget.tone}` : ""}" id="fsforgetsaid" aria-live="polite">${esc(FS.forget.said)}</div>`
    + fsForgetTunnelHtml() + `</div>`;
  html += `<div class="bsrow" data-row="pair"><div class="bsk"><span class="bsl">Add a machine</span>`
    + `<span class="bswhen">Open a code here and type it there, or the other way round.</span></div>`
    + `<div class="bsv"><button type="button" class="btn" data-fspair="offer"${P.open === "offer" ? ` aria-pressed="true"` : ""}>Let another machine pair with this one</button> `
    + `<button type="button" class="btn" data-fspair="join"${P.open === "join" ? ` aria-pressed="true"` : ""}>Pair with another machine</button></div>`;
  if (P.open === "offer") {
    html += `<div class="bsv" id="fsofferform"><input id="fsofferaddr" placeholder="192.168.1.20" aria-label="This machine's address, as other machines reach it" style="width:200px"> `
      + `<button type="button" class="btn" id="fsoffergo"${P.busy ? " disabled" : ""}>Show a code</button></div>`
      + `<div class="bshint dim">The address other Macs reach this one at: an IP address, or a name your network resolves.</div>`;
    if (P.offered) {
      const o = fleetPairOffered(P.offered, fsTime);
      html += `<div class="bshint"><span class="mono" id="fscode">${esc(o.code)}</span></div><div class="bshint dim" id="fscodeline">${esc(o.line)}</div>`
        + (o.warn ? `<div class="bssaid bad" id="fscodewarn">${esc(o.warn)}</div>` : "");
    }
  }
  if (P.open === "join") {
    html += `<div class="bsv" id="fsjoinform"><input id="fsjoinaddr" placeholder="192.168.1.20" aria-label="The other machine's address" style="width:200px"> `
      + `<input id="fsjoincode" placeholder="XXXX-XXXX-XXXX-XXXX-XXXX" aria-label="The code its Fleet page shows" autocomplete="off" style="width:240px"> `
      + `<button type="button" class="btn" id="fsjoingo"${P.busy ? " disabled" : ""}>Pair</button></div>`
      + `<div class="bshint dim">An IP address or a name, or ssh://user@host when the other Mac is reached through SSH.</div>`
      + fsJoinTunnelHtml();
  }
  html += `<div class="bssaid${P.tone ? ` ${P.tone}` : ""}" id="fspairsaid">${esc(P.said)}</div></div>`;
  return html;
}

async function fsPair(kind) {
  const P = FS.pair;
  if (P.busy) return;
  const body = kind === "offer"
    ? { address: (document.getElementById("fsofferaddr") || {}).value || "" }
    : { address: (document.getElementById("fsjoinaddr") || {}).value || "", code: (document.getElementById("fsjoincode") || {}).value || "" };
  P.busy = true; P.said = kind === "join" ? "Pairing…" : ""; P.tone = "";
  drawFleetSet();
  try {
    const r = await fetch(`/api/machine/pair/${kind}`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
    const text = await r.text().catch(() => "");
    if (kind === "join" && fsJoinNeedsTunnel(r.status, text, body)) { P.said = ""; }
    else if (!r.ok) { P.said = fleetPairRefused(r.status, text || r.statusText); P.tone = "bad"; }
    else if (kind === "offer") { P.offered = JSON.parse(text); P.said = ""; }
    else {
      const peer = (JSON.parse(text) || {}).peer || {};
      P.said = `Paired with ${peer.name || "the other machine"}.`; P.tone = "ok";
      const v = await readJson("/api/machine/peers").catch(() => null);
      if (v) fsTakePeers(v);
    }
  } catch (e) {
    P.said = `Not paired: ${e.message}`; P.tone = "bad";
  }
  P.busy = false;
  drawFleetSet();
  // The address typed stays in its field after the redraw, so a mistyped code is fixed alone.
  for (const [id, v] of Object.entries(kind === "offer" ? { fsofferaddr: body.address } : { fsjoinaddr: body.address, fsjoincode: body.code })) {
    const el = document.getElementById(id);
    if (el) el.value = v;
  }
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
  join: null,        // { prompt, address, code, said } while a join waits for its tunnel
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
  const T = FS.forget.tunnel;
  if (!T) return `<div id="fsforgettunnel"></div>`;
  return `<div id="fsforgettunnel"><div class="bssaid ${T.tone}">${esc(T.said)}</div>`
    + fsTunnelPromptHtml(T.prompt, "forget")
    + (T.prompt && T.prompt.wardenSaid ? `<div class="bshint dim">The warden was asked first: ${esc(T.prompt.wardenSaid)}</div>` : "")
    + `</div>`;
}

// After the line to end a forgotten machine's ssh is shown, the page looks through the tunnel every
// two seconds and replaces the line once nothing holds its port (SKEIN-1515), the way a join waits for a
// tunnel to come up. Only while Fleet is on screen and the line is still the one shown.
let fsForgetTimer = 0;
function fsForgetWatch() {
  if (fsForgetTimer || !(FS.forget.tunnel && FS.forget.tunnel.watch)) return;
  // poll-check: a handshake at the tunnel's near end, answered only when asked, about an ssh the
  // person ends in their own terminal, which nothing of skein's sees.
  fsForgetTimer = setInterval(async () => {
    const T = FS.forget.tunnel;
    if (!T || !T.watch || !fsEl || fsEl.hidden) { clearInterval(fsForgetTimer); fsForgetTimer = 0; return; }
    const r = await fetch("/api/machine/tunnel/up", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(T.watch),
    }).then(x => x.json()).catch(() => null);
    if (FS.forget.tunnel !== T) return;
    const w = fleetForgetTunnelWatched(r);
    if (!w.done) return;
    FS.forget.tunnel = { said: w.said, prompt: null, tone: w.tone };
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
  FT.join = { prompt, address: body.address, code: body.code, said: fleetTunnelWaiting(null).said };
  fsTunnelWatch();
  return true;
}

// Asked every two seconds while a tunnel is down or a join waits on one: whether it is up is a
// handshake at its near end (`machine::tunnel::up`), and the person opens it by running a line in
// their own terminal, so nothing skein runs writes the change and nothing could name it on the event
// stream (SKEIN-1938). It stops once every tunnel is up and no join waits, or Fleet is left.
function fsTunnelWatch() {
  if (FT.timer) return;
  // poll-check: a handshake at the tunnel's near end, as the comment above says.
  FT.timer = setInterval(fsTunnelTick, 2000);
}
async function fsTunnelTick() {
  // The join form was closed: the wait is over, and nothing is sent by itself.
  if (FT.join && !document.getElementById("fsjointunnel")) FT.join = null;
  const down = FT.tunnels.some(t => !t.up);
  if (!fsEl || fsEl.hidden || (!FT.join && !down)) { clearInterval(FT.timer); FT.timer = 0; return; }
  if (FT.join) {
    const J = FT.join;
    const r = await fetch("/api/machine/tunnel/up", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ address: J.address }),
    }).then(x => x.json()).catch(() => null);
    if (FT.join !== J) return;
    const w = fleetTunnelWaiting(r);
    J.said = w.said;
    fsDrawTunnels();
    if (w.done) {
      FT.join = null;
      for (const [id, v] of Object.entries({ fsjoinaddr: J.address, fsjoincode: J.code })) {
        const el = document.getElementById(id);
        if (el) el.value = v;
      }
      fsPair("join");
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
    const r = await fetch(`/api/machine/tunnels/${encodeURIComponent(id)}`, { method: "POST" });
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
    const line = fsEl.querySelector(`[data-fstline="${CSS.escape(copy.dataset.fstcopy)}"]`);
    try { navigator.clipboard?.writeText(line ? line.textContent : "").catch(() => {}); } catch { /* a convenience */ }
    copy.textContent = "Copied";
    return true;
  }
  const open = e.target.closest("button[data-fstopen]");
  if (open) { fsOpenTunnel(open.dataset.fstopen); return true; }
  return false;
}

function drawFleetSet() {
  if (!fsEl || fsEl.hidden) return;
  let html = `<div class="phead"><h1>Fleet</h1><span class="dim">the sandbox, and what every box shares</span></div>`;
  if (!FS.settings) {
    redraw(fsEl, html + `<div class="note" id="fsnote">${esc(FS.error || "asking for the fleet's settings…")}</div>`);
    return;
  }
  const size = sandboxSize(FS.res, fmtGb) || "not measured yet: the sandbox has not answered";
  html += `<div class="bsrows"><div class="bsrow" data-row="has"><div class="bsk"><span class="bsl">This sandbox has</span>`
    + `<span class="bswhen">Measured inside it, now.</span></div><div class="bsv"><span class="mono" id="fshas">${esc(size)}</span></div></div></div>`;
  const rows = fleetSetRows(FS.settings);
  const host = fleetHostLine(FS.plan);
  for (const g of FLEETSET_GROUPS) {
    const sub = g.key === "machine" ? fleetMachineSub(FS.machine) : g.sub;
    html += `<div class="bshead" data-group="${g.key}"><h2>${esc(g.title)}</h2>${sub ? `<span class="dim">${esc(sub)}</span>` : ""}</div><div class="bsrows">`;
    for (const r of rows.filter(x => x.group === g.key)) html += fsRow(r);
    if (g.key === "machine") html += fsMachinesHtml();
    if (g.key === "next") {
      html += `<div class="bsrow" data-row="host"><div class="bsk"><span class="bsl">Making it again is a job for the host</span>`
        + `<span class="bswhen">Its size is fixed when it is made, and skein runs inside it, so this page cannot remake it.</span></div>`
        + (host.line ? `<div class="bshint mono" id="fshostline">${esc(host.line)}</div>` : "")
        + (host.size ? `<div class="bshint" id="fshostsize">${esc(host.size)}</div>` : "")
        + `</div>`;
    }
    if (g.key === "boxes") {
      html += `<div class="bsrow" data-row="apply"><div class="bsk"><span class="bsl">Apply the memory ceilings to running boxes</span>`
        + `<span class="bswhen">Changes the cap and throttle of every running box now, with nothing restarted.</span></div>`
        + `<div class="bsv"><button type="button" class="btn" id="fsapply"${FS.applying ? " disabled" : ""}>${FS.applying ? "Applying…" : "Apply to running boxes"}</button></div>`
        + fsSaidHtml("apply") + `</div>`;
    }
    if (g.key === "browsers") {
      html += `<div class="bsrow" data-row="browseruse"><div class="bshint dim" id="fsbrowseruse">${esc(fleetBrowserUse(FS.browsers, fmtGB))}</div></div>`;
    }
    html += `</div>`;
  }
  html += `<div class="bsfoot dim">Each change is saved as you make it.</div>`;
  redraw(fsEl, html);
}

// One row's line, redrawn alone, so a save does not take the focus from the field typed in next.
function fsSays(key, text, tone) {
  FS.said[key] = { text, tone: tone || "" };
  const el = fsEl && fsEl.querySelector(`[data-fssaid="${key}"]`);
  if (el) { el.textContent = text; el.className = `bssaid${tone ? ` ${tone}` : ""}`; }
}

function fsSave(key, raw) {
  const w = fleetSetWrite(key, raw);
  if (w.error) { fsSays(key, w.error, "bad"); return FS.pending; }
  const run = async () => {
    const before = FS.settings ? FS.settings[key] : undefined;
    try {
      const r = await fetch("/api/settings", {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(w.body),
      });
      if (!r.ok) {
        const refused = fleetSaveRefused(r.status, (await r.text().catch(() => "")) || r.statusText);
        fsSays(key, refused.said, "bad");
        if (key === "holds_repos") fsShowHeld(refused.repos);
        return;
      }
      FS.settings = await r.json();
    } catch (e) {
      fsSays(key, `Not saved: ${e.message}`, "bad");
      return;
    }
    if (key === "holds_repos") fsShowHeld([]);
    fsSays(key, fleetSetSaid(key, before, FS.settings[key]), "ok");
    const row = FLEETSET_ROWS.find(x => x.key === key);
    const shown = fleetSetRows(FS.settings).find(x => x.key === key);
    const el = fsEl.querySelector(`[data-fs="${key}"]`);
    if (el && row.kind === "switch") { el.classList.toggle("on", !!shown.value); el.setAttribute("aria-checked", String(!!shown.value)); }
    else if (el && document.activeElement !== el) el.value = shown.value;
    if (row.group === "browsers") {
      const v = await readJson("/api/fleet/browsers").catch(() => null);
      if (v) FS.browsers = v;
      const use = document.getElementById("fsbrowseruse");
      if (use) use.textContent = fleetBrowserUse(FS.browsers, fmtGB);
    }
  };
  FS.pending = FS.pending.then(run);
  return FS.pending;
}

// The ceilings applied are the stored ones, so a save still on its way is waited for first.
async function fsApply() {
  if (FS.applying) return;
  FS.applying = true;
  fsSays("apply", "");
  drawFleetSet();
  try {
    await FS.pending;
    const r = await fetch("/api/fleet/limits", { method: "POST" });
    if (!r.ok) throw new Error(((await r.text().catch(() => "")) || r.statusText || `the server answered ${r.status}`).trim());
    const a = fleetLimitsApplied(await r.json());
    FS.said.apply = { text: a.said, tone: a.tone === "warn" ? "bad" : "ok" };
  } catch (e) {
    FS.said.apply = { text: `Not applied: ${e.message}`, tone: "bad" };
  }
  FS.applying = false;
  drawFleetSet();
}

if (fsEl) {
  fsEl.addEventListener("change", e => {
    const t = e.target;
    if (t.dataset && t.dataset.fs) fsSave(t.dataset.fs, t.value);
  });
  fsEl.addEventListener("keydown", e => {
    if (e.key === "Enter" && e.target.dataset && e.target.dataset.fs && e.target.tagName === "INPUT") e.target.blur();
  });
  fsEl.addEventListener("click", e => {
    if (fsTunnelClick(e)) return;
    const sw = e.target.closest("button[data-fs]");
    if (sw) { fsSave(sw.dataset.fs, sw.getAttribute("aria-checked") !== "true"); return; }
    const way = e.target.closest("button[data-fspair]");
    if (way) {
      FS.pair.open = FS.pair.open === way.dataset.fspair ? "" : way.dataset.fspair;
      FS.pair.said = ""; FS.pair.tone = ""; FS.pair.offered = null;
      drawFleetSet();
      return;
    }
    if (e.target.closest("#fsoffergo")) { fsPair("offer"); return; }
    const forget = e.target.closest("button[data-fsforget]");
    if (forget) { Object.assign(FS.forget, { id: forget.dataset.fsforget, said: "", tone: "" }); drawFleetSet(); return; }
    const keep = e.target.closest("button[data-fsforgetkeep]");
    if (keep) { Object.assign(FS.forget, { id: "", said: "", tone: "" }); drawFleetSet(); return; }
    const go = e.target.closest("button[data-fsforgetgo]");
    if (go) { fsForget(go.dataset.fsforgetgo); return; }
    const dismiss = e.target.closest("button[data-fsdismiss]");
    if (dismiss) { fsForget(dismiss.dataset.fsdismiss); return; }
    if (e.target.closest("#fsjoingo")) { fsPair("join"); return; }
    const held = e.target.closest("button[data-fsrepo]");
    if (held) { openRepo(held.dataset.fsrepo); return; }
    if (e.target.closest("#fsapply")) fsApply();
  });
}
