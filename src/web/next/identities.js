// ---------- Settings → GitHub identities (screen 6, SKEIN-1602) ----------
//
// Every identity on one line, one open at a time, with a filter. The open one shows each of its
// credentials: what state it is in, and for a token the repos it is ticked for, searchable and a
// page at a time. An identity is made, renamed and given who it commits as here; a token is added
// to the open one, replaced (its ticks stay) and removed, and Remove first lists the boxes that
// would lose push access and goes only once the token's name is typed (SKEIN-1944); the GitHub App this machine is set up with is put under the open one.
// Beside them: which identity each repo uses, with Change to move it to another, and the write
// access a box was given for a while. What each line says is cockpit/src/identities.mjs; this
// asks and draws.
//
// The routes are the existing ones: `GET /api/fleet/git-grants` for the identities, their
// credentials and the grants; `GET /api/github/repos?identity=` for what an identity reaches on
// GitHub; `POST /api/fleet/git-credentials` to add a token, to replace one, and to change its ticks;
// `DELETE /api/fleet/git-credentials/<id>` with `{"name": <typed>}`; `POST /api/fleet/git-probe` for "Check all now";
// `DELETE /api/fleet/git-grants/<box>/<repo>`; and `GET /api/health` for the expiry reading.
// Each token's own expiry is in `git-grants` as GitHub spelled it (`expires`, `expiry_asked`), and
// the days left are counted here against this browser's clock (SKEIN-1669). An address GitHub
// gave for authorising a token for an organisation (`sso_url`, or the `x-skein-sso-url` header of
// a refused write) is drawn as a link the owner opens; the page never fetches it.
// The identity's own writes (SKEIN-1668): `POST /api/fleet/identities` makes one,
// `POST /api/fleet/identities/<id>` renames it or changes its committer, sending only what changed,
// `POST /api/fleet/identities/<id>/app` puts the App under it, and `POST /api/repos/<id>/settings`
// with `identity` moves a repo.
// The App itself is set up here too (SKEIN-1683): `POST /api/fleet/github-app` with its id and
// private key, which the server checks with GitHub before keeping either, and which puts it under
// the open identity. Its install link is `app_install_url` in `git-grants`, and whether it is
// installed yet is read from what the identity reaches, asked again every few seconds while the
// App's line is open and nothing is reached through it.
// The optional read-only token is kept, replaced and forgotten here too (SKEIN-1728):
// `POST /api/fleet/git-read-token` with the token stores it, and with an empty one forgets it and
// answers `{ problems }` once every box has given it back. `read_pat_set` in `git-grants` says
// whether one is stored; nothing says what it is. An empty field never sends, because an empty
// token is how the route forgets.
//
// A token is typed into a password field and read from it when the request is made. It is never
// put in `IDS`, in the page's HTML, or in anything said back.
//
// A private key is treated as a token is: read from its field, or from the chosen file into that
// field, when the request is made, and never put in `IDS`, the page's HTML or anything said back.
//
// Not here: making a GitHub App and installing it on a repo, which is done on GitHub.
const IDS = {
  grants: null, repos: [], health: null, error: "", asked: false,
  open: "", filter: "", listing: {}, listErr: {},
  q: {}, page: {},  // each token's own search and page, by credential id
  form: null,       // { kind: "replace" | "remove" | "add" | "new" | "edit" | "app" | "move" | "read" | "readforget", cred, repos: [], repo, to }
  said: {},         // by credential id, and "top" for the page: { text, tone, link }
  busy: "", probe: null, probing: false,
};
const idsEl = document.getElementById("identities");
let idsTicket = 0;
let idsFormDrawn = "";
// The one pending ask of where the App is installed, while its line is open (`idsWatchInstall`).
let idsInstallTimer = 0;
const IDS_INSTALL_EVERY = 4000;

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
// The next page of what one token reaches, when its list said GitHub has more (SKEIN-1669): one
// request, for that token alone, put into the identity's listing.
async function idsMore(credId) {
  const id = IDS.open;
  const page = idnMore(IDS.listing[id], credId);
  if (!page || IDS.busy) return;
  IDS.busy = credId;
  IDS.said[credId] = { text: "Asking GitHub for more…", tone: "" };
  drawIds();
  try {
    const r = await fetch(`/api/github/repos?identity=${encodeURIComponent(id)}&credential=${encodeURIComponent(credId)}&page=${page}`);
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    const got = await r.json();
    if (IDS.listing[id]) IDS.listing[id] = idnWithMore(IDS.listing[id], credId, got);
    delete IDS.said[credId];
  } catch (e) {
    IDS.said[credId] = { text: `GitHub could not be asked for more: ${idnRefusal(e.message)}`, tone: "bad" };
  }
  IDS.busy = "";
  drawIds();
}
const idsIdentity = id => ((IDS.grants && IDS.grants.identities) || []).find(i => i.id === id) || null;
// What `idnOrgPending` is told of a token typed under the open identity.
const idsAsked = token => ({ login: (idsIdentity(IDS.open) || {}).login || "", classic: idnTypedClassic(token) });
const idsDetail = id => ((IDS.grants && IDS.grants.credentials) || []).find(c => c.id === id) || null;
// A token's name as its line shows it (`idnCredential`'s `label`, from the detail), for its Remove.
const idsLine = id => ({ id, label: ((idsDetail(id) || {}).label || "").trim() });
const idsCred = id => { const i = idsIdentity(IDS.open); return (i && (i.credentials || []).find(c => c.id === id)) || null; };

