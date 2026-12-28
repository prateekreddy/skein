// ---------- adding a repo: a dialog over the app (SKEIN-1603, screen 5) ----------
//
// Pick a repo one of your GitHub identities can reach (`GET /api/github/repos?identity=`), or make a
// new one there (`POST /api/github/repos`), or paste a URL. Then the existing add,
// `POST /api/repos`, with the identity and the stored token that reached it reused by id, and the
// first box made with the existing create, `POST /api/boxes/<box>/create`, followed to its end through
// its act (`GET /api/acts/<id>`, asked again when the event stream names it, `arActEnded`). Each
// step is drawn as it happens (cockpit/src/addrepo.mjs's `addRepoSteps`); a step that fails says
// why, and Carry on carries on from that step, so a repo
// already added is not cloned twice.
//
// Or a repo that lives only on this machine (SKEIN-1660): named here, started empty, from a folder
// picked on this computer, or as a one-time copy of a git repo. The folder's files go up one a
// request (`POST /api/repo-folders/<ticket>`) before the same `POST /api/repos`, which then
// carries `local` in place of a source and no identity: such a repo has no GitHub side.
const AR = {
  open: false, mode: "github", ids: [], identity: "", listing: null, listingFor: "", listErr: "",
  query: "", pick: null, paste: "", create: { owner: "", name: "", private: true },
  called: "",    // Name in skein, or "" for the repo's own
  box: "", branch: "", task: "", at: "", done: [], failed: "", notes: [], busy: false,
  made: null, added: null, boxKey: "", act: "",
  tried: null,   // { key, branch, task } of the box whose start failed here, which Carry on starts again
  local: { name: "", start: "empty", from: "", picked: null, ticket: "", sent: 0, uploaded: false },
};
let arTicket = 0;
const arEl = document.createElement("div");
arEl.id = "addrepo";
arEl.className = "rpover";
arEl.hidden = true;
document.body.appendChild(arEl);

// Everything chosen and typed in the dialog, put back to what a first opening shows.
function arEmpty() {
  Object.assign(AR, {
    mode: "github", query: "", pick: null, paste: "", called: "", box: "", branch: "", task: "", at: "", done: [], failed: "",
    notes: [], busy: false, made: null, added: null, boxKey: "", act: "", tried: null, create: { owner: "", name: "", private: true },
    local: { name: "", start: "empty", from: "", picked: null, ticket: "", sent: 0, uploaded: false },
  });
  FORM_WORDS.delete("addrepo");
}
// What is typed in the dialog, kept over a reload for its next opening (typed.js). A pasted address
// goes with it only where it can hold no credential.
function arKeep() {
  const { mode, called, box, branch, task, create, local } = AR;
  FORM_WORDS.set("addrepo", {
    mode, called, box, branch, task, paste: keptAddress(AR.paste),
    create: { owner: create.owner, name: create.name, private: create.private },
    local: { name: local.name, start: local.start, from: keptAddress(local.from) },
  });
}
{
  const { create, local, ...rest } = FORM_WORDS.get("addrepo") || {};
  Object.assign(AR, rest);
  Object.assign(AR.create, create);
  Object.assign(AR.local, local);
}
// `mode` is the way to add it that the opener asks for; without one, the dialog opens on the last
// one chosen, with what was typed when it was closed.
async function openAddRepo(mode = "") {
  if (mode) AR.mode = mode;
  AR.open = true;
  AR.listingFor = "";     // asked again each opening: a repo may have been made on GitHub since
  arEl.hidden = false;
  renderAddRepo();
  try {
    const grants = await readJson("/api/fleet/git-grants");
    AR.ids = addRepoIdentities(grants);
    AR.idsUnread = idnUnread(grants);
  } catch { AR.ids = []; AR.idsUnread = ""; }
  if (!AR.ids.some(i => i.id === AR.identity)) AR.identity = (AR.ids.find(i => i.canList) || AR.ids[0] || {}).id || "";
  renderAddRepo();
  loadArListing();
}
// A folder sent, or part-sent, that no repo was made from: forgotten by the server at once rather
// than a day later (SKEIN-1690). The server keeps it while an add reads it and says so; that
// refusal is not shown, since the 24-hour sweep still removes it.
function arForgetFolder() {
  const ticket = AR.local.ticket;
  if (!ticket || AR.added) return;
  Object.assign(AR.local, { ticket: "", sent: 0, uploaded: false });
  fetch(`/api/repo-folders/${encodeURIComponent(ticket)}`, { method: "DELETE" }).catch(() => {});
}
// Escape, a click outside, a phone's Back and × keep what was typed for the next opening, as a page
// left half filled does. Cancel (`drop`) empties it, and so does a repo added.
function closeAddRepo(drop = false) {
  if (AR.busy) return;
  arForgetFolder();
  // What an add ended with (an SSH origin pushed over HTTPS, the token it used, a master copy kept
  // from before) outlives the dialog as a notice, which stays until it is closed (SKEIN-1771): the
  // dialog closes itself once the first box starts, before anyone could read it there.
  if (AR.added) for (const n of AR.notes) notice(`${AR.added.id}: ${n}`);
  if (drop || AR.added) arEmpty();
  Object.assign(AR, { notes: [], open: false, at: "", failed: "", done: [] });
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
    const listing = await ask(`/api/github/repos?identity=${encodeURIComponent(id)}`);
    if (ticket === arTicket) AR.listing = listing;
  } catch (e) {
    if (ticket === arTicket) { AR.listErr = e.message; AR.listing = { repos: [], notes: [] }; }
  }
  if (ticket === arTicket) renderAddRepo();
}
// The repository made on GitHub for the choice on screen, when a step after the make failed: only
// while "New on GitHub" still names that one. Any other choice is added as itself.
const arMadeKey = () => JSON.stringify([AR.create.owner.trim() || AR.identity, AR.create.name.trim()]);
const arMade = () => AR.mode === "create" && AR.made && AR.made.key === arMadeKey() ? AR.made : null;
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
    return p.problem ? null : { slug: addRepoSlugOf(p.source) || p.source, source: p.source, push: addRepoPastedPush(p.source, arIdentity()) };
  }
  const l = arLocalTarget();
  return l.problem ? null : { slug: l.name, local: l, push: true };
}
// The local choice as it stands: what it would add, or why Add is off.
const arLocalTarget = () => addRepoLocalTarget({
  name: AR.local.name, start: AR.local.start, from: AR.local.from, files: AR.local.picked ? AR.local.picked.files.length : 0,
  tooBig: addRepoFolderProblem(AR.local.picked),
});

