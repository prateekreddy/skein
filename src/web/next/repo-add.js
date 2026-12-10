// ---------- adding a repo: a dialog over the app (SKEIN-1603, screen 5) ----------
//
// Pick a repo one of your GitHub identities can reach (`GET /api/github/repos?identity=`), or make a
// new one there (`POST /api/github/repos`), or paste a URL. Then the existing add,
// `POST /api/repos`, with the identity and the stored token that reached it reused by id, and the
// first box made with the existing create, `POST /api/boxes/<box>/create`, followed to its end through
// its act (`GET /api/acts/<id>`). Each step is drawn as it happens (cockpit/src/addrepo.mjs's
// `addRepoSteps`); a step that fails says why, and Add again carries on from that step, so a repo
// already added is not cloned twice.
//
// Not here: a repo that lives only on this machine. skein clones every repo from a git remote
// (`registrable_source` refuses a path), so that choice says so and offers a private GitHub repo.
const AR = {
  open: false, mode: "github", ids: [], identity: "", listing: null, listingFor: "", listErr: "",
  query: "", pick: null, paste: "", create: { owner: "", name: "", private: true },
  box: "", branch: "", at: "", done: [], failed: "", notes: [], busy: false,
  made: null, added: null, boxKey: "", act: "",
};
let arTicket = 0;
const arEl = document.createElement("div");
arEl.id = "addrepo";
arEl.className = "rpover";
arEl.hidden = true;
document.body.appendChild(arEl);

async function openAddRepo(mode = "github") {
  Object.assign(AR, {
    open: true, mode, query: "", pick: null, paste: "", box: "", branch: "", at: "", done: [], failed: "",
    notes: [], busy: false, made: null, added: null, boxKey: "", act: "", create: { owner: "", name: "", private: true },
  });
  arEl.hidden = false;
  renderAddRepo();
  try {
    AR.ids = addRepoIdentities(await readJson("/api/fleet/git-grants"));
  } catch { AR.ids = []; }
  if (!AR.ids.some(i => i.id === AR.identity)) AR.identity = (AR.ids.find(i => i.canList) || AR.ids[0] || {}).id || "";
  renderAddRepo();
  loadArListing();
}
function closeAddRepo() {
  if (AR.busy) return;
  AR.open = false;
  arEl.hidden = true;
  arEl.innerHTML = "";
}
async function loadArListing() {
  const id = AR.identity;
  if (!id || AR.listingFor === id) return;
  const ticket = ++arTicket;
  AR.listing = null; AR.listErr = ""; AR.listingFor = id;
  renderAddRepo();
  try {
    const r = await fetch(`/api/github/repos?identity=${encodeURIComponent(id)}`);
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    const listing = await r.json();
    if (ticket === arTicket) AR.listing = listing;
  } catch (e) {
    if (ticket === arTicket) { AR.listErr = e.message; AR.listing = { repos: [], notes: [] }; }
  }
  if (ticket === arTicket) renderAddRepo();
}
const arIdentity = () => AR.ids.find(i => i.id === AR.identity) || null;
// What Add will add: the picked row, the new repository's name, or the pasted URL.
function arTarget() {
  if (AR.mode === "github") return AR.pick ? { slug: AR.pick.slug, source: AR.pick.clone_url, credential: AR.pick.credential, push: AR.pick.push } : null;
  if (AR.mode === "create") {
    if (addRepoNameProblem(AR.create.name)) return null;
    const owner = AR.create.owner.trim() || (arIdentity() || {}).login || "";
    return { slug: owner ? `${owner}/${AR.create.name.trim()}` : AR.create.name.trim(), create: true, push: true };
  }
  if (AR.mode === "paste") {
    const p = addRepoPasted(AR.paste);
    return p.problem ? null : { slug: addRepoSlugOf(p.source) || p.source, source: p.source, push: true };
  }
  return null;
}