// What was said about one thing, by its key: a credential's id, "top" and "add", and for the
// identity's own writes a key no credential id can be (":new", ":edit", ":app", ":read", "move:<repo>").
const idsSaid = key => {
  const s = IDS.said[key];
  return `<div class="idsaid${s && s.tone ? ` ${s.tone}` : ""}" data-said="${esc(key)}" aria-live="polite">${esc((s && s.text) || "")}${s && s.link ? ` ${idsLink(s.link)}` : ""}</div>`;
};
// A link to GitHub the owner opens, in a new tab that cannot reach back into this page. `link` is
// `idnSsoLink`'s, so its address has passed `idnSsoUrl`; a link that has not is not drawn.
const idsLink = link => (link && idnSsoUrl(link.href)
  ? `<a class="idlink" data-sso href="${esc(link.href)}" target="_blank" rel="noopener noreferrer">${esc(link.text)}</a>` : "");
// What a refused write says, from the error `idsSend` threw: its words, and the link when GitHub
// gave an address with the refusal.
const idsRefused = (e, before = "") => ({ text: `${before}${e.message}`, tone: "bad", link: e.link || null });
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
      + `<label class="rptype"><span>Type <span class="mono">${esc(idnRemoveName(c))}</span> to confirm</span><input type="text" id="idsrmtyped" value="${esc(f.typed || "")}" spellcheck="false" autocomplete="off" aria-label="The token's name"${busy ? " disabled" : ""}></label>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Keep it</button>`
      + `<button type="button" class="btn danger" data-ids="remove-go"${busy || !idnRemoveArmed(c, f.typed) ? " disabled" : ""}>${busy ? "Taking it back from the boxes…" : esc(r.button)}</button></div></div>`;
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
  ].filter(Boolean);
  const more = idnMore(listing, c.id);
  return `<div class="idticks" data-ticks="${esc(c.id)}"><div class="idtline"><input type="search" id="idsq-${esc(c.id)}" data-q="${esc(c.id)}" value="${esc(IDS.q[c.id] || "")}" placeholder="Search this token's repos" autocomplete="off" spellcheck="false" aria-label="Search this token's repos">`
    + `<span class="dim">Replacing keeps these ticks. Removing first lists the boxes that would lose push access.</span></div>`
    + `<div class="idgrid">${t.rows.map(r => `<label class="idtick${r.can ? "" : " off"}"><input type="checkbox" data-tick="${esc(r.slug)}"${r.on ? " checked" : ""}${r.can && IDS.busy !== c.id ? "" : " disabled"}>`
      + `<span class="mono idslug">${esc(r.slug)}</span><span class="idnote">${esc(r.note)}</span></label>`).join("")
      || `<div class="dim">${IDS.q[c.id] ? "No repo matches." : "Nothing is ticked and GitHub lists nothing it reaches."}</div>`}</div>`
    + (t.pages > 1 ? `<div class="idpager"><button type="button" class="btn quiet" data-ids="page" data-cred="${esc(c.id)}" data-to="${t.page - 1}" aria-label="Earlier repos"${t.page ? "" : " disabled"}>‹</button>`
      + `<span class="dim idpg">Page ${t.page + 1} of ${t.pages} · ${t.total} repos</span>`
      + `<button type="button" class="btn quiet" data-ids="page" data-cred="${esc(c.id)}" data-to="${t.page + 1}" aria-label="Later repos"${t.page + 1 < t.pages ? "" : " disabled"}>›</button></div>` : "")
    + (more ? `<div class="idmore" data-more="${esc(c.id)}"><span class="dim">GitHub has more repos for this token than are listed here.</span> `
      + `<button type="button" class="btn quiet" data-ids="more" data-cred="${esc(c.id)}"${IDS.busy === c.id ? " disabled" : ""}>Ask GitHub for the next 100</button></div>` : "")
    + notes.map(n => `<div class="dim idlnote">${esc(n)}</div>`).join("") + `</div>`;
}
function idsAddForm(row) {
  const f = IDS.form;
  if (!f || f.kind !== "add") return "";
  const can = idnAddOffer(row.id, IDS.repos, IDS.listing[IDS.open]);
  const busy = IDS.busy === "add";
  return `<div class="idform" data-form="add"><div class="idfields"><label>Name it<input type="text" id="idslabel" placeholder="work-pat" autocomplete="off" spellcheck="false" aria-label="A name for the token"></label>`
    + `<label>Token<input type="password" id="idstoken" autocomplete="off" spellcheck="false" aria-label="The token"></label></div>`
    + `<span class="dim">Tick the repos skein may use it for${can.length ? "" : `: no repo uses ${esc(row.name)} yet, so type the first`}. GitHub is asked whether it can push to each before it is stored.</span>`
    + `<div class="idgrid">${can.map(s => `<label class="idtick"><input type="checkbox" data-addrepo="${esc(s)}"${f.repos.includes(s) ? " checked" : ""}><span class="mono idslug">${esc(s)}</span></label>`).join("")}</div>`
    + `<label>Other repos on GitHub<input type="text" id="idsmore" placeholder="owner/name, owner/other" autocomplete="off" spellcheck="false" aria-label="Other repos on GitHub, as owner/name"></label>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="add-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : "Add token"}</button></div></div>`;
}
// The form that makes an identity (`was` absent) or edits the open one. Its fields start as what
// the identity has; none of them is a credential.
function idsIdentityForm(was) {
  const f = IDS.form;
  const kind = was ? "edit" : "new";
  if (!f || f.kind !== kind) return "";
  const busy = IDS.busy === kind;
  const v = k => esc(was ? (k === "name" ? (was.name || "").trim() || was.id : was[k] || "") : "");
  return `<div class="idform" data-form="${kind}"><div class="idfields"><label>Name<input type="text" id="idsname" value="${v("name")}" placeholder="work" autocomplete="off" spellcheck="false" aria-label="The identity's name"></label>`
    + `<label>Commits as<input type="text" id="idscname" value="${v("commit_name")}" placeholder="Your name" autocomplete="off" spellcheck="false" aria-label="The name on its commits"></label>`
    + `<label>Commit email<input type="text" id="idscemail" value="${v("commit_email")}" placeholder="you@example.com" autocomplete="off" spellcheck="false" aria-label="The email on its commits"></label></div>`
    + `<span class="dim">${was ? "Its repos and its tokens stay with it under the new name. A box that is running commits as before until it restarts."
      : "It holds nothing until you add a token to it. Left empty, its repos' boxes commit as the fleet's own committer."}</span>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="${kind}-go"${busy ? " disabled" : ""}>${busy ? "Saving…" : was ? "Save" : "Add identity"}</button></div></div>`;
}
function idsAppForm(row) {
  const f = IDS.form;
  if (!f || f.kind !== "app") return "";
  const a = idnApp(row.id, IDS.grants);
  const busy = IDS.busy === "app";
  if (a.setup) {
    return `<div class="idform" data-form="app"><div id="idsappsays">${esc(a.says)}</div>`
      + `<div class="idfields"><label>App ID<input type="text" id="idsappid" inputmode="numeric" placeholder="123456" autocomplete="off" spellcheck="false" aria-label="The GitHub App's App ID"></label>`
      + `<label>Private key<input type="password" id="idsappkey" autocomplete="off" spellcheck="false" placeholder="the .pem file's contents" aria-label="The App's private key"></label>`
      + `<label>or its file<input type="file" data-appfile accept=".pem,application/x-pem-file" aria-label="The App's private key file"></label></div>`
      + `<span class="dim">The key is kept on this machine only, readable by skein alone, and is never shown again.</span>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
      + `<button type="button" class="btn primary" data-ids="app-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : esc(a.button)}</button></div></div>`;
  }
  return `<div class="idform" data-form="app"><div id="idsappsays">${esc(a.says)}</div>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>${a.ready ? "Cancel" : "Close"}</button>`
    + (a.ready ? `<button type="button" class="btn primary" data-ids="app-go"${busy ? " disabled" : ""}>${busy ? "Saving…" : esc(a.button)}</button>` : "") + `</div></div>`;
}
// The read-only token's form: a new one typed in, or Forget said before it is done.
function idsReadForm() {
  const f = IDS.form;
  if (!f || (f.kind !== "read" && f.kind !== "readforget")) return "";
  const busy = IDS.busy === "read";
  if (f.kind === "readforget") {
    return `<div class="idform" data-form="readforget"><div id="idsreadsays">${esc(idnReadToken(IDS.grants).forget)}</div>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Keep it</button>`
      + `<button type="button" class="btn danger" data-ids="readforget-go"${busy ? " disabled" : ""}>${busy ? "Taking it back from the boxes…" : "Forget it"}</button></div></div>`;
  }
  return `<div class="idform" data-form="read"><label>${idnReadToken(IDS.grants).set ? "The new token" : "Token"}<input type="password" id="idsreadtoken" autocomplete="off" spellcheck="false" aria-label="The read-only token"></label>`
    + `<span class="dim">Give it read access only. It is kept on this machine, readable by skein alone, and is never shown again.</span>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="read-go"${busy ? " disabled" : ""}>${busy ? "Storing…" : "Store it"}</button></div></div>`;
}
function idsMoveForm(u) {
  const f = IDS.form;
  const r = IDS.repos.find(x => x.id === u.repo);
  if (!f || f.kind !== "move" || f.repo !== u.repo || !r) return "";
  const m = idnMove(r, IDS.grants);
  const busy = IDS.busy === "move";
  if (!m.options.length) return `<div class="idform" data-form="move"><span id="idsmovenone">There is no other identity to move it to. Add one first.</span><div class="idacts"><button type="button" class="btn" data-ids="cancel">Close</button></div></div>`;
  return `<div class="idform" data-form="move"><label>Move ${esc(u.repo)} to<select id="idsmoveto" aria-label="The identity ${esc(u.repo)} moves to">`
    + m.options.map(o => `<option value="${esc(o.id)}"${o.id === f.to ? " selected" : ""}>${esc(o.name)}</option>`).join("") + `</select></label>`
    + `<span class="dim">${esc(m.says)}</span>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="move-go"${busy ? " disabled" : ""}>${busy ? "Moving…" : "Move"}</button></div></div>`;
}