// Why what is chosen cannot have the name it would get in skein, or "". A repo that lives only on this
// machine is named by its own field.
function arCalledProblem(t) {
  return t && !t.local && !AR.added ? addRepoIdProblem({ name: AR.called, source: t.source || t.slug, slug: t.slug, repos: NX.repoSlugs }) : "";
}
// What is being added was chosen again, so what stopped the last choice is not said of this one. The
// first box's name, branch and task are not that choice: they are what a failed start is carried on with.
function arChosen() {
  if (AR.busy || AR.added) return;
  AR.at = ""; AR.failed = "";
}

function arRows() {
  const added = NX.repoSlugs.map(r => r.slug);
  return addRepoRows(AR.listing, added, AR.query, Date.now());
}
// A step's note. A refusal that ends with an indented line gives a command there, drawn to be copied.
function arNote(note) {
  const [said, command] = String(note || "").split("\n    ");
  return esc(said) + (command ? repoCommand("arcommand", command) : "");
}
function renderAddRepo() {
  if (!AR.open) return;
  arKeep();
  const ident = arIdentity();
  // What is being added, or already is, is not chosen again.
  const locked = AR.busy || AR.added ? " disabled" : "";
  const seg = [["github", "From GitHub"], ["create", "New on GitHub"], ["paste", "Paste a URL"], ["local", "On this machine only"]]
    .map(([k, t]) => `<button type="button" data-armode="${k}" aria-pressed="${AR.mode === k}"${locked}>${t}</button>`).join("");
  const asMenu = AR.ids.length
    ? `<select id="aras" aria-label="The identity to add it as"${locked}>${AR.ids.map(i => `<option value="${esc(i.id)}"${i.id === AR.identity ? " selected" : ""}>${esc(i.label)}${i.login ? ` (${esc(i.login)})` : ""} · ${esc(i.holds)}</option>`).join("")}</select>`
    : AR.idsUnread ? `<span class="rphint bad" id="arunread">${esc(AR.idsUnread)}</span>`
    : `<span class="dim">No GitHub identity yet: add one, with a token or the App, under Settings → GitHub identities.</span>`;
  let body = "";
  if (AR.mode === "github") {
    const rows = arRows();
    body += `<div class="arline"><span class="dim">As</span>${asMenu}<input type="search" id="arq" value="${esc(AR.query)}" placeholder="Search the repos this identity can reach" autocomplete="off" spellcheck="false" aria-label="Search repos"></div>`;
    body += `<div class="arlist" id="arlist">`;
    if (!AR.identity) body += `<div class="note">Choose an identity to list what it can reach.</div>`;
    else if (!AR.listing) body += `<div class="note">asking GitHub what ${esc(ident ? ident.label : AR.identity)} can reach…</div>`;
    else {
      body += rows.length ? rows.map(r => `<button type="button" class="arrow${AR.pick && AR.pick.slug === r.slug ? " on" : ""}" data-slug="${esc(r.slug)}"${r.pickable && !locked ? "" : " disabled"}>`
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
    body += `<div class="arfields"><label>Owner<input type="text" id="arowner" value="${esc(AR.create.owner)}" placeholder="${esc((ident && ident.login) || "your account")}" spellcheck="false"${locked}></label>`
      + `<label>Name<input type="text" id="arname" value="${esc(AR.create.name)}" placeholder="new-repo" spellcheck="false"${locked}></label>`
      + `<label class="archeck"><input type="checkbox" id="arprivate"${AR.create.private ? " checked" : ""}${locked}> Private</label></div>`
      + (prob ? `<div class="rpsaid bad">${esc(prob)}</div>` : "")
      + `<div class="dim">It is made with a first commit, so its first box has a branch to start on. Leave Owner empty for ${esc((ident && ident.login) || "the identity's own account")}; name an organisation to make it there.</div>`;
  } else if (AR.mode === "paste") {
    const p = AR.paste ? addRepoPasted(AR.paste) : { problem: "" };
    body += `<div class="arline"><span class="dim">As</span>${asMenu}</div>`;
    body += `<div class="arfields"><label class="arwide">Git URL<input type="text" id="arpaste" value="${esc(AR.paste)}" placeholder="https://github.com/owner/repo or git@…" spellcheck="false"${locked}></label></div>`
      + (p.problem ? `<div class="rpsaid bad" id="arpasteprob">${esc(p.problem)}</div>` : "")
      + `<div class="dim">A repo that is not on GitHub can be added: its boxes commit, and skein gives them nothing to push with.</div>`;
  } else {
    const L = AR.local;
    const lt = arLocalTarget();
    const how = ADD_REPO_LOCAL_STARTS.find(x => x.key === L.start) || ADD_REPO_LOCAL_STARTS[0];
    body += `<div class="note" id="arlocal">Kept on this machine and nowhere else. Git still tracks every change: its boxes clone from a master copy skein keeps and push to it. They get no GitHub token until you give it a GitHub identity on its page, once it is added.</div>`
      + `<div class="arfields"><label>Name<input type="text" id="arlname" value="${esc(L.name)}" placeholder="my-project" spellcheck="false"${locked}></label></div>`
      + `<div class="arline"><span class="dim">Starts</span><span class="seg" id="arstart" role="group" aria-label="What it starts from">`
      + ADD_REPO_LOCAL_STARTS.map(x => `<button type="button" data-arstart="${x.key}" aria-pressed="${L.start === x.key}"${locked}>${x.label}</button>`).join("") + `</span></div>`;
    if (L.start === "folder") {
      body += `<div class="arline"><button type="button" class="btn" id="arfolderbtn"${locked}>Choose a folder…</button>`
        + `<input type="file" id="arfolder" webkitdirectory multiple hidden${locked}>`
        + `<span class="dim" id="arfoldersays">${esc(addRepoFolderSays(L.picked))}</span></div>`;
      // Said under the folder itself, name or no name: it is the folder that has to change.
      const big = addRepoFolderProblem(L.picked);
      if (big) body += `<div class="rpsaid bad" id="arfolderbig">${esc(big)}</div>`;
    } else if (L.start === "copy") {
      body += `<div class="arfields"><label class="arwide">Git URL to copy once<input type="text" id="arcopy" value="${esc(L.from)}" placeholder="https://github.com/owner/repo or git@…" spellcheck="false"${locked}></label></div>`;
    }
    body += `<div class="dim" id="arstartsays">${esc(how.says)}</div>`
      + ((L.name || L.from) && lt.problem && lt.problem !== addRepoFolderProblem(L.picked) ? `<div class="rpsaid bad" id="arlocalprob">${esc(lt.problem)}</div>` : "");
  }
  const t = arTarget();
  const boxProblem = addRepoBoxNameProblem(AR.box);
  const calledProblem = arCalledProblem(t);
  if (AR.mode !== "local") {
    body += `<div class="arfields"><label>Name in skein<input type="text" id="arcalled" value="${esc(AR.called)}" placeholder="${esc((t && addRepoIdOf(t.source || t.slug)) || "its own name")}" autocomplete="off" spellcheck="false"${locked}></label></div>`
      + (calledProblem ? `<div class="rpsaid bad" id="arcalledprob">${esc(calledProblem)}</div>` : "");
  }
  body += `<div class="arbox"><span class="lab">First box</span><div class="arfields">`
    + `<label>Name<input type="text" id="arboxname" value="${esc(AR.box)}" placeholder="chosen for you" spellcheck="false"></label>`
    + `<label>Branches from<input type="text" id="arbranch" value="${esc(AR.branch)}" placeholder="its default branch" spellcheck="false"></label>`
    // The owner's words, sent as they are: the server makes them the agent's first prompt (SKEIN-1675).
    + (boxProblem ? `<div class="rpsaid bad arwide" id="arboxprob">${esc(boxProblem)}</div>` : "")
    + `<label class="arwide">First task<textarea id="artask" rows="2" maxlength="${ADD_REPO_FIRST_TASK_MAX}" placeholder="What the agent starts on. Leave empty to start it idle." spellcheck="true">${esc(AR.task)}</textarea></label></div></div>`;
  const local = AR.mode === "local";
  const sending = local && AR.local.picked && AR.at === "upload" ? `${AR.local.sent} of ${AR.local.picked.files.length} files sent` : "";
  const steps = addRepoSteps({
    create: !!(t && t.create), local: local ? AR.local.start : "", slug: t ? t.slug : (local ? AR.local.name.trim() : ""),
    identity: !local && ident ? ident.label : "", box: AR.box || AR.boxKey, branch: AR.branch, at: AR.at, done: arMade() ? [...AR.done, "create"] : AR.done, failed: AR.failed, sent: sending,
  });
  const side = `<aside class="arside"><span class="lab">What happens when you add it</span>`
    + steps.map((s, i) => `<div class="arstep ${s.state}" data-step="${s.key}"><span class="arsn">${s.state === "done" ? "✓" : s.state === "failed" ? "!" : i + 1}</span>`
      + `<span class="arst"><span>${esc(s.title)}</span><span class="dim">${arNote(s.note)}</span></span></div>`).join("")
    + AR.notes.map(n => `<div class="note arnote">${esc(n)}</div>`).join("")
    + `<span class="dim">If a step fails it says why, and Add carries on from that step.</span></aside>`;
  const summary = addRepoSummary({ slug: t ? t.slug : "", identity: ident ? ident.label : "", push: t ? t.push : true, box: AR.box, branch: AR.branch, local });
  const label = AR.failed ? "Carry on" : AR.busy ? "Adding…" : "Add repo and start box";
  // Through the page's one redraw (redraw.js): a field being typed in, and the folder input a picker
  // may be open on, stay the same elements through it.
  redraw(arEl, `<div class="rpcard arcard" role="dialog" aria-label="Add a repo">`
    + `<div class="rpchead"><h2>Add a repo</h2><span class="grow"></span><span class="seg" id="arseg" role="group" aria-label="Where it comes from">${seg}</span>`
    + `<button type="button" class="btn quiet" data-ar="close" aria-label="Close"${AR.busy ? " disabled" : ""}>×</button></div>`
    + `<div class="arbody"><div class="armain">${body}</div>${side}</div>`
    + `<div class="rpcfoot"><span class="mono" id="arsummary">${esc(summary)}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" data-ar="close" data-drop${AR.busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" id="argo"${t && !boxProblem && !calledProblem && !AR.busy ? "" : " disabled"}>${label}</button></div></div>`);
}

// ---------- the add, a step at a time ----------
const arFail = (step, why) => { AR.at = step; AR.failed = why; };
async function runAddRepo() {
  const t = arTarget();
  if (!t || AR.busy || addRepoBoxNameProblem(AR.box) || arCalledProblem(t)) return;
  AR.busy = true; AR.failed = "";
  // The method is written at each call, where the route check can read it
  // (`tools/route-check.py`); this is the rest of a JSON post.
  const json = body => ({ json: body });
  try {
    let pick = t;
    if (t.create && !arMade()) {
      AR.at = "create"; renderAddRepo();
      const key = arMadeKey();
      try {
        const made = await ask("/api/github/repos", { method: "POST", ...json({
          identity: AR.identity, owner: AR.create.owner.trim(), name: AR.create.name.trim(), private: AR.create.private,
          ...(AR.called.trim() ? { id: AR.called.trim() } : {}),
        }) });
        AR.made = { ...made, key };
      } catch (e) { arFail("create", e.message); return; }
    }
    const made = arMade();
    if (made) pick = { slug: made.slug, source: made.clone_url, credential: made.credential };
    // A folder goes up first, a file a request, under a ticket of this dialog's own. Carrying on
    // after a failure sends only what has not gone: `sent` counts the files that arrived.
    if (t.local && t.local.start === "folder" && !AR.added && !AR.local.uploaded) {
      const L = AR.local;
      if (!L.ticket) L.ticket = `f${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
      AR.at = "upload"; renderAddRepo();
      for (; L.sent < L.picked.files.length; L.sent += 1) {
        const f = L.picked.files[L.sent];
        try {
          await ask(`/api/repo-folders/${encodeURIComponent(L.ticket)}`, {
            method: "POST", headers: { "x-skein-name": encodeURIComponent(f.rel), "Content-Type": "application/octet-stream" }, body: f.file,
          });
        } catch (e) { arFail("upload", `${f.rel}: ${e.message}`); return; }
        if (L.sent % 10 === 0) renderAddRepo();
      }
      L.uploaded = true;
      AR.done.push("upload");
    }
    if (!AR.added) {
      AR.at = "clone"; renderAddRepo();
      try {
        const body = t.local ? addRepoLocalBody(t.local, AR.local.ticket) : addRepoBody(pick, AR.identity, AR.called);
        const res = await ask("/api/repos", { method: "POST", ...json(body) });
        AR.added = res.repo || res;
        AR.notes = [res.token_note, res.kept].filter(Boolean);
      } catch (e) { arFail("clone", e.message); return; }
      AR.done.push("clone");
      loadRepos();
    }
    const id = AR.added.id;
    if (!AR.act) {
      AR.at = "box"; renderAddRepo();
      try {
        const branch = AR.branch.trim(), task = AR.task.trim(), tried = AR.tried;
        let key = AR.box.trim() ? `${id}-${AR.box.trim()}` : (tried || {}).key || "";
        if (!key) key = (await ask(`/api/repos/${encodeURIComponent(id)}/box-name`)).box;
        AR.boxKey = key;
        // A start that failed left its box on record, which refuses a second create of the name: the
        // one asked for already is started again (`fleet::admit_again`).
        const again = tried && tried.key === key && tried.branch === branch && tried.task === task;
        const body = again ? { repo: id, again: true } : { repo: id };
        if (branch && !again) body.branch = branch;
        if (task && !again) body.task = task;
        AR.tried = null;
        AR.act = (await ask(`/api/boxes/${encodeURIComponent(key)}/create`, { method: "POST", ...json(body) })).id;
        AR.tried = { key, branch, task };
      } catch (e) { arFail("box", `${e.message}. The repo is added; name the box differently and carry on, or close and make one from the repo's page.`); return; }
      AR.done.push("box");
    }
    AR.at = "agent"; renderAddRepo();
    // The create's act: followed until it ends. Its exit code is the answer; its last line, the why.
    let look;
    try { look = await arActEnded(AR.act); }
    catch (e) {
      // skein keeps its acts in memory: one it no longer knows ended with a restart of skein.
      if (e.status === 404) { AR.act = ""; AR.done = AR.done.filter(d => d !== "box"); }
      arFail("agent", `skein stopped answering about the start (${e.message}). The box may still be starting: open it from the rail.`);
      return;
    }
    if (!look) return;
    if (look.code !== 0) {
      const last = String(look.output || "").trim().split("\n").filter(Boolean).pop() || `it ended with code ${look.code}`;
      AR.act = "";
      AR.done = AR.done.filter(d => d !== "box");
      arFail("agent", `The box did not start: ${last}`);
      return;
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

// Act `id` once it has ended, or null if the dialog closed first. Asked again when the stream says
// it ended (`stale /api/acts/<id>`, SKEIN-1938), where it was asked every second; the wait is made
// before the ask, so an end between the two is still heard, and a stream that opens again asks too.
async function arActEnded(id) {
  for (;;) {
    const route = `/api/acts/${encodeURIComponent(id)}`;
    const moved = nxStaleWait(route);
    let look;
    try { look = await ask(route); } catch (e) { moved.drop(); throw e; }
    if (look.state === "ended") { moved.drop(); return look; }
    await moved;
    if (!AR.open) return null;
  }
}

arEl.addEventListener("click", e => {
  // A click on the backdrop, and Escape, are the dialog layer's (dialog.js).
  const close = e.target.closest('[data-ar="close"]');
  if (close) { closeAddRepo(close.dataset.drop !== undefined); return; }
  const mode = e.target.closest("[data-armode]");
  if (mode && !AR.busy && !AR.added) { AR.mode = mode.dataset.armode; arChosen(); renderAddRepo(); return; }
  if (e.target.closest("#arfolderbtn")) { const pick = document.getElementById("arfolder"); if (pick) pick.click(); return; }
  const start = e.target.closest("[data-arstart]");
  if (start && !AR.busy && !AR.added) { AR.local.start = start.dataset.arstart; arChosen(); renderAddRepo(); return; }
  const row = e.target.closest("[data-slug]");
  if (row && !row.disabled) {
    AR.pick = arRows().find(r => r.slug === row.dataset.slug) || null;
    arChosen();
    renderAddRepo();
    return;
  }
  if (e.target.closest("#argo")) runAddRepo();
});
// Enter in a field of one line presses Add. The search is not one: what it finds is still to be picked.
arEl.addEventListener("keydown", e => {
  if (e.key !== "Enter" || e.isComposing || !e.target.matches("input[type=text]")) return;
  e.preventDefault();
  document.getElementById("argo").click();
});
// Typing is kept in AR and the dialog redrawn from it; `redraw` keeps the field being typed in.
arEl.addEventListener("input", e => {
  const el = e.target;
  if (el.id === "arq") { AR.query = el.value; renderAddRepo(); return; }
  if (["arname", "arowner", "arpaste", "arlname", "arcopy", "arcalled"].includes(el.id)) arChosen();
  if (el.id === "arname") AR.create.name = el.value;
  else if (el.id === "arowner") AR.create.owner = el.value;
  else if (el.id === "arpaste") AR.paste = el.value;
  else if (el.id === "arlname") AR.local.name = el.value;
  else if (el.id === "arcopy") AR.local.from = el.value;
  else if (el.id === "arcalled") AR.called = el.value;
  else if (el.id === "arboxname") AR.box = el.value;
  else if (el.id === "arbranch") AR.branch = el.value;
  else if (el.id === "artask") AR.task = el.value;
  else return;
  renderAddRepo();
});
arEl.addEventListener("change", e => {
  if (e.target.id === "aras") { AR.identity = e.target.value; AR.pick = null; AR.listingFor = ""; arChosen(); renderAddRepo(); loadArListing(); }
  else if (e.target.id === "arprivate") { AR.create.private = e.target.checked; arChosen(); renderAddRepo(); }
  // A folder picked: what will be sent, and a new ticket, since it may not be the folder sent before.
  else if (e.target.id === "arfolder") {
    arForgetFolder();
    Object.assign(AR.local, { picked: addRepoFolderFiles(e.target.files), ticket: "", sent: 0, uploaded: false });
    AR.done = AR.done.filter(d => d !== "upload");
    arChosen();
    // The files are taken, and the input emptied: `redraw` keeps a file input rather than drawing
    // a new empty one, and the same folder chosen again must still be a change.
    e.target.value = "";
    renderAddRepo();
  }
});
