// ---------- Settings → GitHub identities (screen 6, SKEIN-1602) ----------
//
// From the top: Needs attention, one row per thing to fix with the button that fixes it; the repos,
// one row each with the identity and the token it uses as menus and a Status that is a ✓ unless
// something is wrong; every identity on one line, one open at a time; the write access a box was
// given for a while; and the read-only token. The filter at the top narrows the repos and the
// identities alike. The open identity shows each of its credentials: what state it is in, and for
// a token the repos it is ticked for, searchable and a page at a time. An identity is made, renamed
// and given who it commits as here; a token is added to the open one, renamed, replaced (its ticks
// stay) and removed, and Remove first lists the boxes that would lose push access and goes only
// once the token's name is typed (SKEIN-1944); the GitHub App this machine is set up with is put
// under the open one. What each line says is cockpit/src/identities.mjs; this asks and draws. What
// went well is said once, and fades.
//
// The routes are the existing ones: `GET /api/fleet/git-grants` for the identities, their
// credentials and the grants; `GET /api/github/repos?identity=` for what an identity reaches on
// GitHub; `POST /api/fleet/git-credentials` to add a token, to replace one, and to change its ticks;
// `DELETE /api/fleet/git-credentials/<id>` with `{"name": <typed>}`; `POST /api/fleet/git-probe` for "Check all now";
// `DELETE /api/fleet/git-grants/<box>/<repo>`; and `GET /api/health` for the expiry reading.
// Each token's own expiry is in `git-grants` as GitHub spelled it (`expires`, `expiry_asked`), and
// the days left are counted here against this browser's clock (SKEIN-1669). An address GitHub
// gave for authorising a token for an organisation (`sso_url`, on a credential and on a
// refused write) is drawn as a link the owner opens; the page never fetches it.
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
  form: null,       // { kind: "replace" | "remove" | "add" | "new" | "edit" | "app" | "rename" | "read" | "readforget", cred, repos: [] }
  said: {},         // by credential id, and "top" for the page: { text, tone, link }
  busy: "", probe: null, probing: false,
  offer: null,      // a question asked on a repo's row before anything is sent: { repo, kind: "identity" | "token", ... }
  into: "",         // what to bring into view once it is drawn (`idsOpenAt`)
  recipe: false,    // whether the Needs attention row for a credential renewed outside skein shows how
};
// How long something that went well stays said before it fades away.
const IDS_FADE_MS = 7000;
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
    // What "Check all now" found is about the credentials as they were; read again, it is dropped.
    IDS.probe = null;
    IDS.error = "";
  } catch (e) {
    if (ticket !== idsTicket) return;
    IDS.error = `skein could not read your GitHub identities: ${e.message}`;
  }
  IDS.asked = true;
  drawIds();
  IDS.into = "";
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
    IDS.listing[id] = await ask(`/api/github/repos?identity=${encodeURIComponent(id)}`);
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
    const got = await ask(`/api/github/repos?identity=${encodeURIComponent(id)}&credential=${encodeURIComponent(credId)}&page=${page}`);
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
// Something that went well fades and is gone after `IDS_FADE_MS`; a refusal or a question stays
// until the next thing is done. `offer` is a button drawn after the words (`idnTickEffect`).
const idsSaid = key => {
  const s = IDS.said[key];
  const fade = s && s.at ? ` idfade" style="animation-delay:-${Math.max(0, Date.now() - s.at)}ms` : "";
  return `<div class="idsaid${s && s.tone ? ` ${s.tone}` : ""}${fade}" data-said="${esc(key)}" aria-live="polite">${esc((s && s.text) || "")}${s && s.link ? ` ${idsLink(s.link)}` : ""}`
    + (s && s.offer ? ` <button type="button" class="btn" data-ids="switch" data-repo="${esc(s.offer.repo)}" data-to="${esc(s.offer.to)}">${esc(s.offer.button)}</button>` : "") + `</div>`;
};
// Say that something went well, under `key`, and let it fade.
function idsOk(key, text) {
  const at = Date.now();
  IDS.said[key] = { text, tone: "ok", at };
  setTimeout(() => { if (IDS.said[key] && IDS.said[key].at === at) { delete IDS.said[key]; drawIds(); } }, IDS_FADE_MS);
}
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
    return `<div class="idform" data-form="replace" data-subject="${esc(idsFormKey())}"><label>The new token<input type="password" id="idstoken" autocomplete="off" spellcheck="false" aria-label="The new token"${busy ? " readonly" : ""}></label>`
      + `<span class="dim">${c.reads_only ? "GitHub is asked whether it can read every repo ticked here and cannot push there, before it is stored." : "GitHub is asked whether it can push to every repo ticked here before it is stored."} Refused, nothing changes and the token before it goes on working.</span>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
      + `<button type="button" class="btn primary" data-ids="replace-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : "Store it"}</button></div></div>`;
  }
  if (f.kind === "rename") {
    const now = (idsDetail(c.id) || {}).label || "";
    return `<div class="idform" data-form="rename" data-subject="${esc(idsFormKey())}"><label>Name it<input type="text" id="idsrename" data-keep="identity/rename" value="${esc(now)}" placeholder="work-pat" autocomplete="off" spellcheck="false" aria-label="The token's name"${busy ? " readonly" : ""}></label>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
      + `<button type="button" class="btn primary" data-ids="rename-go"${busy ? " disabled" : ""}>${busy ? "Saving…" : "Rename"}</button></div></div>`;
  }
  if (f.kind === "remove") {
    const r = idnRemoval(idsCred(c.id) || { id: c.id, repos: [] }, idsIdentity(IDS.open), IDS.repos, boxesRead());
    return `<div class="idform" data-form="remove" data-subject="${esc(idsFormKey())}"><div id="idsrmsays">${esc(r.says)}</div>`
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
  const t = idnTicks(c, idsDetail(c.id), listing, IDS.repos, boxesRead(), IDS.q[c.id], IDS.page[c.id], { identity: IDS.open, grants: IDS.grants });
  const notes = [
    listing === null ? "Asking GitHub what this identity reaches…" : "",
    IDS.listErr[IDS.open] ? `GitHub could not be asked what it reaches, so only what is ticked is listed: ${idnRefusal(IDS.listErr[IDS.open])}` : "",
    ...((listing && listing.notes) || []),
  ].filter(Boolean);
  const more = idnMore(listing, c.id);
  return `<div class="idticks" data-ticks="${esc(c.id)}"><div class="idtline"><input type="search" id="idsq-${esc(c.id)}" data-q="${esc(c.id)}" value="${esc(IDS.q[c.id] || "")}" placeholder="Search this token's repos" autocomplete="off" spellcheck="false" aria-label="Search this token's repos">`
    + `<span class="dim">Replacing keeps these ticks.${c.reads_only ? "" : " Removing first lists the boxes that would lose push access."}</span></div>`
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
  return `<div class="idform" data-form="add" data-subject="${esc(idsFormKey())}"><div class="idfields"><label>Name it<input type="text" id="idslabel" data-keep="identity/label" placeholder="work-pat" autocomplete="off" spellcheck="false" aria-label="A name for the token"${busy ? " readonly" : ""}></label>`
    + `<label>Token<input type="password" id="idstoken" autocomplete="off" spellcheck="false" aria-label="The token"${busy ? " readonly" : ""}></label></div>`
    + `<label class="idtick"><input type="checkbox" data-addreading${f.reading ? " checked" : ""}${busy ? " disabled" : ""}><span>For reading only: for a box you let read a repo and not push to it</span></label>`
    + `<span class="dim">${f.reading ? "Make it on GitHub as a fine-grained token with Contents: Read-only. " : ""}Tick the repos skein may use it for${can.length ? "" : `: no repo uses ${esc(row.name)} yet, so type the first`}. ${f.reading ? "GitHub is asked whether it can read each and cannot push there, and a token that can push is not stored." : "GitHub is asked whether it can push to each before it is stored."}</span>`
    + `<div class="idgrid">${can.map(s => `<label class="idtick"><input type="checkbox" data-addrepo="${esc(s)}"${f.repos.includes(s) ? " checked" : ""}><span class="mono idslug">${esc(s)}</span></label>`).join("")}</div>`
    + `<label>Other repos on GitHub<input type="text" id="idsmore" data-keep="identity/repos" placeholder="owner/name, owner/other" autocomplete="off" spellcheck="false" aria-label="Other repos on GitHub, as owner/name"${busy ? " readonly" : ""}></label>`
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
  return `<div class="idform" data-form="${kind}" data-subject="${esc(idsFormKey())}"><div class="idfields"><label>Name<input type="text" id="idsname" data-keep="identity/name" value="${v("name")}" placeholder="work" autocomplete="off" spellcheck="false" aria-label="The identity's name"${busy ? " readonly" : ""}></label>`
    + `<label>Commits as<input type="text" id="idscname" data-keep="identity/commit-name" value="${v("commit_name")}" placeholder="Your name" autocomplete="off" spellcheck="false" aria-label="The name on its commits"${busy ? " readonly" : ""}></label>`
    + `<label>Commit email<input type="text" id="idscemail" data-keep="identity/commit-email" value="${v("commit_email")}" placeholder="you@example.com" autocomplete="off" spellcheck="false" aria-label="The email on its commits"${busy ? " readonly" : ""}></label></div>`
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
    return `<div class="idform" data-form="app" data-subject="${esc(idsFormKey())}"><div id="idsappsays">${esc(a.says)}</div>`
      + `<div class="idfields"><label>App ID<input type="text" id="idsappid" data-keep="identity/app-id" inputmode="numeric" placeholder="123456" autocomplete="off" spellcheck="false" aria-label="The GitHub App's App ID"${busy ? " readonly" : ""}></label>`
      + `<label>Private key<input type="password" id="idsappkey" autocomplete="off" spellcheck="false" placeholder="the .pem file's contents" aria-label="The App's private key"${busy ? " readonly" : ""}></label>`
      + `<label>or its file<input type="file" data-appfile accept=".pem,application/x-pem-file" aria-label="The App's private key file"></label></div>`
      + `<span class="dim">The key is kept on this machine only, readable by skein alone, and is never shown again.</span>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
      + `<button type="button" class="btn primary" data-ids="app-go"${busy ? " disabled" : ""}>${busy ? "Asking GitHub…" : esc(a.button)}</button></div></div>`;
  }
  return `<div class="idform" data-form="app" data-subject="${esc(idsFormKey())}"><div id="idsappsays">${esc(a.says)}</div>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>${a.ready ? "Cancel" : "Close"}</button>`
    + (a.ready ? `<button type="button" class="btn primary" data-ids="app-go"${busy ? " disabled" : ""}>${busy ? "Saving…" : esc(a.button)}</button>` : "") + `</div></div>`;
}
// The read-only token's form: a new one typed in, or Forget said before it is done.
function idsReadForm() {
  const f = IDS.form;
  if (!f || (f.kind !== "read" && f.kind !== "readforget")) return "";
  const busy = IDS.busy === "read";
  if (f.kind === "readforget") {
    return `<div class="idform" data-form="readforget" data-subject="${esc(idsFormKey())}"><div id="idsreadsays">${esc(idnReadToken(IDS.grants).forget)}</div>`
      + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Keep it</button>`
      + `<button type="button" class="btn danger" data-ids="readforget-go"${busy ? " disabled" : ""}>${busy ? "Taking it back from the boxes…" : "Forget it"}</button></div></div>`;
  }
  return `<div class="idform" data-form="read" data-subject="${esc(idsFormKey())}"><label>${idnReadToken(IDS.grants).set ? "The new token" : "Token"}<input type="password" id="idsreadtoken" autocomplete="off" spellcheck="false" aria-label="The read-only token"${busy ? " readonly" : ""}></label>`
    + `<span class="dim">Give it read access only. It is kept on this machine, readable by skein alone, and is never shown again.</span>`
    + `<div class="idacts"><button type="button" class="btn" data-ids="cancel"${busy ? " disabled" : ""}>Cancel</button>`
    + `<button type="button" class="btn primary" data-ids="read-go"${busy ? " disabled" : ""}>${busy ? "Storing…" : "Store it"}</button></div></div>`;
}
// The question on a repo's row (`IDS.offer`): allow it on one of an identity's tokens and switch to
// that identity, or use another of its identity's tokens. Nothing is sent until a button is pressed.
function idsOfferLine(r) {
  const o = IDS.offer;
  if (!o || o.repo !== r.repo) return "";
  const busy = IDS.busy ? " disabled" : "";
  const b = (attrs, label) => `<button type="button" class="btn"${attrs}${busy}>${esc(label)}</button>`;
  let body = "";
  if (o.kind === "identity") {
    body = `<span>${esc(o.says)}</span>`
      + o.tokens.map((t, n) => b(` data-ids="allow" data-repo="${esc(r.repo)}" data-ident="${esc(o.to)}" data-slug="${esc(r.slug)}" data-cred="${esc(t.id)}" data-switch="1"`, n ? `Allow on ${t.name}` : "Allow and switch")).join("")
      + b(` data-fix="add" data-repo="${esc(r.repo)}" data-ident="${esc(o.to)}" data-slug="${esc(r.slug)}"`, "Add a token")
      + `<button type="button" class="btn quiet" data-ids="switch" data-repo="${esc(r.repo)}" data-to="${esc(o.to)}"${busy}>Switch anyway</button>`;
  } else {
    body = `<span>Use another of ${esc(r.identityName)}'s tokens for ${esc(r.repo)}. ${r.tokens.length ? "The one it uses now stays allowed for it, unused." : ""}</span>`
      + r.others.map(t => b(` data-ids="usetoken" data-repo="${esc(r.repo)}" data-ident="${esc(r.identity)}" data-slug="${esc(r.slug)}" data-cred="${esc(t.id)}"`, `Use ${t.name}`)).join("");
  }
  return `<div class="idoffer" data-offer="${esc(r.repo)}">${body}<button type="button" class="btn quiet" data-ids="offer-cancel">Cancel</button></div>`;
}

