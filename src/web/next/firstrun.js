// ---------- First run (screen 9, SKEIN-1606) ----------
//
// Six steps, each ticked from what the server already reports, so a person can leave and come
// back and it carries on from where it was. What each step says and which one is open is
// cockpit/src/firstrun.mjs; this asks and draws.
//
// The routes: `GET /api/fleet/machine` for this machine's name and `POST /api/fleet/machine` to give
// it one (SKEIN-1714, shared with Fleet); `GET /api/health` for who is signed in and the sandbox's own
// checks; `GET /api/login/<runtime>/terminal` (a WebSocket) to sign in; `GET /api/fleet/git-grants`
// for the identities and whether the App can mint; `POST /api/fleet/identities` to make one;
// `POST /api/fleet/identities/<id>/app` to put the App under it; `GET /api/github/repos?identity=`
// for which accounts the App is installed on (`app_installed_on`), asked again every few seconds while the GitHub step is open
// and waits on an installation, so the step moves on by itself; the add dialog (repo-add.js) for
// the first repo; and `GET /api/repos/<id>/box-name` with `POST /api/boxes/<box>/create` for the
// first box.
//
// Not here: setting up a GitHub App (its id and key), which is done on the current cockpit's
// Settings until SKEIN-1683, and adding a token, which is the identities page's.
const FR = {
  health: null, grants: null, listing: null, asked: false, error: "",
  skipped: false, said: {}, busy: "", timer: 0, ticket: 0, opened: false, login: null, drawn: "",
};
const frEl = document.getElementById("setup");
const FR_SKIP = "skein.next.readonly";
try { FR.skipped = localStorage.getItem(FR_SKIP) === "1"; } catch { /* a convenience */ }

function frWalk() {
  return firstRunSteps({
    // The name is NX.machine, which Fleet's rename sets too, so the walk never shows an older one.
    machine: NX.machine, health: FR.health, grants: FR.grants, listing: FR.listing, skipped: FR.skipped,
    repos: NX.repos.map(id => ({ id, archived: NX.archived.includes(id) })),
    boxes: NX.boxes,
  });
}

// `go("setup")` comes here.
function openFirstRun() {
  drawFirstRun();
  loadFirstRun();
}
async function loadFirstRun() {
  const ticket = ++FR.ticket;
  try {
    const [, health, grants] = await Promise.all([loadMachineName(), readJson("/api/health"), readJson("/api/fleet/git-grants"), loadRepos()]);
    if (ticket !== FR.ticket) return;
    FR.health = health || FR.health;
    FR.grants = grants || FR.grants;
    FR.error = grants ? "" : "skein did not answer about your GitHub identities.";
  } catch (e) {
    if (ticket !== FR.ticket) return;
    FR.error = `skein could not be asked: ${e.message}`;
  }
  FR.asked = true;
  // Asked once on the way in, so an App installed before this page was opened ticks at once.
  const id = firstRunIdentity(FR.grants);
  if (id && (id.credentials || []).some(c => c.kind === "app") && !FR.listing) await frAskInstalled();
  drawFirstRun();
  frSchedule();
}
// What the App is installed on, through the identity's listing.
async function frAskInstalled() {
  const id = firstRunIdentity(FR.grants);
  if (!id) return;
  try {
    const r = await fetch(`/api/github/repos?identity=${encodeURIComponent(id.id)}`);
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    FR.listing = await r.json();
    delete FR.said.listing;
  } catch (e) {
    FR.said.listing = { text: `GitHub could not be asked about the App: ${e.message}`, tone: "bad" };
  }
}
// While the GitHub step is open and waiting on an installation, ask again; nothing is asked from
// any other place or step.
function frSchedule() {
  clearTimeout(FR.timer);
  if (NX.place !== "setup" || !firstRunPolls(frWalk())) return;
  FR.timer = setTimeout(async () => {
    if (NX.place !== "setup") return;
    await frAskInstalled();
    drawFirstRun();
    frSchedule();
  }, FIRST_RUN_POLL_MS);
}

// This machine's name (SKEIN-1714): what another machine's take-over page calls this one. Read and
// given here and on Fleet; the server keeps it beside the fleet's id and claims the volume again
// under it.
async function loadMachineName() {
  const m = await readJson("/api/fleet/machine").catch(() => null);
  if (m) NX.machine = m;
  return m;
}
async function saveMachineName(name) {
  const r = await fetch("/api/fleet/machine", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ name }),
  });
  const said = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(said.error || r.statusText);
  if (said.machine) NX.machine = said.machine;
  return said.machine;
}

