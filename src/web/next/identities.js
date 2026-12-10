// ---------- Settings → GitHub identities (screen 6, SKEIN-1602) ----------
//
// Every identity on one line, one open at a time, with a filter. The open one shows each of its
// credentials: what state it is in, and for a token the repos it is ticked for, searchable and a
// page at a time. A token is added, replaced (its ticks stay) and removed here, and Remove first
// lists the boxes that would lose push access. Beside them: which identity each repo uses, and the
// write access a box was given for a while. What each line says is cockpit/src/identities.mjs; this
// asks and draws.
//
// The routes are the existing ones: `GET /api/fleet/git-grants` for the identities, their
// credentials and the grants; `GET /api/github/repos?identity=` for what an identity reaches on
// GitHub; `POST /api/fleet/git-credentials` to add a token, to replace one, and to change its ticks;
// `DELETE /api/fleet/git-credentials/<id>`; `POST /api/fleet/git-probe` for "Check all now";
// `DELETE /api/fleet/git-grants/<box>/<repo>`; and `GET /api/health` for the expiry reading.
//
// A token is typed into a password field and read from it when the request is made. It is never
// put in `IDS`, in the page's HTML, or in anything said back.
//
// Not here, for want of a route: making or renaming an identity and changing its committer, a
// GitHub App added from this page, and a repo moved to another identity.
const IDS = {
  grants: null, repos: [], health: null, error: "", asked: false,
  open: "", filter: "", listing: {}, listErr: {},
  q: {}, page: {},  // each token's own search and page, by credential id
  form: null,       // { kind: "replace" | "remove" | "add", cred, repos: [] }
  said: {},         // by credential id, and "top" for the page: { text, tone }
  busy: "", probe: null, probing: false,
};
const idsEl = document.getElementById("identities");
let idsTicket = 0;
let idsFormDrawn = "";

// Which of Settings' pages is on screen. `go("settings")` comes here.
function showSetting(which) {
  if (which) NX.setting = which;
  const on = NX.setting === "identities" ? "identities" : "cost";
  for (const b of document.querySelectorAll(".setnav [data-setting]")) {
    b.classList.toggle("on", b.dataset.setting === on);
    if (b.dataset.setting === on) b.setAttribute("aria-current", "page"); else b.removeAttribute("aria-current");
  }
  document.getElementById("cost").hidden = on !== "cost";
  idsEl.hidden = on !== "identities";
  if (NX.place !== "settings") return;
  if (on === "cost") renderCost();
  else { drawIds(); loadIds(); }
  saveView();
}

async function loadIds() {
  const ticket = ++idsTicket;
  try {
    const [grants, repos] = await Promise.all([readJson("/api/fleet/git-grants"), readJson("/api/repos")]);
    if (ticket !== idsTicket) return;
    if (!grants) throw new Error("the server did not answer");
    IDS.grants = grants;
    IDS.repos = Array.isArray(repos) ? repos : [];
    IDS.error = "";
  } catch (e) {
    if (ticket !== idsTicket) return;
    IDS.error = `skein could not read your GitHub identities: ${e.message}`;
  }
  IDS.asked = true;
  drawIds();
  if (IDS.open) loadIdsListing(IDS.open);
  readJson("/api/health").then(h => { if (h) { IDS.health = h; drawIds(); } }).catch(() => { /* the line stays empty */ });
}
// What the open identity reaches on GitHub, asked once per opening: it is a round trip per page
// per credential.
async function loadIdsListing(id, again) {
  if (!again && id in IDS.listing) return;
  IDS.listing[id] = null;
  delete IDS.listErr[id];
  drawIds();
  try {
    const r = await fetch(`/api/github/repos?identity=${encodeURIComponent(id)}`);
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    IDS.listing[id] = await r.json();
  } catch (e) {
    IDS.listing[id] = { repos: [], notes: [], cut: false };
    IDS.listErr[id] = e.message;
  }
  drawIds();
}
const idsIdentity = id => ((IDS.grants && IDS.grants.identities) || []).find(i => i.id === id) || null;
const idsDetail = id => ((IDS.grants && IDS.grants.credentials) || []).find(c => c.id === id) || null;
const idsCred = id => { const i = idsIdentity(IDS.open); return (i && (i.credentials || []).find(c => c.id === id)) || null; };