function drawIds() {
  if (!idsEl || NX.setting !== "identities") return;
  // What is being typed survives a redraw: each field's value and the caret, by id. A token passes
  // through this function's own variables and nowhere else.
  // Only while the same form stays open: a field of one token's form is never carried into another's.
  const formKey = IDS.form ? `${IDS.open}:${IDS.form.kind}:${IDS.form.cred}:${IDS.form.repo || ""}` : "";
  const same = !!formKey && formKey === idsFormDrawn;
  const typed = same
    ? [...idsEl.querySelectorAll(".idform input[id]")].filter(i => i.type !== "checkbox" && i.type !== "file").map(i => ({ id: i.id, value: i.value })) : [];
  idsFormDrawn = formKey;
  const focus = document.activeElement && idsEl.contains(document.activeElement) ? document.activeElement.id : "";
  // The selection as well as the caret: text selected to be typed over stays selected. Keeping only
  // its start collapsed it, so a Delete pressed after a redraw took one letter where it meant all —
  // which is how Playwright clears a field, a selection and then a Delete, and the filter was left
  // at "k" with three identities hidden when a GitHub answer redrew the page in between.
  const caret = focus ? (() => { try { const a = document.activeElement; return a.selectionStart == null ? null : [a.selectionStart, a.selectionEnd, a.selectionDirection]; } catch { return null; } })() : null;

  const rows = idnRows(IDS.grants, IDS.repos, IDS.filter, Date.now());
  const n = ((IDS.grants && IDS.grants.identities) || []).length;
  const exp = idnExpiry(IDS.health);
  let html = `<div class="phead"><h1>GitHub identities</h1><span class="dim" id="idssub">${IDS.grants ? `${n} identit${n === 1 ? "y" : "ies"}. ` : ""}A box acts as exactly one. Tokens are entered only here.</span>`
    + `<span class="pgrow"></span><input type="search" id="idsfilter" value="${esc(IDS.filter)}" placeholder="Filter identities" autocomplete="off" spellcheck="false" aria-label="Filter identities">`
    + `<button type="button" class="btn" id="idscheck"${IDS.probing ? " disabled" : ""}>${IDS.probing ? "Asking GitHub…" : "Check all now"}</button>`
    + `<button type="button" class="btn primary" data-ids="new" id="idsnew"${IDS.grants ? "" : " disabled"}>Add an identity</button></div>`;
  if (IDS.error) html += `<div class="note iderr" id="idserr">${esc(IDS.error)}</div>`;
  if (exp.text) html += `<div class="idbanner ${exp.tone}" id="idsexpiry">${esc(exp.text)}</div>`;
  if (IDS.probe) html += `<div class="idbanner ${IDS.probe.tone}" id="idsprobe"><div>${esc(IDS.probe.text)}</div>${IDS.probe.lines.map(l => `<div class="mono">${esc(l)}</div>`).join("")}</div>`;
  html += idsSaid("top") + idsIdentityForm(null) + idsSaid(":new");
  html += `<div class="idwrap"><div class="idmain" id="idslist">`;
  if (!IDS.grants) html += `<div class="note">${IDS.asked ? "" : "Reading your GitHub identities…"}</div>`;
  else if (!n) html += `<div class="note" id="idsnone">skein holds no GitHub identity yet, so no box can reach GitHub. Add an identity, then add a token to it.</div>`;
  else if (!rows.length) html += `<div class="note">No identity matches.</div>`;
  for (const r of rows) {
    const open = r.id === IDS.open;
    html += `<button type="button" class="idrow${open ? " on" : ""}" data-identity="${esc(r.id)}" aria-expanded="${open}"><span class="idar">${open ? "▾" : "▸"}</span>`
      + `<span class="mono idname">${esc(r.name)}</span><span class="idwho">${esc(open ? `commits as ${r.who} · ${r.used}` : r.who)}</span>`
      + (open ? "" : `<span class="idholds">${esc(r.holds)}</span><span class="idused">${esc(r.used)}</span>`)
      + `<span class="idstate ${r.tone}">${esc(r.state)}</span></button>`;
    if (!open) continue;
    html += `<div class="idopen" data-open="${esc(r.id)}"><div class="idacts idhead"><span class="dim">${r.login ? `Answers on GitHub as ${esc(r.login)}.` : "skein has not been able to ask GitHub which account it is."}</span><span class="pgrow"></span>`
      + (idnApp(r.id, IDS.grants).can ? `<button type="button" class="btn" data-ids="app">${esc(idnApp(r.id, IDS.grants).offer)}</button>` : "")
      + `<button type="button" class="btn" data-ids="edit">Edit</button>`
      + `<button type="button" class="btn" data-ids="add">Add a token</button></div>${idsIdentityForm(idsIdentity(r.id))}${idsSaid(":edit")}${idsAppForm(r)}${idsSaid(":app")}${idsAddForm(r)}${idsSaid("add")}`;
    if (!r.creds.length) html += `<div class="note">It holds no credential, so its repos' boxes cannot push.</div>`;
    for (const c of r.creds) {
      html += `<div class="idcred" data-cred="${esc(c.id)}"><div class="idcl"><span class="idct">${esc(c.title)}</span><span class="idstate ${c.tone}">${esc(c.state)}</span><span class="pgrow"></span>`
        + (c.token ? `<button type="button" class="btn" data-ids="replace" data-cred="${esc(c.id)}">Replace token</button><button type="button" class="btn danger" data-ids="remove" data-cred="${esc(c.id)}">Remove</button>` : "")
        + `</div><span class="idsays">${esc(c.says)}</span>`
        + (c.id === "app" ? idsInstallLine() : "")
        + (c.link ? `<span class="idsso">${idsLink(c.link)} <span class="dim">${esc(c.link.note)}</span></span>` : "")
        + `${idsForm(c)}${idsSaid(c.id)}`
        + (c.ticks ? idsTicks(idsCred(c.id)) : "") + `</div>`;
    }
    html += `</div>`;
  }
  html += `</div><aside class="idside" aria-label="Which identity each repo uses, access given for a while, and the read-only token">`;
  const uses = idnUses(IDS.repos, IDS.grants);
  html += `<div class="csub"><span class="lab">Which identity each repo uses</span><span class="grow"></span><span class="dim">${uses.length} repo${uses.length === 1 ? "" : "s"}</span></div><div id="idsuses">`
    + (uses.length ? uses.map(u => `<div class="iduse" data-use="${esc(u.repo)}"><span class="idul"><button type="button" class="idur" data-repo="${esc(u.repo)}">${esc(u.repo)}</button><span class="mono idwhoo ${u.tone}">${esc(u.who)}</span>`
      + (u.movable ? `<span class="pgrow"></span><button type="button" class="btn quiet" data-ids="move" data-move="${esc(u.repo)}" aria-label="Change the identity ${esc(u.repo)} uses">Change</button>` : "") + `</span>`
      + `<span class="dim">${esc(u.why)}</span>${idsMoveForm(u)}${idsSaid(`move:${u.repo}`)}</div>`).join("") : `<div class="note">No repo is added yet.</div>`) + `</div>`;
  const given = idnGrants(IDS.grants, Date.now());
  html += `<div class="csub"><span class="lab">Access you gave for a while</span></div><div id="idsgrants">`
    + (given.length ? given.map(g => `<div class="iduse" data-grant="${esc(g.box)}"><span class="idul"><span><span class="mono">${esc(g.box)}</span> may push to <span class="mono">${esc(g.repo)}</span></span>`
      + `<span class="pgrow"></span><button type="button" class="btn" data-ids="end" data-box="${esc(g.box)}" data-repo="${esc(g.repo)}">End now</button></span><span class="dim">${esc(g.left)}</span></div>`).join("")
      : `<div class="note">No box has write access to another repo.</div>`) + `</div>`;
  // Standing grants for a pair of repos (SKEIN-1702): withdrawn on their own, each box's access
  // above left as it is.
  const pairs = idnPairs(IDS.grants);
  if (pairs.length) {
    html += `<div class="csub"><span class="lab">Every box of a repo</span></div><div id="idspairs">`
      + pairs.map(p => `<div class="iduse" data-pair="${esc(`${p.from} ${p.repo}`)}"><span class="idul"><span>Every box of <span class="mono">${esc(p.from)}</span> may push to <span class="mono">${esc(p.repo)}</span></span>`
        + `<span class="pgrow"></span><button type="button" class="btn" data-ids="withdraw" data-from="${esc(p.from)}" data-repo="${esc(p.repo)}">Withdraw</button></span>`
        + `<span class="dim">${p.granted ? `Since ${esc(localStamp(p.granted))}. ` : ""}A box that asks is let in without asking you.</span></div>`).join("") + `</div>`;
  }
  const rt = idnReadToken(IDS.grants);
  html += `<div class="csub"><span class="lab">Read-only token</span><span class="grow"></span><span class="idstate ${rt.tone}" id="idsreadstate">${esc(rt.state)}</span></div>`
    + `<div class="iduse" id="idsread"><span class="dim" id="idsreadline">${esc(rt.says)}</span>`
    + (IDS.grants ? `<span class="idul"><span class="pgrow"></span>${rt.set ? `<button type="button" class="btn danger" data-ids="readforget">Forget</button>` : ""}`
      + `<button type="button" class="btn" data-ids="read">${esc(rt.offer)}</button></span>` : "")
    + `${idsReadForm()}${idsSaid(":read")}</div>`;
  html += `</aside></div>`;
  // The key's file field is the same element across a redraw of the same form, not a copy: a
  // file chosen while a redraw lands (an answer arriving with the picker open) is otherwise chosen
  // on an element no longer on the page, whose change reaches nothing and the choice is lost.
  const file = same ? idsEl.querySelector(".idform input[data-appfile]") : null;
  idsEl.innerHTML = html;
  if (file) idsEl.querySelector(".idform input[data-appfile]")?.replaceWith(file);

  for (const t of typed) { const el = document.getElementById(t.id); if (el) el.value = t.value; }
  idsWatchInstall();
  if (focus) {
    const el = document.getElementById(focus);
    if (el) { el.focus(); try { if (caret) el.setSelectionRange(...caret); } catch { /* not a text field */ } }
  }
}