const frSaid = key => {
  const s = FR.said[key];
  return s ? `<div class="frsaid ${s.tone || ""}" data-said="${esc(key)}">${esc(s.text)}</div>` : "";
};
function frBody(step, walk) {
  const busy = FR.busy === step.key;
  if (step.key === "machine") {
    return `<div class="frform"><label>Name for this machine<input type="text" id="frmachine" placeholder="mac-studio" autocomplete="off" spellcheck="false"></label>`
      + `<button type="button" class="btn primary" data-fr="machine"${busy ? " disabled" : ""}>${busy ? "Naming it…" : "Name it"}</button></div>`
      + `<span class="dim">Letters, digits, '.', '-' and '_'. You can change it later on Fleet.</span>${frSaid("machine")}`;
  }
  if (step.key === "signin") {
    const runtime = ((FR.health && FR.health.runtimes) || [])[0]?.id || "claude";
    return `<div class="fract"><button type="button" class="btn primary" data-fr="signin" data-runtime="${esc(runtime)}">Sign in to ${esc(runtime)}</button></div>`
      + (FR.health ? "" : `<span class="dim">Asking skein who is signed in…</span>`);
  }
  if (step.key === "identity") {
    return `<div class="frform"><label>Name for this identity<input type="text" id="frname" value="personal" autocomplete="off" spellcheck="false"></label>`
      + `<label class="wide">Commits as<input type="text" id="frcommit" placeholder="Your Name &lt;you@example.com&gt;" autocomplete="off" spellcheck="false"></label>`
      + `<button type="button" class="btn primary" data-fr="identity"${busy ? " disabled" : ""}>${busy ? "Making it…" : "Make it"}</button></div>`
      + `<span class="dim">Leave "Commits as" empty to commit as the fleet's own committer.</span>${frSaid("identity")}`;
  }
  if (step.key === "access") {
    const a = walk.access;
    const who = walk.identity ? ((walk.identity.name || "").trim() || walk.identity.id) : "";
    let app = "";
    if (a.kind === "waiting") {
      app = `<div class="frchoice on" data-choice="app"><b>GitHub App ${esc(a.appId)}</b>`
        + `<span>Install it on GitHub on the account or organisation whose repos the boxes work on, and pick the repos there. Each box gets a short-lived key for its own repo.</span>`
        + `<div class="fract"><a class="btn primary" data-fr="install" href="https://github.com/settings/apps" target="_blank" rel="noopener noreferrer">Install the App on GitHub</a></div>`
        + `<span class="frwatch" id="frwatch">GitHub opens in a new tab, on your Apps: open App ${esc(a.appId)} there and choose Install App. When you finish, this step completes by itself; you do not need to come back and press anything.</span></div>`;
    } else if (a.kind === "offer") {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App ${esc(a.appId)} <span class="dim">· suggested</span></b>`
        + `<span>This machine has a GitHub App set up. You pick the repos on GitHub; each box gets a short-lived key for its own repo. Nothing to renew.</span>`
        + `<div class="fract"><button type="button" class="btn primary" data-fr="useapp"${busy ? " disabled" : ""}>${busy ? "Putting it under the identity…" : `Use it for ${esc(who)}`}</button></div></div>`;
    } else if (a.kind === "broken") {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App ${esc(a.appId)}</b>`
        + `<span>${esc(who)} holds the App, and it cannot make keys yet: ${esc(a.problem)}</span>`
        + `<span>Its id and key are set on <a href="/">the current cockpit</a>, under Settings → GitHub &amp; keys → GitHub App ID. When they are right, this step goes on by itself.</span></div>`;
    } else {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App</b>`
        + `<span>No GitHub App is set up on this machine yet. Setting one up (its id and private key) is done on <a href="/">the current cockpit</a>, under Settings → GitHub &amp; keys → GitHub App ID, not on this page yet. Come back here after: this step will offer it.</span></div>`;
    }
    return `<div class="frchoices">${app}`
      + `<div class="frchoice" data-choice="token"><b>Access token</b><span>For an organisation where you cannot install an App. It expires, and skein warns you before it does.</span>`
      + `<div class="fract"><button type="button" class="btn" data-fr="token">Add a token to ${esc(who)}</button></div></div>`
      + `<div class="frchoice" data-choice="skip"><b>Skip: reading only</b><span>Boxes read public repos and work locally. They cannot push until you add a token or the App.</span>`
      + `<div class="fract"><button type="button" class="btn" data-fr="skip">Read only for now</button></div></div></div>`
      + frSaid("access") + frSaid("listing");
  }
  if (step.key === "repo") {
    return `<div class="fract"><button type="button" class="btn primary" data-fr="repo">Add a repo</button></div>`
      + `<span class="dim">The add dialog can start the repo's first box too.</span>`;
  }
  if (step.key === "box") {
    const repo = NX.repos.find(id => !NX.archived.includes(id)) || "";
    return `<div class="fract"><button type="button" class="btn primary" data-fr="box" data-repo="${esc(repo)}"${busy || !repo ? " disabled" : ""}>${busy ? "Making a box…" : `Start a box on ${esc(repo)}`}</button></div>${frSaid("box")}`;
  }
  return "";
}
function frChecks() {
  const h = FR.health;
  if (!h) return `<span class="dim">Asking skein…</span>`;
  const line = (ok, text) => `<span class="frcheck"><span class="${ok ? "ok" : "no"}">${ok ? "✓" : "○"}</span> ${esc(text)}</span>`;
  const sbx = h.sbx || {};
  const rows = [
    line(sbx.level === "satisfied", sbx.level === "satisfied" ? "The sandbox answers" : `The sandbox: ${sbx.detail || "not answering"}`),
  ];
  // Information, never a step and never a question (docs/decisions/warden-or-prompt.md).
  if (h.warden && h.warden.detail) rows.push(`<span class="frcheck frinfo"><span>·</span> Host warden, optional: ${esc(h.warden.detail)}</span>`);
  return rows.join("");
}
function drawFirstRun() {
  if (!frEl) return;
  const walk = frWalk();
  const rows = walk.steps.map(s => `<div class="frstep ${s.state}" data-step="${s.key}">`
    + `<div class="frline"><span class="frn">${s.state === "done" ? "✓" : s.n}</span><span class="frt">${esc(s.title)}</span><span class="frnote">${esc(s.note)}</span></div>`
    + (s.state === "now" ? `<div class="frbody">${frBody(s, walk)}</div>` : "") + `</div>`).join("");
  const box = NX.boxes.find(b => !b.foreign);
  const html = `<div class="phead"><h1>Set up skein</h1><span class="dim" id="frhead">${esc(walk.head)}</span></div>`
    + (FR.error ? `<div class="frsaid bad">${esc(FR.error)}</div>` : "")
    + `<div class="frpage"><div class="frmain">${rows}`
    + (!walk.left && box ? `<div class="frdone"><button type="button" class="btn primary" data-fr="open" data-box="${esc(box.name)}">Open ${esc(box.name)}</button></div>` : "")
    + `</div><aside class="frside"><span class="lab">What you get</span>`
    + `<span>A <b>repo</b> you add is cloned into the sandbox.</span>`
    + `<span>A <b>box</b> is one agent with its own checkout and branch. A repo can have many.</span>`
    + `<span>The <b>Inbox</b> gathers everything an agent needs from you.</span>`
    + `<span class="lab">Checks</span>${frChecks()}</aside></div>`;
  // Drawn only when it changed, and what was typed into the identity form is put back after, so a
  // re-read or a refusal does not wipe it.
  if (html !== FR.drawn) {
    const typed = ["frmachine", "frname", "frcommit"].map(id => [id, document.getElementById(id)]).filter(([, el]) => el)
      .map(([id, el]) => [id, el.value, document.activeElement === el]);
    frEl.innerHTML = html;
    FR.drawn = html;
    for (const [id, value, focused] of typed) {
      const el = document.getElementById(id);
      if (!el) continue;
      el.value = value;
      if (focused) el.focus();
    }
  }
  const nav = document.getElementById("nav-setup");
  if (nav) nav.querySelector(".dim").textContent = walk.left ? `${walk.steps.length - walk.left} of ${walk.steps.length}` : "";
}

// A POST, with the method written at each call so the route check (`cockpit_routes` in
// src/bin/skein-server/main.rs) reads it there; this reads the answer.
const frJson = body => ({ headers: { "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
async function frAnswer(sent) {
  const r = await sent;
  const text = await r.text();
  if (!r.ok) throw new Error((text || r.statusText).trim());
  try { return JSON.parse(text); } catch { return {}; }
}
async function frDo(key, work) {
  FR.busy = key;
  delete FR.said[key];
  drawFirstRun();
  try { await work(); } catch (e) { FR.said[key] = { text: e.message, tone: "bad" }; }
  FR.busy = "";
  await loadFirstRun();
}
frEl && frEl.addEventListener("click", e => {
  const b = e.target.closest("[data-fr]");
  if (!b || b.disabled) return;
  const what = b.dataset.fr;
  if (what === "install") return; // the link opens GitHub; the poll does the rest
  e.preventDefault();
  if (what === "machine") {
    const name = document.getElementById("frmachine").value.trim();
    const problem = firstRunMachineProblem(name);
    if (problem) { FR.said.machine = { text: problem, tone: "bad" }; FR.drawn = ""; drawFirstRun(); return; }
    frDo("machine", () => saveMachineName(name));
  } else if (what === "signin") frLogin(b.dataset.runtime);
  else if (what === "identity") {
    const made = firstRunIdentityBody(document.getElementById("frname").value, document.getElementById("frcommit").value);
    if (made.problem) { FR.said.identity = { text: made.problem, tone: "bad" }; FR.drawn = ""; drawFirstRun(); return; }
    frDo("identity", () => frAnswer(fetch("/api/fleet/identities", { method: "POST", ...frJson(made.body) })));
  } else if (what === "useapp") {
    const id = firstRunIdentity(FR.grants);
    frDo("access", async () => { await frAnswer(fetch(`/api/fleet/identities/${encodeURIComponent(id.id)}/app`, { method: "POST", ...frJson() })); FR.listing = null; });
  } else if (what === "token") { go("settings"); showSetting("identities"); }
  else if (what === "skip") {
    FR.skipped = true;
    try { localStorage.setItem(FR_SKIP, "1"); } catch { /* a convenience */ }
    drawFirstRun();
  } else if (what === "repo") openAddRepo();
  else if (what === "box") frDo("box", () => frStartBox(b.dataset.repo));
  else if (what === "open") openBox(b.dataset.box);
});
async function frStartBox(repo) {
  const named = await (await fetch(`/api/repos/${encodeURIComponent(repo)}/box-name`)).json();
  if (!named.box) throw new Error(`No box was made: ${named.error || "no name was suggested"}`);
  const r = await fetch(`/api/boxes/${encodeURIComponent(named.box)}/create`, {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ repo }),
  });
  if (r.status !== 202) throw new Error(`No box was made: ${((await r.json().catch(() => ({}))).error) || r.statusText}`);
  await loadBoxes();
}

// After each read of the boxes: the first one opens the walk when skein has made no box, and the
// rail's "Set up" line is there for as long as that is so.
function frAfterBoxes() {
  const none = firstRunOpens(NX.boxes, true);
  const nav = document.getElementById("nav-setup");
  if (nav) nav.hidden = !none && NX.place !== "setup";
  if (!FR.opened) {
    FR.opened = true;
    if (none && NX.place === "inbox") go("setup");
  }
}

// The login terminal: the agent's own sign-in, in the sandbox, over the login route. The socket
// closing is the end of the flow, success or not; who is signed in is then read again.
function frLogin(runtime) {
  if (FR.login) return;
  const shell = document.getElementById("frlogin"), host = document.getElementById("frlogin-host");
  shell.hidden = false;
  host.innerHTML = "";
  const term = new Terminal({ fontFamily: "ui-monospace,'JetBrains Mono','SF Mono',Menlo,monospace", fontSize: 13,
    cursorBlink: false, customGlyphs: true, scrollback: 8000,
    theme: { background: "#06080a", foreground: "#e6edf3", cursor: "#7c7cf0" } });
  const fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(host);
  const proto = location.protocol === "https:" ? "wss" : "ws";
  const ws = new WebSocket(`${proto}://${location.host}/api/login/${encodeURIComponent(runtime)}/terminal`);
  ws.binaryType = "arraybuffer";
  const st = FR.login = { ws, term };
  const size = () => { if (ws.readyState === 1) ws.send(JSON.stringify({ resize: { cols: term.cols, rows: term.rows } })); };
  ws.onopen = () => requestAnimationFrame(() => { fit.fit(); size(); term.focus(); });
  ws.onmessage = e => term.write(typeof e.data === "string" ? e.data : new Uint8Array(e.data));
  ws.onclose = () => {
    if (FR.login !== st) return;
    FR.login = null;
    try { term.dispose(); } catch { /* already gone */ }
    shell.hidden = true;
    host.innerHTML = "";
    loadFirstRun();
  };
  term.onData(d => { if (ws.readyState === 1) ws.send(new TextEncoder().encode(d)); });
  term.onResize(size);
}
function frCloseLogin() {
  const st = FR.login;
  if (st) { try { st.ws.close(); } catch { /* closing anyway */ } st.ws.onclose && st.ws.onclose(); }
}
document.getElementById("frlogin-close").addEventListener("click", frCloseLogin);