const idsSaid = key => {
  const s = IDS.said[key];
  return `<div class="idsaid${s && s.tone ? ` ${s.tone}` : ""}" data-said="${esc(key)}" aria-live="polite">${esc((s && s.text) || "")}</div>`;
};
function idsForm(c) {
  const f = IDS.form;
  if (!f || f.cred !== c.id) return "";
  const busy = IDS.busy === c.id;
  if (f.kind === "replace") {
    return `<div class="idform" data-form="replace"><label>The new token<input type="password" id="idstoken" autocomplete="off" spellcheck="false" aria-label="The new token"></label>`
      + `<span class="dim">GitHub is asked whether it can push to every repo ticked here before it is stored. Refused, nothing changes and the token before it goes on working.</span>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
      + `<button type="button" class="btn primary" data-ids="replace-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : "Store it"}</button></div></div>`;
  }
  if (f.kind === "remove") {
    const r = idnRemoval(idsCred(c.id) || { id: c.id, repos: [] }, idsIdentity(IDS.open), IDS.repos, NX.boxes);
    return `<div class="idform" data-form="remove"><div id="idsrmsays">${esc(r.says)}</div>`
      + (r.lines.length ? `<div class="idlose">${r.lines.map(l => `<div class="idlrow" data-lose="${esc(l.box)}"><span class="mono">${esc(l.box)}</span><span class="mono dim">${esc(l.slug)}</span></div>`).join("")}</div>` : "")
      + r.notes.map(n => `<span class="dim">${esc(n)}</span>`).join("")
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Keep it</button>`
      + `<button type="button" class="btn danger" data-ids="remove-go"${busy ? " disabled" : ""}>${busy ? "Taking it back from the boxes…" : esc(r.button)}</button></div></div>`;
  }
  return "";
}
function idsTicks(c) {
  const listing = IDS.listing[IDS.open];
  const t = idnTicks(c, idsDetail(c.id), listing, IDS.repos, NX.boxes, IDS.q[c.id], IDS.page[c.id]);
  const notes = [
    listing === null ? "Asking GitHub what this identity reaches…" : "",
    IDS.listErr[IDS.open] ? `GitHub could not be asked what it reaches, so only what is ticked is listed: ${idnRefusal(IDS.listErr[IDS.open])}` : "",
    ...((listing && listing.notes) || []),
    listing && listing.cut ? "GitHub lists more than the 300 most recently pushed, and the rest are not shown here." : "",
  ].filter(Boolean);
  return `<div class="idticks" data-ticks="${esc(c.id)}"><div class="idtline"><input type="search" id="idsq-${esc(c.id)}" data-q="${esc(c.id)}" value="${esc(IDS.q[c.id] || "")}" placeholder="Search this token's repos" autocomplete="off" spellcheck="false" aria-label="Search this token's repos">`
    + `<span class="dim">Replacing keeps these ticks. Removing first lists the boxes that would lose push access.</span></div>`
    + `<div class="idgrid">${t.rows.map(r => `<label class="idtick${r.can ? "" : " off"}"><input type="checkbox" data-tick="${esc(r.slug)}"${r.on ? " checked" : ""}${r.can && IDS.busy !== c.id ? "" : " disabled"}>`
      + `<span class="mono idslug">${esc(r.slug)}</span><span class="idnote">${esc(r.note)}</span></label>`).join("")
      || `<div class="dim">${IDS.q[c.id] ? "No repo matches." : "Nothing is ticked and GitHub lists nothing it reaches."}</div>`}</div>`
    + (t.pages > 1 ? `<div class="idpager"><button type="button" class="btn quiet" data-ids="page" data-cred="${esc(c.id)}" data-to="${t.page - 1}" aria-label="Earlier repos"${t.page ? "" : " disabled"}>‹</button>`
      + `<span class="dim idpg">Page ${t.page + 1} of ${t.pages} · ${t.total} repos</span>`
      + `<button type="button" class="btn quiet" data-ids="page" data-cred="${esc(c.id)}" data-to="${t.page + 1}" aria-label="Later repos"${t.page + 1 < t.pages ? "" : " disabled"}>›</button></div>` : "")
    + notes.map(n => `<div class="dim idlnote">${esc(n)}</div>`).join("") + `</div>`;
}
function idsAddForm(row) {
  const f = IDS.form;
  if (!f || f.kind !== "add") return "";
  const can = idnAddable(row.id, IDS.repos);
  const busy = IDS.busy === "add";
  if (!can.length) {
    return `<div class="idform" data-form="add"><span id="idsaddnone">No repo uses ${esc(row.name)} yet, and skein files a new token under the identity of the repo it is ticked for. Add a repo as ${esc(row.name)} first, then add the token here.</span>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel">Close</button></div></div>`;
  }
  return `<div class="idform" data-form="add"><div class="idfields"><label>Name it<input type="text" id="idslabel" placeholder="work-pat" autocomplete="off" spellcheck="false" aria-label="A name for the token"></label>`
    + `<label>Token<input type="password" id="idstoken" autocomplete="off" spellcheck="false" aria-label="The token"></label></div>`
    + `<span class="dim">Tick the repos skein may use it for. GitHub is asked whether it can push to each before it is stored.</span>`
    + `<div class="idgrid">${can.map(s => `<label class="idtick"><input type="checkbox" data-addrepo="${esc(s)}"${f.repos.includes(s) ? " checked" : ""}><span class="mono idslug">${esc(s)}</span></label>`).join("")}</div>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="add-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : "Add token"}</button></div></div>`;
}