// The one button that fixes a problem (`idnTable`'s `status.fix`), wherever the problem is drawn.
function idsFixButton(fix) {
  if (!fix) return "";
  // `data-ident`, not `data-identity`, which is an identity's own line.
  const data = ["repo", "identity", "cred", "to", "slug"].filter(k => fix[k]).map(k => ` data-${k === "identity" ? "ident" : k}="${esc(fix[k])}"`).join("");
  return `<button type="button" class="btn${fix.kind === "recipe" ? " quiet" : ""}" data-fix="${esc(fix.kind)}"${data}>${esc(fix.label)}</button>`;
}

// A form's fields take no keys while it is being sent (`readonly`): it closes when that is done, and
// what was typed meanwhile would go with it.
function idsFormKey() {
  return IDS.form ? `${IDS.open}:${IDS.form.kind}:${IDS.form.cred}:${IDS.form.repo || ""}` : "";
}
// The open form, and what is typed in it, kept over a reload (typed.js): never a token or a key,
// which are typed again, nor the name typed to confirm a Remove. A form that closes or is changed for
// another takes its words with it.
const IDS_KEPT_FORMS = ["add", "new", "edit", "app", "rename"];
function idsKeepForm() {
  const f = IDS.form && IDS_KEPT_FORMS.includes(IDS.form.kind) ? IDS.form : null;
  if (f) FORM_WORDS.set("identity", { open: IDS.open, kind: f.kind, cred: f.cred, repos: f.repos, reading: !!f.reading });
  else FORM_WORDS.delete("identity");
  const of = `/${idsFormKey()}`;
  twForget(k => k.startsWith("identity/") && !(f && k.endsWith(of)));
}
{
  const kept = FORM_WORDS.get("identity");
  if (kept) { IDS.open = kept.open; IDS.form = { kind: kept.kind, cred: kept.cred, repos: kept.repos, reading: kept.reading }; }
}
function drawIds() {
  idsKeepForm();
  if (!idsEl || NX.setting !== "identities") return;
  // What is being typed survives a redraw, with the caret and the selection, through the page's one
  // redraw (redraw.js). A token passes through the page's fields and nowhere else. An open form is
  // a region with a subject of its own (`idsFormKey`): a field of one token's form is never carried
  // into another's, and a form opening or closing leaves the filter being typed in alone.
  const formKey = idsFormKey();
  const same = !!formKey && formKey === idsFormDrawn;
  idsFormDrawn = formKey;

  const now = Date.now();
  const rows = idnRows(IDS.grants, IDS.repos, IDS.filter, now);
  const n = ((IDS.grants && IDS.grants.identities) || []).length;
  // Not read is not none: nothing is counted, offered or called missing until skein can read them.
  const unread = idnUnread(IDS.grants);
  const table = IDS.grants ? idnTable(IDS.grants, IDS.repos, NX.boxes, now, IDS.probe) : [];
  const attn = IDS.grants ? idnAttention(table, IDS.grants, IDS.health, now) : [];
  let html = `<div class="phead"><h1>GitHub identities</h1><span class="dim" id="idssub">${IDS.grants && !unread ? `${n} identit${n === 1 ? "y" : "ies"}. ` : ""}A box acts as exactly one. Tokens are entered only here.</span>`
    + `<span class="pgrow"></span><input type="search" id="idsfilter" value="${esc(IDS.filter)}" placeholder="Filter identities and repos" autocomplete="off" spellcheck="false" aria-label="Filter identities and repos">`
    + `<button type="button" class="btn" id="idscheck"${IDS.probing ? " disabled" : ""}>${IDS.probing ? "Asking GitHub…" : "Check all now"}</button>`
    + `<button type="button" class="btn primary" data-ids="new" id="idsnew"${IDS.grants && !unread ? "" : " disabled"}>Add an identity</button></div>`;
  if (IDS.error) html += `<div class="note iderr" id="idserr">${esc(IDS.error)}</div>`;
  if (unread) html += `<div class="note iderr" id="idsunread">${esc(unread)}</div>`;
  html += idsSaid("top") + idsIdentityForm(null) + idsSaid(":new");
  html += `<div class="idpage">`;
  // Needs attention: one row per thing to fix, its one button beside it.
  if (attn.length) {
    html += `<section class="idsec" id="idsattn" aria-label="Needs attention"><div class="csub"><span class="lab">Needs attention</span></div>`
      + attn.map(a => `<div class="idatt ${a.tone}" data-attn="${esc(a.key)}">`
        + (a.repos.length ? `<span class="idattwho">${esc(a.repos.join(", "))}${a.boxes > 1 ? ` <span class="dim">· ${a.boxes} boxes</span>` : ""}</span>` : "")
        + `<span class="idattsays">${esc(a.says)}</span>${idsFixButton(a.fix)}${idsFixButton(a.also)}`
        + (a.fix && a.fix.kind === "recipe" && IDS.recipe ? `<span class="idattrecipe">${esc(a.fix.text)}</span>` : "") + `</div>`).join("") + `</section>`;
  }
  // The repos: which identity and token each uses, as menus, and a ✓ or what is wrong.
  const shown = idnTableFilter(table, IDS.filter);
  html += `<section class="idsec" aria-label="Repos"><div class="csub"><span class="lab">Repos</span><span class="grow"></span><span class="dim">${table.length} repo${table.length === 1 ? "" : "s"}</span></div><div id="idsuses" class="idtable">`;
  if (shown.length) html += `<div class="idtrow idthead" aria-hidden="true"><span>Repo</span><span>Identity</span><span>Token</span><span>Status</span></div>`;
  html += shown.map(r => {
    const busy = IDS.busy === "move";
    const idSel = r.slug
      ? `<select data-pickid="${esc(r.repo)}" aria-label="The identity ${esc(r.repo)} uses"${busy ? " disabled" : ""}>`
        + (r.identity || r.none ? "" : `<option value="" selected>Pick one…</option>`)
        + r.options.map(o => `<option value="${esc(o.id)}"${o.id === r.identity ? " selected" : ""}>${esc(o.label)}</option>`).join("")
        + `<option value="${IDN_NONE}"${r.none ? " selected" : ""}>No identity</option></select>`
      : `<span class="dim">Not needed</span>`;
    const tokSel = r.slug && r.identity && !r.unread
      ? (r.app ? `<span class="idapp">App${r.tokens.length ? ", then" : ""}</span>` : "")
        + `<select data-picktok="${esc(r.repo)}" data-ident="${esc(r.identity)}" data-slug="${esc(r.slug)}" aria-label="The token ${esc(r.repo)} pushes with"${busy ? " disabled" : ""}>`
        + (r.token ? "" : `<option value="" selected>${r.app ? "No token" : "None"}</option>`)
        + r.tokens.map(t => `<option value="${esc(t.id)}"${t.id === r.token ? " selected" : ""}>${esc(t.name)} · ${t.repos} repo${t.repos === 1 ? "" : "s"}</option>`).join("")
        + (r.others.length ? `<option value="__other">Allow on another of its tokens…</option>` : "")
        + `<option value="__add">Add a token for this repo…</option></select>`
      : `<span class="dim">—</span>`;
    const st = r.status;
    const status = st.tone === "ok" ? `<span class="idok" aria-label="Working">✓</span>`
      : `<span class="idstate ${st.tone}" title="${esc(st.says)}">${esc(st.short)}</span>${idsFixButton(st.fix)}${idsFixButton(st.also)}`;
    return `<div class="idtrow" data-use="${esc(r.repo)}"><span class="idtrepo"><button type="button" class="idur" data-repo="${esc(r.repo)}">${esc(r.repo)}</button>`
      + (r.slug && r.slug.toLowerCase() !== r.repo.toLowerCase() ? `<span class="mono dim idtslug">${esc(r.slug)}</span>` : "") + `</span>`
      + `<span class="idtid">${idSel}</span><span class="idttok">${tokSel}</span><span class="idtstat">${status}</span>`
      + idsOfferLine(r) + `${idsSaid(`move:${r.repo}`)}</div>`;
  }).join("");
  if (!table.length) html += `<div class="note">${IDS.grants ? "No repo is added yet." : ""}</div>`;
  else if (!shown.length) html += `<div class="note">No repo matches.</div>`;
  html += `</div></section>`;
  // The identities.
  html += `<section class="idsec" aria-label="Identities"><div class="csub"><span class="lab">Identities</span></div><div class="idlist" id="idslist">`;
  if (!IDS.grants) html += `<div class="note">${IDS.asked ? "" : "Reading your GitHub identities…"}</div>`;
  else if (unread) html += `<div class="note">They are listed here once skein can read them.</div>`;
  else if (!n) html += `<div class="note" id="idsnone">skein holds no GitHub identity yet, so no box can reach GitHub. Add an identity, then add a token to it.</div>`;
  else if (!rows.length) html += `<div class="note">No identity matches.</div>`;
  for (const r of rows) {
    const open = r.id === IDS.open;
    html += `<button type="button" class="idrow${open ? " on" : ""}" data-identity="${esc(r.id)}" aria-expanded="${open}"><span class="idar">${open ? "▾" : "▸"}</span>`
      + `<span class="mono idname">${esc(r.name)}</span>`
      + (open ? `<span class="idwho">${esc(`commits as ${r.who} · ${r.used}`)}</span>` : `<span class="idholds">${esc(r.holds)}</span><span class="idused">${esc(r.used)}</span>`)
      + `<span class="idstate ${r.tone}">${esc(r.state)}</span></button>`;
    if (!open) continue;
    html += `<div class="idopen" data-open="${esc(r.id)}"><div class="idacts idhead"><span class="dim">${r.login ? `Answers on GitHub as ${esc(r.login)}.` : "skein has not been able to ask GitHub which account it is."}</span><span class="pgrow"></span>`
      + (idnApp(r.id, IDS.grants).can ? `<button type="button" class="btn" data-ids="app">${esc(idnApp(r.id, IDS.grants).offer)}</button>` : "")
      + `<button type="button" class="btn" data-ids="edit">Edit</button>`
      + `<button type="button" class="btn" data-ids="add">Add a token</button></div>${idsIdentityForm(idsIdentity(r.id))}${idsSaid(":edit")}${idsAppForm(r)}${idsSaid(":app")}${idsAddForm(r)}${idsSaid("add")}`;
    if (!r.creds.length) html += `<div class="note">It holds no credential, so its repos' boxes cannot push.</div>`;
    for (const c of r.creds) {
      html += `<div class="idcred" data-cred="${esc(c.id)}"><div class="idcl"><span class="idct">${esc(c.title)}</span>${c.covers ? `<span class="dim idcovers">${esc(c.covers)}</span>` : ""}<span class="idstate ${c.tone}">${esc(c.state)}</span><span class="pgrow"></span>`
        + (c.token ? `<button type="button" class="btn quiet" data-ids="rename" data-cred="${esc(c.id)}">Rename</button><button type="button" class="btn" data-ids="replace" data-cred="${esc(c.id)}">Replace token</button><button type="button" class="btn danger" data-ids="remove" data-cred="${esc(c.id)}">Remove</button>` : "")
        + `</div><span class="idsays">${esc(c.says)}</span>`
        + (c.id === "app" ? idsInstallLine() : "")
        + (c.link ? `<span class="idsso">${idsLink(c.link)} <span class="dim">${esc(c.link.note)}</span></span>` : "")
        + `${idsForm(c)}${idsSaid(c.id)}`
        + (c.ticks ? idsTicks(idsCred(c.id)) : "") + `</div>`;
    }
    html += `</div>`;
  }
  html += `</div></section>`;
  const given = idnGrants(IDS.grants, now);
  const givenUnread = idnGrantsUnread(IDS.grants);
  html += `<section class="idsec" aria-label="Access you gave for a while"><div class="csub"><span class="lab">Access you gave for a while</span></div><div id="idsgrants">`
    + (given.length ? given.map(g => `<div class="iduse" data-grant="${esc(g.box)}"><span class="idul"><span><span class="mono">${esc(g.box)}</span> ${esc(g.may)} <span class="mono">${esc(g.repo)}</span></span>`
      + `<span class="dim">${esc(g.left)}</span><span class="pgrow"></span><button type="button" class="btn" data-ids="end" data-box="${esc(g.box)}" data-repo="${esc(g.repo)}">End now</button></span></div>`).join("")
      : givenUnread ? `<div class="note iderr" id="idsgrantsunread">${esc(givenUnread)}</div>`
      : `<div class="note">No box has access to another repo from you.</div>`) + `</div>`;
  // Standing grants for a pair of repos (SKEIN-1702): withdrawn on their own, each box's access
  // above left as it is.
  const pairs = idnPairs(IDS.grants);
  const pairsUnread = idnPairsUnread(IDS.grants);
  if (pairsUnread) html += `<div class="note iderr" id="idspairsunread">${esc(pairsUnread)}</div>`;
  if (pairs.length) {
    html += `<div id="idspairs">`
      + pairs.map(p => `<div class="iduse" data-pair="${esc(`${p.from} ${p.repo}`)}"><span class="idul"><span>Every box of <span class="mono">${esc(p.from)}</span> may push to <span class="mono">${esc(p.repo)}</span></span>`
        + `<span class="dim">${p.granted ? `Since ${esc(localStamp(p.granted))}. ` : ""}A box that asks is let in without asking you.</span>`
        + `<span class="pgrow"></span><button type="button" class="btn" data-ids="withdraw" data-from="${esc(p.from)}" data-repo="${esc(p.repo)}">Withdraw</button></span></div>`).join("") + `</div>`;
  }
  html += `</section>`;
  const rt = idnReadToken(IDS.grants);
  html += `<section class="idsec" aria-label="Read-only token"><div class="csub"><span class="lab">Read-only token</span><span class="grow"></span><span class="idstate ${rt.tone}" id="idsreadstate">${esc(rt.state)}</span></div>`
    + `<div class="iduse" id="idsread"><span class="idul"><span class="dim" id="idsreadline">${esc(rt.says)}</span>`
    + (IDS.grants ? `<span class="pgrow"></span>${rt.set ? `<button type="button" class="btn danger" data-ids="readforget">Forget</button>` : ""}`
      + `<button type="button" class="btn" data-ids="read">${esc(rt.offer)}</button>` : "")
    + `</span>${idsReadForm()}${idsSaid(":read")}</div></section>`;
  html += `</div>`;
  // The key's file field is the same element across a redraw of the same form, not a copy: a
  // file chosen while a redraw lands (an answer arriving with the picker open) is otherwise chosen
  // on an element no longer on the page, whose change reaches nothing and the choice is lost.
  const file = same ? idsEl.querySelector(".idform input[data-appfile]") : null;
  redraw(idsEl, html);
  if (file) idsEl.querySelector(".idform input[data-appfile]")?.replaceWith(file);
  idsBringIntoView();
  idsWatchInstall();
}

