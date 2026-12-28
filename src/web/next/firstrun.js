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
// Not here: setting up a GitHub App (its id and key) and adding a token, which are both done on
// Settings → GitHub identities (SKEIN-1683); this step opens it at the form (`idsOpenAt`).
const FR = {
  health: null, grants: null, listing: null, asked: false, error: "",
  skipped: false, said: {}, busy: "", timer: 0, ticket: 0, opened: false,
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
    FR.error = grants ? idnUnread(grants) : "skein did not answer about your GitHub identities.";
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
    FR.listing = await ask(`/api/github/repos?identity=${encodeURIComponent(id.id)}`);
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
  const said = await ask("/api/fleet/machine", { method: "POST", json: { name } }) || {};
  if (said.machine) NX.machine = said.machine;
  return said.machine;
}

const frSaid = key => {
  const s = FR.said[key];
  return s ? `<div class="frsaid ${s.tone || ""}" data-said="${esc(key)}">${esc(s.text)}</div>` : "";
};
function frBody(step, walk) {
  const busy = FR.busy === step.key;   // its fields take no keys then: the step goes when it is done
  if (step.key === "machine") {
    return `<div class="frform"><label>Name for this machine<input type="text" id="frmachine" data-keep="setup/machine" placeholder="mac-studio" autocomplete="off" spellcheck="false"${busy ? " readonly" : ""}></label>`
      + `<button type="button" class="btn primary" data-fr="machine"${busy ? " disabled" : ""}>${busy ? "Naming it…" : "Name it"}</button></div>`
      + `<span class="dim">Letters, digits, '.', '-' and '_'. You can change it later on Fleet.</span>${frSaid("machine")}`;
  }
  if (step.key === "signin") {
    const runtime = ((FR.health && FR.health.runtimes) || [])[0]?.id || "claude";
    return `<div class="fract"><button type="button" class="btn primary" data-fr="signin" data-runtime="${esc(runtime)}">Sign in to ${esc(runtime)}</button></div>${frSaid("signin")}`
      + (FR.health ? "" : `<span class="dim">Asking skein who is signed in…</span>`);
  }
  if (step.key === "identity") {
    // Whether there is one is not known (`FR.error` says why), so none is asked for.
    if (walk.unread) return "";
    return `<div class="frform"><label>Name for this identity<input type="text" id="frname" data-keep="setup/identity" value="personal" autocomplete="off" spellcheck="false"${busy ? " readonly" : ""}></label>`
      + `<label class="wide">Commits as<input type="text" id="frcommit" data-keep="setup/commit" placeholder="Your Name &lt;you@example.com&gt;" autocomplete="off" spellcheck="false"${busy ? " readonly" : ""}></label>`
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
        // The App's own install page (SKEIN-1709), which installs it on whichever account owns it.
        // Without its name, which skein asks GitHub for, there is no page to link to.
        + (a.install && safeHref(a.install, document.baseURI)
          ? `<div class="fract"><a class="btn primary" data-fr="install" href="${esc(a.install)}" target="_blank" rel="noopener noreferrer">Install the App on GitHub</a></div>`
            + `<span class="frwatch" id="frwatch">GitHub opens in a new tab, on the App's install page: choose the account and the repos there. When you finish, this step completes by itself; you do not need to come back and press anything.</span></div>`
          : `<span class="frwatch" id="frwatch">skein could not ask GitHub for App ${esc(a.appId)}'s install page yet. On GitHub, open the App from the settings of the account or organisation that owns it, under Developer settings → GitHub Apps, and choose Install App. When you finish, this step completes by itself.</span></div>`);
    } else if (a.kind === "offer") {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App ${esc(a.appId)} <span class="dim">· suggested</span></b>`
        + `<span>This machine has a GitHub App set up. You pick the repos on GitHub; each box gets a short-lived key for its own repo. Nothing to renew.</span>`
        + `<div class="fract"><button type="button" class="btn primary" data-fr="useapp"${busy ? " disabled" : ""}>${busy ? "Putting it under the identity…" : `Use it for ${esc(who)}`}</button></div></div>`;
    } else if (a.kind === "broken") {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App ${esc(a.appId)}</b>`
        + `<span>${esc(who)} holds the App, and it cannot make keys yet: ${esc(a.problem)}</span>`
        + `<span>Its id and key are set under Settings → GitHub identities, on the App's line. When they are right, this step goes on by itself.</span>`
        + `<div class="fract"><button type="button" class="btn" data-fr="appsetup">Open GitHub identities</button></div></div>`;
    } else {
      app = `<div class="frchoice" data-choice="app"><b>GitHub App</b>`
        + `<span>No GitHub App is set up on this machine yet. Set one up (its id and private key) under Settings → GitHub identities; this step goes on by itself once it is there.</span>`
        + `<div class="fract"><button type="button" class="btn" data-fr="appsetup">Set up a GitHub App</button></div></div>`;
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
    // One is already on its way, or failed: opening it is the way on, not another box.
    if (walk.coming) {
      const name = esc(walk.coming.name);
      return `<div class="fract"><button type="button" class="btn primary" data-fr="open" data-box="${name}">Open ${name}</button></div>${frSaid("box")}`;
    }
    const repo = NX.repos.find(id => !NX.archived.includes(id)) || "";
    return `<div class="fract"><button type="button" class="btn primary" data-fr="box" data-repo="${esc(repo)}"${busy || !repo ? " disabled" : ""}>${busy ? "Making a box…" : `Start a box on ${esc(repo)}`}</button></div>${frSaid("box")}`;
  }
  return "";
}
function frChecks() {
  const h = FR.health;
  if (!h) return `<span class="dim">Asking skein…</span>`;
  // Information, never a step and never a question (docs/decisions/warden-audits-and-observes.md).
  return h.warden && h.warden.detail ? `<span class="frcheck frinfo"><span>·</span> Host warden, optional: ${esc(h.warden.detail)}</span>` : "";
}
// Screen 15: the two ways to a first repo, once the rest of set-up is done (`firstRunNoRepos`).
function frNoReposHtml(none) {
  const choice = (title, note, act, button, primary) => `<div class="frrepochoice${primary ? " primary" : ""}" data-repo-choice="${act}">`
    + `<b>${esc(title)}</b><span class="dim">${esc(note)}</span>`
    + `<div class="fract"><button type="button" class="btn${primary ? " primary" : ""}" data-fr="${act}">${esc(button)}</button></div></div>`;
  return `<div class="phead"><h1>Add your first repo</h1><span class="pgrow"></span><span class="dim" id="frhead">${esc(none.head)}</span></div>`
    + (FR.error ? `<div class="frsaid bad">${esc(FR.error)}</div>` : "")
    + `<div class="frnorepo"><span class="dim">A repo is where boxes work. Each box is a separate agent with its own checkout, and the repo keeps what they share.</span>`
    + `<div class="frrepochoices">`
    + choice("A GitHub repo", none.github.note, `repo-${none.github.mode}`, none.github.button, true)
    + choice("Only on this machine", "Git still tracks every change, and nothing leaves this machine. Start empty, from a folder, or as a one-time copy of a GitHub repo.", "repo-local", "Make a local repo", false)
    + `</div><div class="frmoreid"><span class="dim">Another GitHub account for some repos?</span>`
    + `<button type="button" class="btn quiet" data-fr="addidentity">Add an identity</button></div></div>`;
}
function drawFirstRun() {
  if (!frEl) return;
  const walk = frWalk();
  const none = firstRunNoRepos(walk);
  const rows = walk.steps.map(s => `<div class="frstep ${s.state}" data-step="${s.key}">`
    + `<div class="frline"><span class="frn">${s.state === "done" ? "✓" : s.n}</span><span class="frt">${esc(s.title)}</span><span class="frnote">${esc(s.note)}</span></div>`
    + (s.state === "now" ? `<div class="frbody">${frBody(s, walk)}</div>` : "") + `</div>`).join("");
  const box = walk.up[0];
  const html = none ? frNoReposHtml(none) : `<div class="phead"><h1>Set up skein</h1><span class="dim" id="frhead">${esc(walk.head)}</span></div>`
    + (FR.error ? `<div class="frsaid bad">${esc(FR.error)}</div>` : "")
    + `<div class="frpage"><div class="frmain">${rows}`
    + (!walk.left && box ? `<div class="frdone"><button type="button" class="btn primary" data-fr="open" data-box="${esc(box.name)}">Open ${esc(box.name)}</button></div>` : "")
    + `</div><aside class="frside"><span class="lab">What you get</span>`
    + `<span>A <b>repo</b> you add is cloned into the sandbox.</span>`
    + `<span>A <b>box</b> is one agent with its own checkout and branch. A repo can have many.</span>`
    + `<span>The <b>Inbox</b> gathers everything an agent needs from you.</span>`
    + `<span class="lab">Checks</span>${frChecks()}</aside></div>`;
  // Through the page's one redraw (redraw.js): only when it changed, and what was typed into the
  // identity form stays, with the caret, so a re-read or a refusal does not wipe it.
  redraw(frEl, html);
  const nav = document.getElementById("nav-setup");
  if (nav) nav.querySelector(".dim").textContent = walk.left ? `${walk.steps.length - walk.left} of ${walk.steps.length}` : "";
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
    if (problem) { FR.said.machine = { text: problem, tone: "bad" }; drawFirstRun(); return; }
    frDo("machine", async () => { await saveMachineName(name); twForget(k => k === "setup/machine"); });
  } else if (what === "signin") frSignIn(b.dataset.runtime);
  else if (what === "identity") {
    const made = firstRunIdentityBody(document.getElementById("frname").value, document.getElementById("frcommit").value);
    if (made.problem) { FR.said.identity = { text: made.problem, tone: "bad" }; drawFirstRun(); return; }
    frDo("identity", async () => {
      await ask("/api/fleet/identities", { method: "POST", json: made.body });
      twForget(k => k === "setup/identity" || k === "setup/commit");
    });
  } else if (what === "useapp") {
    const id = firstRunIdentity(FR.grants);
    frDo("access", async () => { await ask(`/api/fleet/identities/${encodeURIComponent(id.id)}/app`, { method: "POST", json: {} }); FR.listing = null; });
  } else if (what === "token" || what === "appsetup") {
    const id = firstRunIdentity(FR.grants);
    // The App an identity already holds is on its line, with no form to open.
    idsOpenAt(what === "token" ? "add" : idnApp(id.id, FR.grants).can ? "app" : "", id.id);
  }
  else if (what === "skip") {
    FR.skipped = true;
    try { localStorage.setItem(FR_SKIP, "1"); } catch { /* a convenience */ }
    drawFirstRun();
  } else if (what === "repo") openAddRepo();
  else if (what.startsWith("repo-")) openAddRepo(what.slice(5));
  else if (what === "addidentity") idsOpenAt("new");
  else if (what === "box") frDo("box", () => frStartBox(b.dataset.repo));
  else if (what === "open") openBox(b.dataset.box);
});
// The agent's own sign-in (login.js). One that did not take says so on the step, once skein has
// answered again about who is signed in; one that did ticks the step.
function frSignIn(runtime) {
  delete FR.said.signin;
  drawFirstRun();
  openLogin(runtime, async said => {
    const before = FR.health;
    await loadFirstRun();
    const closed = loginClosed(runtime, said, loginLive(FR.health, runtime), `Sign in to ${runtime}`);
    if (closed.ok || FR.health === before) return;
    FR.said.signin = { text: closed.text, tone: "bad" };
    drawFirstRun();
  });
}
// Enter in a step's field presses the step's button.
frEl && frEl.addEventListener("keydown", e => {
  if (e.key !== "Enter" || e.isComposing || !e.target.matches("input[type=text]")) return;
  e.preventDefault();
  e.target.closest(".frbody").querySelector(".btn.primary").click();
});
async function frStartBox(repo) {
  try {
    const { box } = await ask(`/api/repos/${encodeURIComponent(repo)}/box-name`);
    await ask(`/api/boxes/${encodeURIComponent(box)}/create`, { method: "POST", json: { repo } });
  } catch (e) { throw new Error(`No box was made: ${e.message}`); }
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