function drawIds() {
  if (!idsEl || NX.setting !== "identities") return;
  // What is being typed survives a redraw: each field's value and the caret, by id. A token passes
  // through this function's own variables and nowhere else.
  // Only while the same form stays open: a field of one token's form is never carried into another's.
  const formKey = IDS.form ? `${IDS.open}:${IDS.form.kind}:${IDS.form.cred}` : "";
  const typed = formKey && formKey === idsFormDrawn
    ? [...idsEl.querySelectorAll(".idform input[id]")].filter(i => i.type !== "checkbox").map(i => ({ id: i.id, value: i.value })) : [];
  idsFormDrawn = formKey;
  const focus = document.activeElement && idsEl.contains(document.activeElement) ? document.activeElement.id : "";
  const caret = focus ? (() => { try { return document.activeElement.selectionStart; } catch { return null; } })() : null;

  const rows = idnRows(IDS.grants, IDS.repos, IDS.filter);
  const n = ((IDS.grants && IDS.grants.identities) || []).length;
  const exp = idnExpiry(IDS.health);
  let html = `<div class="phead"><h1>GitHub identities</h1><span class="dim" id="idssub">${IDS.grants ? `${n} identit${n === 1 ? "y" : "ies"}. ` : ""}A box acts as exactly one. Tokens are entered only here.</span>`
    + `<span class="pgrow"></span><input type="search" id="idsfilter" value="${esc(IDS.filter)}" placeholder="Filter identities" autocomplete="off" spellcheck="false" aria-label="Filter identities">`
    + `<button type="button" class="btn" id="idscheck"${IDS.probing ? " disabled" : ""}>${IDS.probing ? "Asking GitHub…" : "Check all now"}</button></div>`;
  if (IDS.error) html += `<div class="note iderr" id="idserr">${esc(IDS.error)}</div>`;
  if (exp.text) html += `<div class="idbanner ${exp.tone}" id="idsexpiry">${esc(exp.text)}</div>`;
  if (IDS.probe) html += `<div class="idbanner ${IDS.probe.tone}" id="idsprobe"><div>${esc(IDS.probe.text)}</div>${IDS.probe.lines.map(l => `<div class="mono">${esc(l)}</div>`).join("")}</div>`;
  html += idsSaid("top");
  html += `<div class="idwrap"><div class="idmain" id="idslist">`;
  if (!IDS.grants) html += `<div class="note">${IDS.asked ? "" : "Reading your GitHub identities…"}</div>`;
  else if (!n) html += `<div class="note" id="idsnone">skein holds no GitHub identity yet. The first is made when a token is stored for a repo, which today is done on <a href="/">the current cockpit</a>.</div>`;
  else if (!rows.length) html += `<div class="note">No identity matches.</div>`;
  for (const r of rows) {
    const open = r.id === IDS.open;
    html += `<button type="button" class="idrow${open ? " on" : ""}" data-identity="${esc(r.id)}" aria-expanded="${open}"><span class="idar">${open ? "▾" : "▸"}</span>`
      + `<span class="mono idname">${esc(r.name)}</span><span class="idwho">${esc(open ? `commits as ${r.who} · ${r.used}` : r.who)}</span>`
      + (open ? "" : `<span class="idholds">${esc(r.holds)}</span><span class="idused">${esc(r.used)}</span>`)
      + `<span class="idstate ${r.tone}">${esc(r.state)}</span></button>`;
    if (!open) continue;
    html += `<div class="idopen" data-open="${esc(r.id)}"><div class="idacts idhead"><span class="dim">${r.login ? `Answers on GitHub as ${esc(r.login)}.` : "skein has not been able to ask GitHub which account it is."}</span><span class="pgrow"></span>`
      + `<button type="button" class="btn" data-ids="add">Add a token</button></div>${idsAddForm(r)}${idsSaid("add")}`;
    if (!r.creds.length) html += `<div class="note">It holds no credential, so its repos' boxes cannot push.</div>`;
    for (const c of r.creds) {
      html += `<div class="idcred" data-cred="${esc(c.id)}"><div class="idcl"><span class="idct">${esc(c.title)}</span><span class="idstate ${c.tone}">${esc(c.state)}</span><span class="pgrow"></span>`
        + (c.token ? `<button type="button" class="btn" data-ids="replace" data-cred="${esc(c.id)}">Replace token</button><button type="button" class="btn danger" data-ids="remove" data-cred="${esc(c.id)}">Remove</button>` : "")
        + `</div><span class="idsays">${esc(c.says)}</span>${idsForm(c)}${idsSaid(c.id)}`
        + (c.ticks ? idsTicks(idsCred(c.id)) : "") + `</div>`;
    }
    html += `</div>`;
  }
  html += `</div><aside class="idside" aria-label="Which identity each repo uses, and access given for a while">`;
  const uses = idnUses(IDS.repos, IDS.grants);
  html += `<div class="csub"><span class="lab">Which identity each repo uses</span><span class="grow"></span><span class="dim">${uses.length} repo${uses.length === 1 ? "" : "s"}</span></div><div id="idsuses">`
    + (uses.length ? uses.map(u => `<div class="iduse" data-use="${esc(u.repo)}"><span class="idul"><button type="button" class="idur" data-repo="${esc(u.repo)}">${esc(u.repo)}</button><span class="mono idwhoo ${u.tone}">${esc(u.who)}</span></span>`
      + `<span class="dim">${esc(u.why)}</span></div>`).join("") : `<div class="note">No repo is added yet.</div>`) + `</div>`;
  const given = idnGrants(IDS.grants, Date.now());
  html += `<div class="csub"><span class="lab">Access you gave for a while</span></div><div id="idsgrants">`
    + (given.length ? given.map(g => `<div class="iduse" data-grant="${esc(g.box)}"><span class="idul"><span><span class="mono">${esc(g.box)}</span> may push to <span class="mono">${esc(g.repo)}</span></span>`
      + `<span class="pgrow"></span><button type="button" class="btn" data-ids="end" data-box="${esc(g.box)}" data-repo="${esc(g.repo)}">End now</button></span><span class="dim">${esc(g.left)}</span></div>`).join("")
      : `<div class="note">No box has write access to another repo.</div>`) + `</div>`
    + `<div class="idfoot dim">Making or renaming an identity, changing who it commits as, and moving a repo to another identity are not on this page yet.</div></aside></div>`;
  idsEl.innerHTML = html;

  for (const t of typed) { const el = document.getElementById(t.id); if (el) el.value = t.value; }
  if (focus) {
    const el = document.getElementById(focus);
    if (el) { el.focus(); try { if (caret != null) el.setSelectionRange(caret, caret); } catch { /* not a text field */ } }
  }
}