// ---------- the writes ----------
// `token` is what is known of a token being sent, for a refusal that may be an organisation's
// approval (`idnOrgPending`): the open identity's `login` and whether the token typed is `classic`.
async function idsSend(url, opts, token) {
  try { return await ask(url, opts); } catch (e) {
    if (!e.status) throw e;
    // GitHub's address for authorising the token, when the refusal came with one. Read here and
    // drawn as a link; never fetched.
    const sso = idnSsoUrl(e.answer.sso_url);
    throw Object.assign(new Error(idnRefusal(e.message, sso, token)), { link: idnSsoLink(e.message, sso, "", Date.now()) });
  }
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
    await idsSend("/api/fleet/git-credentials", { method: "POST", json: made.body });
    // A tick under an identity the repo does not use does nothing for its boxes: said, with the
    // switch offered, and kept until it is answered (SKEIN-1986).
    const effect = on ? idnTickEffect(IDS.open, slug, IDS.repos, IDS.grants, !!c.reads_only) : null;
    if (effect && !effect.to) idsOk(credId, `Ticked ${slug}. ${effect.says}`);
    else if (effect) IDS.said[credId] = { text: `Ticked ${slug}. ${effect.says}`, tone: "wait", offer: effect };
    else idsOk(credId, on ? `Ticked ${slug}. Its boxes are being given the token.` : `Unticked ${slug}. The token is being taken back from its boxes.`);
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
    await idsSend("/api/fleet/git-credentials", { method: "POST", json: { id: credId, token } }, idsAsked(token));
    IDS.form = null;
    idsOk(credId, "Replaced. Its ticks are as they were.");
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
    const bare = idnRemoval(idsCred(credId) || { id: credId, repos: [] }, idsIdentity(IDS.open), IDS.repos, NX.boxes).bare;
    const d = await idsSend(`/api/fleet/git-credentials/${encodeURIComponent(credId)}`, { method: "DELETE", json: { name: typed.trim() } });
    const problems = [...new Set((d && d.problems) || [])];
    IDS.form = null;
    // The repos left with no token are rows of Needs attention once the identities are read again,
    // so the notice only counts them.
    const left = bare.length ? ` ${bare.length === 1 ? `${bare[0]} now has no token.` : `${bare.length} repos now have no token: ${bare.join(", ")}.`} Each is under Needs attention.` : "";
    if (problems.length) IDS.said.top = { text: `Token removed.${left} Some boxes could not be told:\n${problems.join("\n")}`, tone: "bad" };
    else idsOk("top", left ? `Token removed.${left}` : "Token removed, and taken back from every box.");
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
  const made = idnAddBody({ label, repos: f.repos, typed, hasToken: !!(field && field.value.trim()), identity: IDS.open, reading: !!f.reading }, taken);
  if (made.problem) { IDS.said.add = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = "add";
  delete IDS.said.add;
  drawIds();
  try {
    const token = document.getElementById("idstoken").value.trim();
    await idsSend("/api/fleet/git-credentials", { method: "POST", json: { ...made.body, token } }, idsAsked(token));
    IDS.form = null;
    idsOk("add", made.body.reads_only ? `Added as ${made.body.id}, for reading only. A box gets it once you let it read ${made.body.repos.join(" or ")}.`
      : `Added as ${made.body.id}. Its repos' boxes are being given it.`);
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
    const now = await idsSend(url, { method: "POST", json: made.body });
    IDS.form = null;
    if (was) idsOk(key, "Saved. Its repos and tokens are as they were; a box that is running commits as before until it restarts.");
    else {
      idsOk("top", `${(now && now.name) || made.body.name} is added. It holds nothing yet: open it and add a token.`);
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
    idsOk(":app", "The GitHub App is under this identity now. Its repos' boxes are being given what it allows.");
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
    const app = await idsSend("/api/fleet/github-app", { method: "POST", json: made.body });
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
  const showing = settingShown("identities");
  if (!holds || !showing || !idnAppInstall(IDS.grants, IDS.listing[open], IDS.listErr[open]).watch || IDS.listing[open] === null) {
    if (idsInstallTimer && (!holds || !showing)) { clearTimeout(idsInstallTimer); idsInstallTimer = 0; }
    return;
  }
  if (idsInstallTimer) return;
  idsInstallTimer = setTimeout(async () => {
    idsInstallTimer = 0;
    if (IDS.open !== open) return;
    try {
      const got = await ask(`/api/github/repos?identity=${encodeURIComponent(open)}`, { method: "GET" });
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
// Switch repo `repo` to identity `to`, or to none (`IDN_NONE`), from its Identity menu or a button
// that offers it. Said once
// it is done, at the top, and gone in a moment; a refusal is said on the repo's row.
async function idsMoveRepo(repo, to) {
  const key = `move:${repo}`;
  if (!to || IDS.busy) return;
  IDS.busy = "move";
  IDS.offer = null;
  delete IDS.said[key];
  for (const k of Object.keys(IDS.said)) if (IDS.said[k] && IDS.said[k].offer && IDS.said[k].offer.repo === repo) delete IDS.said[k];
  drawIds();
  try {
    const none = to === IDN_NONE;
    await idsSend(`/api/repos/${encodeURIComponent(repo)}/settings`, { method: "POST", json: { identity: none ? "" : to } });
    idsOk("top", none ? `${repo} is set to No identity. Its boxes get no GitHub token; running boxes keep committing as before until they restart.`
      : `${repo} now uses ${idnIdentityName(IDS.grants, to)}. New boxes get it now; running boxes keep committing as before until they restart.`);
  } catch (e) {
    IDS.said[key] = { text: `Not switched: ${e.message}`, tone: "bad" };
  }
  IDS.busy = "";
  await loadIds();
}
// Make repo `slug` push with token `to` of its identity: allow it there first if it is not yet
// (a tick), then record it as the repo's token. Nothing is unticked (`idnPickToken`).
async function idsPickToken(repo, identity, slug, to) {
  const key = `move:${repo}`;
  const made = idnPickToken(IDS.grants, identity, slug, to);
  if (made.problem) { IDS.said[key] = { text: made.problem, tone: "bad" }; drawIds(); return; }
  if (IDS.busy) return;
  IDS.busy = "move";
  delete IDS.said[key];
  drawIds();
  try {
    if (made.tick) await idsSend("/api/fleet/git-credentials", { method: "POST", json: made.tick });
    await idsSend(`/api/repos/${encodeURIComponent(repo)}/settings`, { method: "POST", json: { token: made.token } });
    const kept = made.kept.length ? ` ${made.kept.map(k => k[0].toUpperCase() + k.slice(1)).join(", ")} ${made.kept.length === 1 ? "stays" : "stay"} allowed for ${repo}, unused.` : "";
    idsOk("top", `${repo} now uses ${made.name}.${kept} Its boxes are being given it.`);
  } catch (e) {
    IDS.said[key] = idsRefused(e, "Not saved: ");
  }
  IDS.busy = "";
  await loadIds();
}
const idsIdentityOf = id => idsIdentity(id) || { credentials: [] };
// Allow repo `slug` on token `cred` of identity `identity` (tick it), and then, with `andSwitch`,
// switch the repo to that identity.
async function idsAllow(repo, identity, slug, cred, andSwitch) {
  const key = `move:${repo}`;
  const c = (idsIdentityOf(identity).credentials || []).find(x => x.id === cred);
  if (!c || IDS.busy) return;
  const made = idnTickBody(c, idsDetail(cred), slug, true);
  IDS.busy = "move";
  delete IDS.said[key];
  drawIds();
  try {
    await idsSend("/api/fleet/git-credentials", { method: "POST", json: made.body });
    if (andSwitch) await idsSend(`/api/repos/${encodeURIComponent(repo)}/settings`, { method: "POST", json: { identity } });
    IDS.offer = null;
    const name = idnTokenName(c, idsDetail(cred)).ref;
    idsOk("top", andSwitch
      ? `${repo} now uses ${idnIdentityName(IDS.grants, identity)}, allowed on its ${name}. New boxes get it now; running boxes keep committing as before until they restart.`
      : `${repo} is allowed on ${name}. Its boxes are being given it.`);
  } catch (e) {
    IDS.said[key] = idsRefused(e, "Not saved: ");
  }
  IDS.busy = "";
  await loadIds();
}
// Rename a token, sending its ticks as they are and no token.
async function idsRename(credId) {
  const c = idsCred(credId);
  if (!c) return;
  const made = idnRenameBody(c, idsDetail(credId), (document.getElementById("idsrename") || {}).value || "");
  if (made.problem) { IDS.said[credId] = { text: made.problem, tone: "bad" }; drawIds(); return; }
  IDS.busy = credId;
  delete IDS.said[credId];
  drawIds();
  try {
    await idsSend("/api/fleet/git-credentials", { method: "POST", json: made.body });
    IDS.form = null;
    idsOk(credId, `Renamed ${made.body.label}.`);
  } catch (e) {
    IDS.said[credId] = idsRefused(e, "Not renamed: ");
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
    await idsSend("/api/fleet/git-read-token", { method: "POST", json: { token: document.getElementById("idsreadtoken").value.trim() } });
    IDS.form = null;
    idsOk(":read", was ? "Replaced. The boxes are being given the new one." : "Stored. The boxes are being given it.");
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
    const d = await idsSend("/api/fleet/git-read-token", { method: "POST", json: { token: "" } });
    const problems = (d && d.problems) || [];
    IDS.form = null;
    if (problems.length) IDS.said[":read"] = { text: `Forgotten on this machine, but:\n${[...new Set(problems)].join("\n")}`, tone: "bad" };
    else idsOk(":read", "Forgotten, and taken back from every box.");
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
    IDS.probe = await idsSend("/api/fleet/git-probe", { method: "POST" });
    const said = idnProbe(IDS.probe);
    if (said.tone === "ok") idsOk("top", said.text);
    else IDS.said.top = { text: said.text, tone: said.tone };
  } catch (e) {
    IDS.said.top = { text: `The check did not run: ${e.message}`, tone: "bad" };
  }
  IDS.probing = false;
  drawIds();
}
async function idsWithdrawPair(from, repo) {
  try {
    await idsSend("/api/fleet/git-pairs/withdraw", { method: "POST", json: { from, repo } });
    idsOk("top", `A box of ${from} that asks to push to ${repo} is put to you again. Boxes already let in keep their access until you end it.`);
  } catch (e) {
    IDS.said.top = { text: `Every box of ${from} may still push to ${repo}: ${e.message}`, tone: "bad" };
  }
  await loadIds();
}

async function idsEndGrant(box, repo) {
  const g = ((IDS.grants && IDS.grants.grants) || []).find(x => x.box === box && x.repo === repo);
  try {
    await idsSend(`/api/fleet/git-grants/${encodeURIComponent(box)}/${encodeURIComponent(repo)}`, { method: "DELETE" });
    idsOk("top", `${box} can no longer ${g && g.reads_only ? "read" : "push to"} ${repo}.`);
  } catch (e) {
    IDS.said.top = { text: `${box} still has its access to ${repo}: ${e.message}`, tone: "bad" };
  }
  await loadIds();
}

// Open this page from another at one of its forms: `form` as in `IDS.form`, or "" for the identity's
// own lines. What is asked for is brought into view when the identities have been read, since until
// then there is nothing to open.
const IDS_FIRST_FIELD = { new: "#idsname", add: "#idslabel", app: "#idsappid" };
function idsOpenAt(form, identity = "") {
  if (identity && IDS.open !== identity) { IDS.open = identity; IDS.q = {}; IDS.page = {}; }
  for (const k of ["add", ":new", ":edit", ":app"]) delete IDS.said[k];
  IDS.filter = "";
  IDS.form = form ? { kind: form, cred: "", repos: [] } : null;
  IDS.into = IDS_FIRST_FIELD[form] || `.idrow[data-identity="${CSS.escape(identity)}"]`;
  go("settings", "identities");
}
function idsBringIntoView() {
  const el = IDS.into && IDS.grants && idsEl.querySelector(IDS.into);
  if (!el) return;
  IDS.into = "";
  el.scrollIntoView({ block: "center" });
  el.focus();
}

// What a fix button does (`idsFixButton`): the form or the menu that fixes it, opened where it is,
// or the switch made at once. `d` is the button's dataset, or the same names from a menu.
function idsFix(f) {
  const d = { ...f, identity: f.ident || f.identity };
  const into = sel => { const el = idsEl.querySelector(sel); if (el) { el.scrollIntoView({ block: "center" }); el.focus(); } return el; };
  if (d.fix === "switch") { idsMoveRepo(d.repo, d.to); return; }
  if (d.fix === "none") { idsMoveRepo(d.repo, IDN_NONE); return; }
  if (d.fix === "allow") { idsAllow(d.repo, d.identity, d.slug, d.cred, false); return; }
  if (d.fix === "recipe") { IDS.recipe = !IDS.recipe; drawIds(); return; }
  if (d.fix === "pick") {
    if (IDS.filter && !idnTableFilter(idnTable(IDS.grants, IDS.repos, NX.boxes, Date.now(), IDS.probe), IDS.filter).some(r => r.repo === d.repo)) { IDS.filter = ""; drawIds(); }
    const sel = into(`select[data-pickid="${CSS.escape(d.repo)}"]`);
    try { sel && sel.showPicker && sel.showPicker(); } catch { /* the menu is focused; a key opens it */ }
    return;
  }
  if (d.fix !== "add" && d.fix !== "replace") return;
  // The identity that holds it is opened, its form with it, and the filter cleared if it hid it.
  if (IDS.open !== d.identity) { IDS.open = d.identity; IDS.q = {}; IDS.page = {}; for (const k of ["add", ":edit", ":app"]) delete IDS.said[k]; }
  if (IDS.filter && !idnRows(IDS.grants, IDS.repos, IDS.filter, Date.now()).some(r => r.id === d.identity)) IDS.filter = "";
  IDS.form = d.fix === "add" ? { kind: "add", cred: "", repos: d.slug ? [d.slug] : [] } : { kind: "replace", cred: d.cred, repos: [] };
  delete IDS.said[d.fix === "add" ? "add" : d.cred];
  drawIds();
  loadIdsListing(d.identity);
  into(d.fix === "add" ? "#idslabel" : "#idstoken");
}

if (idsEl) {
  idsEl.addEventListener("click", e => {
    if (e.target.closest("#idscheck")) { idsCheckAll(); return; }
    const row = e.target.closest(".idrow[data-identity]");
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
    const fix = e.target.closest("[data-fix]");
    if (fix) { idsFix(fix.dataset); return; }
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
    } else if (what === "rename") {
      IDS.form = { kind: "rename", cred, repos: [] };
      delete IDS.said[cred];
      drawIds();
      document.getElementById("idsrename")?.select();
    } else if (what === "switch") idsMoveRepo(act.dataset.repo, act.dataset.to);
    else if (what === "offer-cancel") { IDS.offer = null; drawIds(); }
    else if (what === "allow") idsAllow(act.dataset.repo, act.dataset.ident, act.dataset.slug, act.dataset.cred, !!act.dataset.switch);
    else if (what === "usetoken") { IDS.offer = null; idsPickToken(act.dataset.repo, act.dataset.ident, act.dataset.slug, act.dataset.cred); }
    else if (what === "read" || what === "readforget") {
      IDS.form = { kind: what, cred: "", repos: [] };
      delete IDS.said[":read"];
      drawIds();
      if (what === "read") document.getElementById("idsreadtoken")?.focus();
    } else if (what === "read-go") idsStoreRead();
    else if (what === "readforget-go") idsForgetRead();
    else if (what === "new-go" || what === "edit-go") idsSaveIdentity(what.slice(0, -3));
    else if (what === "app-go") { if (idnApp(IDS.open, IDS.grants).setup) idsSetUpApp(); else idsUseApp(); }
    else if (what === "rename-go") idsRename(cred);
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
    if (t.dataset.pickid) {
      if (t.value === IDN_NONE) { idsMoveRepo(t.dataset.pickid, IDN_NONE); return; }
      const row = idnTable(IDS.grants, IDS.repos, NX.boxes, Date.now(), IDS.probe).find(r => r.repo === t.dataset.pickid);
      const offer = t.value && row ? idnSwitchOffer(row, t.value, IDS.grants) : null;
      if (offer && offer.now) { IDS.offer = null; idsMoveRepo(t.dataset.pickid, t.value); }
      else if (offer) { IDS.offer = { repo: t.dataset.pickid, kind: "identity", ...offer }; drawIds(); }
      return;
    }
    if (t.dataset.picktok) {
      if (t.value === "__other") { IDS.offer = { repo: t.dataset.picktok, kind: "token" }; drawIds(); }
      else if (t.value === "__add") idsFix({ fix: "add", repo: t.dataset.picktok, identity: t.dataset.ident, slug: t.dataset.slug });
      else if (t.value) idsPickToken(t.dataset.picktok, t.dataset.ident, t.dataset.slug, t.value);
      return;
    }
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
    if (t.dataset.addreading !== undefined && IDS.form) { IDS.form.reading = t.checked; drawIds(); return; }
    if (t.dataset.addrepo && IDS.form) {
      IDS.form.repos = t.checked ? [...IDS.form.repos, t.dataset.addrepo] : IDS.form.repos.filter(s => s !== t.dataset.addrepo);
      idsKeepForm();
    }
  });
  idsEl.addEventListener("keydown", e => {
    if (e.key !== "Enter" || !IDS.form) return;
    if (["idsname", "idscname", "idscemail"].includes(e.target.id)) { e.preventDefault(); idsSaveIdentity(IDS.form.kind); return; }
    if (["idsappid", "idsappkey"].includes(e.target.id)) { e.preventDefault(); idsSetUpApp(); return; }
    if (e.target.id === "idsreadtoken") { e.preventDefault(); idsStoreRead(); return; }
    if (e.target.id === "idsrename") { e.preventDefault(); idsRename(IDS.form.cred); return; }
    if (e.target.id === "idsrmtyped") { e.preventDefault(); idsRemove(IDS.form.cred); return; }
    if (e.target.id !== "idstoken" && e.target.id !== "idsmore") return;
    e.preventDefault();
    if (IDS.form.kind === "replace") idsReplace(IDS.form.cred); else if (IDS.form.kind === "add") idsAdd();
  });
}