// ---------- the writes ----------
// `token` is what is known of a token being sent, for a refusal that may be an organisation's
// approval (`idnOrgPending`): the open identity's `login` and whether the token typed is `classic`.
async function idsSend(url, opts, token) {
  const r = await fetch(url, opts);
  const text = await r.text();
  if (!r.ok) {
    // GitHub's address for authorising the token, when the refusal came with one. Read here and
    // drawn as a link; never fetched.
    const said = text.trim() || r.statusText;
    const sso = idnSsoUrl(r.headers.get("x-skein-sso-url"));
    const e = new Error(idnRefusal(said, sso, token));
    e.link = idnSsoLink(said, sso, "", Date.now());
    throw e;
  }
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
    IDS.said[credId] = idsRefused(e, "Not saved: ");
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
    const token = document.getElementById("idstoken").value.trim();
    await idsSend("/api/fleet/git-credentials", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ id: credId, token }) }, idsAsked(token));
    IDS.form = null;
    IDS.said[credId] = { text: "Replaced. Its ticks are as they were.", tone: "ok" };
  } catch (e) {
    IDS.said[credId] = idsRefused(e);
  }
  IDS.busy = "";
  await loadIds();
}
// The token's name as typed goes with the press, and the server refuses it without
// (`gitgate::credential_removal_refused`).
async function idsRemove(credId) {
  const line = idsLine(credId);
  const typed = (IDS.form && IDS.form.typed) || "";
  if (!idnRemoveArmed(line, typed) || IDS.busy) return;
  IDS.busy = credId;
  drawIds();
  try {
    const d = await idsSend(`/api/fleet/git-credentials/${encodeURIComponent(credId)}`, { method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: typed.trim() }) });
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
  const typed = (document.getElementById("idsmore") || {}).value || "";
  const made = idnAddBody({ label, repos: f.repos, typed, hasToken: !!(field && field.value.trim()), identity: IDS.open }, taken);
  if (made.problem) { IDS.said.add = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = "add";
  delete IDS.said.add;
  drawIds();
  try {
    const token = document.getElementById("idstoken").value.trim();
    await idsSend("/api/fleet/git-credentials", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ ...made.body, token }) }, idsAsked(token));
    IDS.form = null;
    IDS.said.add = { text: `Added as ${made.body.id}. Its repos' boxes are being given it.`, tone: "ok" };
    delete IDS.listing[IDS.open];
  } catch (e) {
    IDS.said.add = idsRefused(e);
  }
  IDS.busy = "";
  await loadIds();
}
// Make an identity, or save the open one's name and committer. Only what changed is sent.
async function idsSaveIdentity(kind) {
  const was = kind === "edit" ? idsIdentity(IDS.open) : null;
  const val = id => (document.getElementById(id) || {}).value || "";
  const made = idnIdentityBody({ name: val("idsname"), commitName: val("idscname"), commitEmail: val("idscemail") }, was);
  const key = `:${kind}`;
  if (made.problem) { IDS.said[key] = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = kind;
  delete IDS.said[key];
  drawIds();
  try {
    const url = was ? `/api/fleet/identities/${encodeURIComponent(was.id)}` : "/api/fleet/identities";
    const now = await idsSend(url, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(made.body) });
    IDS.form = null;
    if (was) IDS.said[key] = { text: "Saved. Its repos and tokens are as they were; a box that is running commits as before until it restarts.", tone: "ok" };
    else {
      IDS.said.top = { text: `${(now && now.name) || made.body.name} is added. It holds nothing yet: open it and add a token.`, tone: "ok" };
      if (now && now.id) { IDS.open = now.id; IDS.q = {}; IDS.page = {}; }
    }
  } catch (e) {
    IDS.said[key] = { text: e.message, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsUseApp() {
  const id = IDS.open;
  IDS.busy = "app";
  delete IDS.said[":app"];
  drawIds();
  try {
    await idsSend(`/api/fleet/identities/${encodeURIComponent(id)}/app`, { method: "POST" });
    IDS.form = null;
    IDS.said[":app"] = { text: "The GitHub App is under this identity now. Its repos' boxes are being given what it allows.", tone: "ok" };
    IDS.listing = {};
  } catch (e) {
    IDS.said[":app"] = { text: e.message, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
// Set the App up from its id and key, under the open identity. The key is read from its field
// here, sent once, and goes when the form closes.
async function idsSetUpApp() {
  const id = IDS.open;
  const val = el => (document.getElementById(el) || {}).value || "";
  const made = idnAppSetupBody({ appId: val("idsappid"), key: val("idsappkey"), identity: id });
  if (made.problem) { IDS.said[":app"] = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = "app";
  delete IDS.said[":app"];
  drawIds();
  try {
    const app = await idsSend("/api/fleet/github-app", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(made.body) });
    IDS.form = null;
    const href = idnSsoUrl(app && app.install_url);
    IDS.said[":app"] = {
      text: `GitHub knows this as ${(app && app.name) || "the App"}, App ${(app && app.app_id) || made.body.app_id}${app && app.owner ? ` of ${app.owner}` : ""}. It is set up and under this identity. Install it on the repos its boxes push to:`,
      tone: "ok", link: href ? { href, text: "Install it on GitHub" } : null,
    };
    IDS.listing = {};
  } catch (e) {
    IDS.said[":app"] = { text: `Not set up: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
// Where the App is installed, on its line under the identity that holds it.
function idsInstallLine() {
  const s = idnAppInstall(IDS.grants, IDS.listing[IDS.open], IDS.listErr[IDS.open]);
  return `<span class="idsays ${s.tone}" id="idsappinstall" data-install="${esc(s.state)}">${esc(s.says)}${s.link ? ` ${idsLink(s.link)}` : ""}</span>`;
}
// While the open identity holds the App and nothing is reached through it yet, ask again what the
// identity reaches every few seconds, quietly: the line changes when GitHub's answer does. Stops
// when the identity is closed, the page left, or the App is seen installed.
function idsWatchInstall() {
  const open = IDS.open;
  const holds = ((idsIdentity(open) || {}).credentials || []).some(c => c.kind === "app");
  const showing = NX.place === "settings" && NX.setting === "identities";
  if (!holds || !showing || !idnAppInstall(IDS.grants, IDS.listing[open], IDS.listErr[open]).watch || IDS.listing[open] === null) {
    if (idsInstallTimer && (!holds || !showing)) { clearTimeout(idsInstallTimer); idsInstallTimer = 0; }
    return;
  }
  if (idsInstallTimer) return;
  idsInstallTimer = setTimeout(async () => {
    idsInstallTimer = 0;
    if (IDS.open !== open) return;
    try {
      const r = await fetch(`/api/github/repos?identity=${encodeURIComponent(open)}`, { method: "GET" });
      if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
      const got = await r.json();
      if (IDS.open !== open) return;
      IDS.listing[open] = got;
      delete IDS.listErr[open];
    } catch (e) {
      if (IDS.open !== open) return;
      IDS.listErr[open] = e.message;
    }
    drawIds();
  }, IDS_INSTALL_EVERY);
}
async function idsMoveRepo() {
  const f = IDS.form;
  const repo = f.repo;
  const to = (document.getElementById("idsmoveto") || {}).value || f.to || "";
  const key = `move:${repo}`;
  if (!to) { IDS.said[key] = { text: "Choose the identity it moves to.", tone: "bad" }; drawIds(); return; }
  IDS.busy = "move";
  delete IDS.said[key];
  drawIds();
  try {
    await idsSend(`/api/repos/${encodeURIComponent(repo)}/settings`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ identity: to }) });
    const i = idsIdentity(to);
    IDS.form = null;
    IDS.said[key] = { text: `${repo} now uses ${(i && (i.name || "").trim()) || to}. Its boxes are being given that identity's token; one that is running commits as before until it restarts.`, tone: "ok" };
  } catch (e) {
    IDS.said[key] = { text: `Not moved: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
// Store the read-only token typed in, or replace the one stored. Read from its field here, sent
// once, and gone when the form closes.
async function idsStoreRead() {
  const field = document.getElementById("idsreadtoken");
  if (!field || !field.value.trim()) { IDS.said[":read"] = { text: "Paste the token. Forget is how a stored one is cleared.", tone: "bad" }; drawIds(); return; }
  const was = idnReadToken(IDS.grants).set;
  IDS.busy = "read";
  delete IDS.said[":read"];
  drawIds();
  try {
    await idsSend("/api/fleet/git-read-token", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ token: document.getElementById("idsreadtoken").value.trim() }) });
    IDS.form = null;
    IDS.said[":read"] = { text: was ? "Replaced. The boxes are being given the new one." : "Stored. The boxes are being given it.", tone: "ok" };
  } catch (e) {
    IDS.said[":read"] = { text: `Not stored: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
async function idsForgetRead() {
  IDS.busy = "read";
  drawIds();
  try {
    const d = await idsSend("/api/fleet/git-read-token", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ token: "" }) });
    const problems = (d && d.problems) || [];
    IDS.form = null;
    IDS.said[":read"] = problems.length
      ? { text: `Forgotten on this machine, but: ${problems.join(" ")}`, tone: "bad" }
      : { text: "Forgotten, and taken back from every box.", tone: "ok" };
  } catch (e) {
    IDS.said[":read"] = { text: `Not forgotten: ${e.message}`, tone: "bad" };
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
async function idsWithdrawPair(from, repo) {
  try {
    await idsSend("/api/fleet/git-pairs/withdraw", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ from, repo }) });
    IDS.said.top = { text: `A box of ${from} that asks to push to ${repo} is put to you again. Boxes already let in keep their access until you end it.`, tone: "ok" };
  } catch (e) {
    IDS.said.top = { text: `Every box of ${from} may still push to ${repo}: ${e.message}`, tone: "bad" };
  }
  await loadIds();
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
      for (const k of ["add", ":edit", ":app"]) delete IDS.said[k];   // each was said about the identity that was open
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
      IDS.form = { kind: what, cred, repos: [], typed: "" };
      delete IDS.said[cred];
      drawIds();
      document.getElementById(what === "replace" ? "idstoken" : "idsrmtyped")?.focus();
    } else if (what === "add") {
      IDS.form = { kind: "add", cred: "", repos: [] };
      delete IDS.said.add;
      drawIds();
      document.getElementById("idslabel")?.focus();
    } else if (what === "new" || what === "edit" || what === "app") {
      IDS.form = { kind: what, cred: "", repos: [] };
      delete IDS.said[`:${what}`];
      drawIds();
      document.getElementById(what === "app" ? "idsappid" : "idsname")?.focus();
    } else if (what === "move") {
      IDS.form = { kind: "move", cred: "", repos: [], repo: act.dataset.move, to: "" };
      delete IDS.said[`move:${act.dataset.move}`];
      drawIds();
      document.getElementById("idsmoveto")?.focus();
    } else if (what === "read" || what === "readforget") {
      IDS.form = { kind: what, cred: "", repos: [] };
      delete IDS.said[":read"];
      drawIds();
      if (what === "read") document.getElementById("idsreadtoken")?.focus();
    } else if (what === "read-go") idsStoreRead();
    else if (what === "readforget-go") idsForgetRead();
    else if (what === "new-go" || what === "edit-go") idsSaveIdentity(what.slice(0, -3));
    else if (what === "app-go") { if (idnApp(IDS.open, IDS.grants).setup) idsSetUpApp(); else idsUseApp(); }
    else if (what === "move-go") idsMoveRepo();
    else if (what === "replace-go") idsReplace(cred);
    else if (what === "remove-go") idsRemove(cred);
    else if (what === "add-go") idsAdd();
    else if (what === "page") { IDS.page[act.dataset.cred] = +act.dataset.to || 0; drawIds(); }
    else if (what === "more") idsMore(act.dataset.cred);
    else if (what === "end") idsEndGrant(act.dataset.box, act.dataset.repo);
    else if (what === "withdraw") idsWithdrawPair(act.dataset.from, act.dataset.repo);
  });
  idsEl.addEventListener("input", e => {
    // The typed name arms Remove in place: a redraw would take the caret out of the field.
    if (e.target.id === "idsrmtyped" && IDS.form && IDS.form.kind === "remove") {
      IDS.form.typed = e.target.value;
      const go = idsEl.querySelector('[data-ids="remove-go"]');
      if (go) go.disabled = !idnRemoveArmed(idsLine(IDS.form.cred), IDS.form.typed) || !!IDS.busy;
      return;
    }
    if (e.target.id === "idsfilter") { IDS.filter = e.target.value; drawIds(); }
    else if (e.target.dataset.q) { IDS.q[e.target.dataset.q] = e.target.value; IDS.page[e.target.dataset.q] = 0; drawIds(); }
  });
  idsEl.addEventListener("change", e => {
    const t = e.target;
    if (t.id === "idsmoveto" && IDS.form) { IDS.form.to = t.value; return; }
    // The key's file is read into the key's field, which shows it as dots, and the choice cleared:
    // the field is what is sent, and the only place the key is held.
    if (t.dataset.appfile !== undefined && t.files && t.files[0]) {
      const file = t.files[0];
      t.value = "";
      file.text().then(text => {
        const field = document.getElementById("idsappkey");
        if (!field) return;
        field.value = text;
        IDS.said[":app"] = { text: `Read ${file.name}. Its key is in the field above, hidden.`, tone: "" };
        drawIds();
      }).catch(e => { IDS.said[":app"] = { text: `${file.name} could not be read: ${e.message}`, tone: "bad" }; drawIds(); });
      return;
    }
    if (t.dataset.tick) { idsTick(t.closest("[data-ticks]").dataset.ticks, t.dataset.tick, t.checked); return; }
    if (t.dataset.addrepo && IDS.form) {
      IDS.form.repos = t.checked ? [...IDS.form.repos, t.dataset.addrepo] : IDS.form.repos.filter(s => s !== t.dataset.addrepo);
    }
  });
  idsEl.addEventListener("keydown", e => {
    if (e.key !== "Enter" || !IDS.form) return;
    if (["idsname", "idscname", "idscemail"].includes(e.target.id)) { e.preventDefault(); idsSaveIdentity(IDS.form.kind); return; }
    if (["idsappid", "idsappkey"].includes(e.target.id)) { e.preventDefault(); idsSetUpApp(); return; }
    if (e.target.id === "idsreadtoken") { e.preventDefault(); idsStoreRead(); return; }
    if (e.target.id === "idsrmtyped") { e.preventDefault(); idsRemove(IDS.form.cred); return; }
    if (e.target.id !== "idstoken" && e.target.id !== "idsmore") return;
    e.preventDefault();
    if (IDS.form.kind === "replace") idsReplace(IDS.form.cred); else if (IDS.form.kind === "add") idsAdd();
  });
}