// ---------- the writes ----------
async function idsSend(url, opts) {
  const r = await fetch(url, opts);
  const text = await r.text();
  if (!r.ok) throw new Error(idnRefusal(text.trim() || r.statusText));
  try { return JSON.parse(text); } catch { return null; }
}
async function idsTick(credId, slug, on) {
  const c = idsCred(credId);
  if (!c) return;
  const made = idnTickBody(c, idsDetail(credId), slug, on);
  if (made.problem) { IDS.said[credId] = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = credId;
  IDS.said[credId] = { text: "saving…", tone: "" };
  drawIds();
  try {
    await idsSend("/api/fleet/git-credentials", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(made.body) });
    IDS.said[credId] = { text: on ? `Ticked ${slug}. Its boxes are being given the token.` : `Unticked ${slug}. The token is being taken back from its boxes.`, tone: "ok" };
  } catch (e) {
    IDS.said[credId] = { text: `Not saved: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsReplace(credId) {
  const field = document.getElementById("idstoken");
  if (!field || !field.value.trim()) { IDS.said[credId] = { text: "Paste the new token.", tone: "bad" }; drawIds(); return; }
  IDS.busy = credId;
  delete IDS.said[credId];
  drawIds();
  try {
    await idsSend("/api/fleet/git-credentials", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ id: credId, token: document.getElementById("idstoken").value.trim() }) });
    IDS.form = null;
    IDS.said[credId] = { text: "Replaced. Its ticks are as they were.", tone: "ok" };
  } catch (e) {
    IDS.said[credId] = { text: e.message, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsRemove(credId) {
  IDS.busy = credId;
  drawIds();
  try {
    const d = await idsSend(`/api/fleet/git-credentials/${encodeURIComponent(credId)}`, { method: "DELETE" });
    const problems = (d && d.problems) || [];
    IDS.form = null;
    IDS.said.top = problems.length
      ? { text: `The token ${credId} is removed from this machine, but: ${problems.join(" ")}`, tone: "bad" }
      : { text: `The token ${credId} is removed and taken back from every box.`, tone: "ok" };
  } catch (e) {
    IDS.said[credId] = { text: `Not removed: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsAdd() {
  const f = IDS.form;
  const field = document.getElementById("idstoken");
  const label = (document.getElementById("idslabel") || {}).value || "";
  const taken = ((IDS.grants && IDS.grants.identities) || []).flatMap(i => (i.credentials || []).map(c => c.id));
  const made = idnAddBody({ label, repos: f.repos, hasToken: !!(field && field.value.trim()) }, taken);
  if (made.problem) { IDS.said.add = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = "add";
  delete IDS.said.add;
  drawIds();
  try {
    await idsSend("/api/fleet/git-credentials", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ ...made.body, token: document.getElementById("idstoken").value.trim() }) });
    IDS.form = null;
    IDS.said.add = { text: `Added as ${made.body.id}. Its repos' boxes are being given it.`, tone: "ok" };
    delete IDS.listing[IDS.open];
  } catch (e) {
    IDS.said.add = { text: e.message, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsCheckAll() {
  IDS.probing = true;
  IDS.probe = null;
  drawIds();
  try {
    IDS.probe = idnProbe(await idsSend("/api/fleet/git-probe", { method: "POST" }));
  } catch (e) {
    IDS.probe = { tone: "bad", text: `The check did not run: ${e.message}`, lines: [] };
  }
  IDS.probing = false;
  drawIds();
}
async function idsEndGrant(box, repo) {
  try {
    await idsSend(`/api/fleet/git-grants/${encodeURIComponent(box)}/${encodeURIComponent(repo)}`, { method: "DELETE" });
    IDS.said.top = { text: `${box} can no longer push to ${repo}.`, tone: "ok" };
  } catch (e) {
    IDS.said.top = { text: `${box} still has its access to ${repo}: ${e.message}`, tone: "bad" };
  }
  await loadIds();
}

if (idsEl) {
  idsEl.addEventListener("click", e => {
    if (e.target.closest("#idscheck")) { idsCheckAll(); return; }
    const row = e.target.closest("[data-identity]");
    if (row) {
      IDS.open = IDS.open === row.dataset.identity ? "" : row.dataset.identity;
      IDS.q = {}; IDS.page = {}; IDS.form = null;
      drawIds();
      if (IDS.open) loadIdsListing(IDS.open);
      return;
    }
    const repo = e.target.closest("[data-repo].idur");
    if (repo) { openRepo(repo.dataset.repo); return; }
    const act = e.target.closest("[data-ids]");
    if (!act) return;
    const what = act.dataset.ids;
    const cred = act.dataset.cred || (IDS.form && IDS.form.cred) || "";
    if (what === "cancel") { IDS.form = null; drawIds(); }
    else if (what === "replace" || what === "remove") {
      IDS.form = { kind: what, cred, repos: [] };
      delete IDS.said[cred];
      drawIds();
      if (what === "replace") document.getElementById("idstoken")?.focus();
    } else if (what === "add") {
      IDS.form = { kind: "add", cred: "", repos: [] };
      delete IDS.said.add;
      drawIds();
      document.getElementById("idslabel")?.focus();
    } else if (what === "replace-go") idsReplace(cred);
    else if (what === "remove-go") idsRemove(cred);
    else if (what === "add-go") idsAdd();
    else if (what === "page") { IDS.page[act.dataset.cred] = +act.dataset.to || 0; drawIds(); }
    else if (what === "end") idsEndGrant(act.dataset.box, act.dataset.repo);
  });
  idsEl.addEventListener("input", e => {
    if (e.target.id === "idsfilter") { IDS.filter = e.target.value; drawIds(); }
    else if (e.target.dataset.q) { IDS.q[e.target.dataset.q] = e.target.value; IDS.page[e.target.dataset.q] = 0; drawIds(); }
  });
  idsEl.addEventListener("change", e => {
    const t = e.target;
    if (t.dataset.tick) { idsTick(t.closest("[data-ticks]").dataset.ticks, t.dataset.tick, t.checked); return; }
    if (t.dataset.addrepo && IDS.form) {
      IDS.form.repos = t.checked ? [...IDS.form.repos, t.dataset.addrepo] : IDS.form.repos.filter(s => s !== t.dataset.addrepo);
    }
  });
  idsEl.addEventListener("keydown", e => {
    if (e.key !== "Enter" || e.target.id !== "idstoken" || !IDS.form) return;
    e.preventDefault();
    if (IDS.form.kind === "replace") idsReplace(IDS.form.cred); else if (IDS.form.kind === "add") idsAdd();
  });
  document.querySelector(".setnav")?.addEventListener("click", e => {
    const b = e.target.closest("[data-setting]");
    if (b) showSetting(b.dataset.setting);
  });
}