function arRows() {
  const added = (NX.repoSlugs || []);
  return addRepoRows(AR.listing, added, AR.query, Date.now());
}
function renderAddRepo() {
  if (!AR.open) return;
  const ident = arIdentity();
  const seg = [["github", "From GitHub"], ["create", "New on GitHub"], ["paste", "Paste a URL"], ["local", "On this machine only"]]
    .map(([k, t]) => `<button type="button" data-armode="${k}" aria-pressed="${AR.mode === k}"${AR.busy || AR.added ? " disabled" : ""}>${t}</button>`).join("");
  const asMenu = AR.ids.length
    ? `<select id="aras" aria-label="The identity to add it as"${AR.busy ? " disabled" : ""}>${AR.ids.map(i => `<option value="${esc(i.id)}"${i.id === AR.identity ? " selected" : ""}>${esc(i.label)}${i.login ? ` (${esc(i.login)})` : ""} · ${esc(i.holds)}</option>`).join("")}</select>`
    : `<span class="dim">No GitHub identity yet: add a token or the App under Settings in <a href="/">the current cockpit</a>.</span>`;
  let body = "";
  if (AR.mode === "github") {
    const rows = arRows();
    body += `<div class="arline"><span class="dim">As</span>${asMenu}<input type="search" id="arq" value="${esc(AR.query)}" placeholder="Search the repos this identity can reach" autocomplete="off" spellcheck="false" aria-label="Search repos"></div>`;
    body += `<div class="arlist" id="arlist">`;
    if (!AR.identity) body += `<div class="note">Choose an identity to list what it can reach.</div>`;
    else if (!AR.listing) body += `<div class="note">asking GitHub what ${esc(ident ? ident.label : AR.identity)} can reach…</div>`;
    else {
      body += rows.length ? rows.map(r => `<button type="button" class="arrow${AR.pick && AR.pick.slug === r.slug ? " on" : ""}" data-slug="${esc(r.slug)}"${r.pickable && !AR.busy ? "" : " disabled"}>`
        + `<span class="arradio"></span><span class="mono arslug">${esc(r.slug)}</span><span class="dim arvis">${esc(r.visibility)}</span>`
        + `<span class="dim arwhen">${esc(r.when)}</span><span class="aracc ${r.tone}">${esc(r.access)}</span></button>`).join("")
        : `<div class="note">${AR.query ? "No repo matches." : "GitHub lists none this identity can reach."}</div>`;
      const notes = [AR.listErr ? `GitHub could not be asked: ${AR.listErr}` : "", ...((AR.listing.notes) || []),
        AR.listing.cut ? "Only the 300 most recently pushed are listed; paste a URL for another." : ""].filter(Boolean);
      body += notes.map(n => `<div class="note arnote">${esc(n)}</div>`).join("");
      body += `<div class="arfoot"><span class="dim">Repo not listed? Its token was not given it on GitHub, or it is on another account.</span>`
        + `<button type="button" class="btn quiet" data-armode="paste">Paste a URL</button><button type="button" class="btn quiet" data-armode="create">Make a new one</button></div>`;
    }
    body += `</div>`;
  } else if (AR.mode === "create") {
    const prob = AR.create.name ? addRepoNameProblem(AR.create.name) : "";
    body += `<div class="arline"><span class="dim">As</span>${asMenu}</div>`;
    if (ident && !ident.canCreate) body += `<div class="note arnote">${esc(ident.label)} holds ${esc(ident.holds)}; making a repository takes a token. Make it on GitHub and pick it from the list, or choose another identity.</div>`;
    body += `<div class="arfields"><label>Owner<input type="text" id="arowner" value="${esc(AR.create.owner)}" placeholder="${esc((ident && ident.login) || "your account")}" spellcheck="false"></label>`
      + `<label>Name<input type="text" id="arname" value="${esc(AR.create.name)}" placeholder="new-repo" spellcheck="false"></label>`
      + `<label class="archeck"><input type="checkbox" id="arprivate"${AR.create.private ? " checked" : ""}> Private</label></div>`
      + (prob ? `<div class="rpsaid bad">${esc(prob)}</div>` : "")
      + `<div class="dim">It is made with a first commit, so its first box has a branch to start on. Leave Owner empty for ${esc((ident && ident.login) || "the identity's own account")}; name an organisation to make it there.</div>`;
  } else if (AR.mode === "paste") {
    const p = AR.paste ? addRepoPasted(AR.paste) : { problem: "" };
    body += `<div class="arline"><span class="dim">As</span>${asMenu}</div>`;
    body += `<div class="arfields"><label class="arwide">Git URL<input type="text" id="arpaste" value="${esc(AR.paste)}" placeholder="https://github.com/owner/repo or git@…" spellcheck="false"></label></div>`
      + (p.problem ? `<div class="rpsaid bad" id="arpasteprob">${esc(p.problem)}</div>` : "")
      + `<div class="dim">A repo that is not on GitHub can be added: its boxes commit, and skein gives them nothing to push with.</div>`;
  } else {
    body += `<div class="note" id="arlocal">skein cannot keep a repo only on this machine yet: every repo is cloned from a git remote, and boxes push to it. A private repo on GitHub is the nearest thing: nobody else sees it.</div>`
      + `<div><button type="button" class="btn" data-armode="create">Make a private one on GitHub</button></div>`;
  }
  const t = arTarget();
  body += `<div class="arbox"><span class="lab">First box</span><div class="arfields">`
    + `<label>Name<input type="text" id="arboxname" value="${esc(AR.box)}" placeholder="chosen for you" spellcheck="false"></label>`
    + `<label>Branches from<input type="text" id="arbranch" value="${esc(AR.branch)}" placeholder="its default branch" spellcheck="false"></label></div></div>`;
  const steps = addRepoSteps({ create: !!(t && t.create) || !!AR.made, slug: t ? t.slug : "", identity: ident ? ident.label : "", box: AR.box || AR.boxKey, branch: AR.branch, at: AR.at, done: AR.done, failed: AR.failed });
  const side = `<aside class="arside"><span class="lab">What happens when you add it</span>`
    + steps.map((s, i) => `<div class="arstep ${s.state}" data-step="${s.key}"><span class="arsn">${s.state === "done" ? "✓" : s.state === "failed" ? "!" : i + 1}</span>`
      + `<span class="arst"><span>${esc(s.title)}</span><span class="dim">${esc(s.note)}</span></span></div>`).join("")
    + AR.notes.map(n => `<div class="note arnote">${esc(n)}</div>`).join("")
    + `<span class="dim">If a step fails it says why, and Add carries on from that step.</span></aside>`;
  const summary = addRepoSummary({ slug: t ? t.slug : "", identity: ident ? ident.label : "", push: t ? t.push : true, box: AR.box, branch: AR.branch });
  const label = AR.failed ? "Carry on" : AR.busy ? "Adding…" : "Add repo and start box";
  arEl.innerHTML = `<div class="rpcard arcard" role="dialog" aria-label="Add a repo">`
    + `<div class="rpchead"><h2>Add a repo</h2><span class="grow"></span><span class="seg" id="arseg" role="group" aria-label="Where it comes from">${seg}</span>`
    + `<button type="button" class="btn quiet" data-ar="close" aria-label="Close"${AR.busy ? " disabled" : ""}>×</button></div>`
    + `<div class="arbody"><div class="armain">${body}</div>${side}</div>`
    + `<div class="rpcfoot"><span class="mono" id="arsummary">${esc(summary)}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" data-ar="close"${AR.busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" id="argo"${t && !AR.busy ? "" : " disabled"}>${label}</button></div></div>`;
}

// ---------- the add, a step at a time ----------
const arFail = (step, why) => { AR.at = step; AR.failed = why; };
async function arJson(url, opts) {
  const r = await fetch(url, opts);
  const text = await r.text();
  let v = null;
  try { v = JSON.parse(text); } catch { /* a refusal in words */ }
  if (!r.ok) throw new Error((v && v.error) || text.trim() || r.statusText);
  return { status: r.status, v };
}
async function runAddRepo() {
  const t = arTarget();
  if (!t || AR.busy) return;
  AR.busy = true; AR.failed = "";
  // The method is written at each call, where the server's route scan can read it
  // (`the_cockpit_never_asks_a_method_this_server_does_not_register`); this is the rest of a JSON post.
  const json = body => ({ headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
  try {
    let pick = t;
    if (t.create && !AR.made) {
      AR.at = "create"; renderAddRepo();
      try {
        AR.made = (await arJson("/api/github/repos", { method: "POST", ...json({
          identity: AR.identity, owner: AR.create.owner.trim(), name: AR.create.name.trim(), private: AR.create.private,
        }) })).v;
      } catch (e) { arFail("create", e.message); return; }
      AR.done.push("create");
    }
    if (AR.made) pick = { slug: AR.made.slug, source: AR.made.clone_url, credential: AR.made.credential };
    if (!AR.added) {
      AR.at = "clone"; renderAddRepo();
      try {
        const res = (await arJson("/api/repos", { method: "POST", ...json(addRepoBody(pick, AR.identity)) })).v;
        AR.added = res.repo || res;
        AR.notes = [res.warning, res.token_note].filter(Boolean);
      } catch (e) { arFail("clone", e.message); return; }
      AR.done.push("clone");
      loadRepos();
    }
    const id = AR.added.id;
    if (!AR.act) {
      AR.at = "box"; renderAddRepo();
      try {
        let key = AR.box.trim() ? `${id}-${AR.box.trim()}` : "";
        if (!key) key = (await arJson(`/api/repos/${encodeURIComponent(id)}/box-name`)).v.box;
        AR.boxKey = key;
        const body = { repo: id };
        if (AR.branch.trim()) body.branch = AR.branch.trim();
        AR.act = (await arJson(`/api/boxes/${encodeURIComponent(key)}/create`, { method: "POST", ...json(body) })).v.id;
      } catch (e) { arFail("box", `${e.message}. The repo is added; name the box differently and carry on, or close and make one from the repo's page.`); return; }
      AR.done.push("box");
    }
    AR.at = "agent"; renderAddRepo();
    // The create's act: followed until it ends. Its exit code is the answer; its last line, the why.
    for (;;) {
      let look;
      try { look = (await arJson(`/api/acts/${encodeURIComponent(AR.act)}`)).v; }
      catch (e) { arFail("agent", `skein stopped answering about the start (${e.message}). The box may still be starting: open it from the rail.`); return; }
      if (look.state === "ended") {
        if (look.code === 0) break;
        const last = String(look.output || "").trim().split("\n").filter(Boolean).pop() || `it ended with code ${look.code}`;
        AR.act = "";
        AR.done = AR.done.filter(d => d !== "box");
        arFail("agent", `The box did not start: ${last}`);
        return;
      }
      await new Promise(res => setTimeout(res, 1000));
      if (!AR.open) return;
    }
    AR.done.push("agent"); AR.at = "";
    AR.busy = false;
    const box = AR.boxKey;
    closeAddRepo();
    await loadBoxes();
    openBox(box);
    return;
  } finally {
    AR.busy = false;
    renderAddRepo();
  }
}

arEl.addEventListener("click", e => {
  if (e.target === arEl || e.target.closest('[data-ar="close"]')) { closeAddRepo(); return; }
  const mode = e.target.closest("[data-armode]");
  if (mode && !AR.busy && !AR.added) { AR.mode = mode.dataset.armode; AR.failed = ""; renderAddRepo(); return; }
  const row = e.target.closest("[data-slug]");
  if (row && !row.disabled) {
    AR.pick = arRows().find(r => r.slug === row.dataset.slug) || null;
    renderAddRepo();
    return;
  }
  if (e.target.closest("#argo")) runAddRepo();
});
// Typing is kept in AR and only the parts that depend on it redrawn, so a field keeps its focus.
arEl.addEventListener("input", e => {
  const el = e.target;
  if (el.id === "arq") { AR.query = el.value; redrawArKeeping(el); return; }
  if (el.id === "arname") AR.create.name = el.value;
  else if (el.id === "arowner") AR.create.owner = el.value;
  else if (el.id === "arpaste") AR.paste = el.value;
  else if (el.id === "arboxname") AR.box = el.value;
  else if (el.id === "arbranch") AR.branch = el.value;
  else return;
  redrawArKeeping(el);
});
function redrawArKeeping(el) {
  const id = el.id, at = el.selectionStart;
  renderAddRepo();
  const again = document.getElementById(id);
  if (again) { again.focus(); try { again.setSelectionRange(at, at); } catch { /* a checkbox */ } }
}
arEl.addEventListener("change", e => {
  if (e.target.id === "aras") { AR.identity = e.target.value; AR.pick = null; AR.listingFor = ""; renderAddRepo(); loadArListing(); }
  else if (e.target.id === "arprivate") { AR.create.private = e.target.checked; renderAddRepo(); }
});
document.addEventListener("keydown", e => {
  if (AR.open && e.key === "Escape") { e.preventDefault(); closeAddRepo(); }
});
