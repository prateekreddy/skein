// ---------- a repo's page (SKEIN-1604, screen 4; Remove is screen 11) ----------
//
// Its boxes with branch, what each has not pushed and its disk; its settings, each saying when it
// takes effect (cockpit/src/repopage.mjs's `REPO_SETTING_WHEN`); and Remove, which says what goes
// before it is pressed. The routes are the existing ones: `GET /api/repos` for the record,
// `GET /api/repos/<id>/kinds`, `POST /api/repos/<id>/settings` for the base branch, the kinds and a
// machine-only repo's identity (`identity` and `identity_reads_only`, from the identities in
// `GET /api/fleet/git-grants`) and its work tracking (`sync_connection` and `plane_project`, from
// the connections in `GET /api/sync`), `GET` and `POST /api/repos/<id>/ci-builds` for its CI build
// folders and their size cap (SKEIN-1478),
// `GET /api/boxes/<name>/unpushed` per box, `POST /api/boxes/<name>/restart`, and
// `DELETE /api/repos/<id>` with `{"name": <typed>}`, which deletes the repo's boxes first and is
// refused unless the repo's id was typed, and `POST /api/repos/<id>/archive` with
// `{"archived": true|false}` (SKEIN-1657), the safe step Remove offers beside itself: it stops the
// repo's boxes and keeps everything, and no box of it starts until it is unarchived.
//
// A repo in a move (SKEIN-1774, `docs/designs/move-a-repo.md` §6 and "Never running on both"),
// read off the record by `repoMove`: on the machine it left, the code the import there ended with
// is typed in and recorded (`POST /api/repos/<id>/record-arrival` with `{"code"}`), which answers
// the code that starts it there; once recorded it reads "moved to", lists what the copy left here
// holds and its disk (`GET /api/repos/<id>/copy-left-behind`), and offers Bring it back here and
// Delete the copy here (`POST /api/repos/<id>/bring-back` and `…/delete-copy` with `{"name"}`), each
// in a dialog that says its cost and takes the name typed again. On the machine it reached, the code
// to carry back and a field for the answer (`POST /api/repos/<id>/finish-arrival` with `{"code"}`).
// Each route is the command's own function; the command itself is not shown, because there is no
// `skein` on the host or in a box shell to type it into (SKEIN-1939).
//
// A repo that lives only on this machine whose master copy moved a branch backwards (SKEIN-1695),
// read off the record's `moved_back` by `repoMovedBack`: a notice per branch above its boxes, with
// the command that puts the old tip back, Check again (`POST /api/repos/<id>/check-master`, which
// fetches the master copy now and clears the notice once the old tip is back), and Accept
// (`POST /api/repos/<id>/accept-history` with `{"branch", "now"}`), which moves the mirror to the
// new history and clears it.
//
// Beside each box's Push branch, "Save to this Mac" (SKEIN-1658): the box's branches no remote
// has, bundled by `POST /api/boxes/<name>/bundle` and saved by the browser (`saveBoxToMac`, in
// box-settings.js). Each box's save is its own press with its own line, and Remove neither waits
// on one nor asks for one.
const repoEl = document.getElementById("repopage");
// What the page knows about the repo on screen: its record, its kinds, each box's unpushed answer
// (by name; absent while asking), what was last said under each setting, and Remove's own state.
let RP = { id: "", rec: null, kinds: null, ids: null, losses: {}, said: {}, restart: {}, rm: { open: false, typed: "", busy: false, said: "" } };
let archiveBusy = false;
// The move's own state, for the repo on screen: the code typed, the press in flight, what was last
// said, the copy left here as the server listed it, and which dialog is open ("back" or "del").
const repoMvFresh = id => ({ id, code: "", busy: false, said: null, copy: null, open: "", typed: "", dsaid: "" });
let repoMv = repoMvFresh("");
// Each box's save from the Remove dialog, by name: `{ busy, text, tone }`. Cleared when it closes.
let repoSaves = {};
let repoTicket = 0;
// Moved at the start and at the end of each save to the record, so a read of it can tell that a
// save overlapped it: that save's answer is newer than the read's, and the read must not be drawn
// over it (SKEIN-1779, opening the page already on screen while its identity was being saved).
let repoWrites = 0;
// The moved-backwards notice's own state: the press in flight ("check" or a branch) and what was
// last said under it.
let repoBack = { id: "", busy: "", said: null };

function openRepo(id) {
  if (!id) return;
  if (RP.id !== id) RP = { id, rec: null, kinds: null, ids: null, losses: {}, said: {}, restart: {}, rm: { open: false, typed: "", busy: false, said: "" } };
  go("repo", id);
  loadRepoPage(id);
}
async function loadRepoPage(id) {
  const ticket = ++repoTicket;
  const wrote = repoWrites;
  renderRepo();
  let repos = null, kinds = null, sync = null, unread = "";
  try {
    [repos, kinds, sync] = await Promise.all([
      readOrWhy("/api/repos").catch(e => { unread = e.message; return null; }),
      readJson(`/api/repos/${encodeURIComponent(id)}/kinds`).catch(() => null),
      readJson("/api/sync").catch(() => null),
    ]);
  } catch { /* each says its own */ }
  if (ticket !== repoTicket || RP.id !== id) return;
  // A list that was not read says nothing about this repo: the record in hand stays, and with none
  // the page says why (`RP.unread`) and not that the repo is gone.
  RP.unread = unread;
  if (Array.isArray(repos)) { if (wrote === repoWrites || !RP.rec) RP.rec = repos.find(r => r.id === id) || false; }
  else if (!RP.rec) RP.rec = null;
  RP.kinds = kinds;
  if (repoMv.id !== id) repoMv = repoMvFresh(id);
  RP.sync = sync && Array.isArray(sync.connections) ? sync.connections : null;
  renderRepo();
  const mv = repoMove(RP.rec);
  if (mv && mv.kind === "moved") askCopyLeftBehind(id);
  // The identities it can be given, for its identity row, and whether the one it has is still there.
  if (RP.rec) {
    const grants = await readJson("/api/fleet/git-grants").catch(() => null);
    if (ticket !== repoTicket || RP.id !== id) return;
    // Not read, an identity it has is not called gone: `RP.ids` stays unread for it, and for every
    // repo when skein said it cannot read them, with what it said in `RP.idsUnread`.
    RP.idsUnread = idnUnread(grants);
    RP.ids = grants && Array.isArray(grants.identities) ? grants.identities : RP.idsUnread || (RP.rec.identity && !RP.rec.machine_only) ? null : [];
    renderRepo();
    readRepoCiBuilds(id);
  }
  askRepoLosses(id);
}
// Each box asked once per opening, one at a time: a running box answers from inside it, and the
// page should not ask every box of a large repo at once.
async function askRepoLosses(id) {
  const rows = repoBoxRows(NX.boxes, id, { groupOf, labelOf, railDot });
  for (const r of rows) {
    delete RP.losses[r.name];
  }
  renderRepo();
  for (const r of rows) {
    let u;
    try {
      const resp = await fetch(`/api/boxes/${encodeURIComponent(r.name)}/unpushed`);
      u = resp.ok ? await resp.json() : { known: false, why: ((await resp.text()) || resp.statusText).trim() };
    } catch (e) { u = { known: false, why: e.message }; }
    if (RP.id !== id) return;
    RP.losses[r.name] = u;
    renderRepo();
  }
}

function repoSettingRow(key, label, control, extra = "") {
  const said = RP.said[key];
  return `<div class="rpset" data-row="${key}"><div class="rpsk"><span class="rpsl">${esc(label)}</span>${control}</div>`
    + `<span class="rpwhen">${esc(REPO_SETTING_WHEN[key] || "")}</span>${extra}`
    + `<div class="rpsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said="${key}" aria-live="polite">${esc((said && said.text) || "")}</div></div>`;
}
// Its CI, said quietly when skein cannot read it (`repoCi`, SKEIN-1920); nothing when it can.
function repoCiRow(rec) {
  const ci = repoCi(rec);
  if (!ci) return "";
  return `<div class="rpset" data-row="ci"><div class="rpsk"><span class="rpsl">CI</span><span class="dim">${esc(ci.label)}</span></div>`
    + `<span class="rpwhen" id="rpcisays">${esc(ci.says)}</span>`
    + (ci.grant ? `<span class="rpwhen" id="rpcigrant">${esc(ci.grant)}</span>` : "") + `</div>`;
}

function repoKindsControl() {
  const k = RP.kinds;
  if (!k || !Array.isArray(k.known)) return `<span class="dim">not read</span>`;
  const on = new Set(k.chosen || k.detected || []);
  return `<span class="rpkinds">${k.known.map(x => `<label><input type="checkbox" data-kind="${esc(x)}"${on.has(x) ? " checked" : ""}> ${esc(x)}</label>`).join("")}</span>`;
}
// A repo that lives only on this machine: the identity it acts as on GitHub, if any, and whether
// for reading only (`repoLocalIdentity`). Saved through its settings route.
function repoLocalIdentityRow() {
  if (RP.idsUnread) {
    const id = RP.rec.identity || "";
    return repoSettingRow("local_identity", "GitHub identity", id ? `<span class="mono">${esc(id)}</span>` : `<span class="dim">None</span>`,
      `<span class="rphint bad" id="rplidsays">${esc(RP.idsUnread)}</span>`);
  }
  if (!RP.ids) return repoSettingRow("local_identity", "GitHub identity", `<span class="dim">asking which identities there are…</span>`);
  const li = repoLocalIdentity(RP.rec, RP.ids);
  const pick = `<select id="rplid" aria-label="GitHub identity its boxes act as"><option value=""${li.id ? "" : " selected"}>None</option>`
    + li.choices.map(c => `<option value="${esc(c.id)}"${c.id === li.id ? " selected" : ""}>${esc(c.label)}</option>`).join("") + `</select>`;
  const how = li.id ? `<select id="rplaccess" aria-label="How much of it"><option value="full"${li.reads ? "" : " selected"}>in full</option>`
    + `<option value="read"${li.reads ? " selected" : ""}>for reading only</option></select>` : "";
  return repoSettingRow("local_identity", "GitHub identity", `<span class="rplid">${pick}${how}</span>`,
    `<span class="rphint" id="rplidsays">${esc(li.says)}</span>`);
}
// Which connection its boxes claim work through, and the Plane project their tokens bind to, said
// to be missing when a connection is chosen without one (`repoTracker`). Saved through its settings route, each alone.
function repoTrackerRows() {
  if (!RP.sync) return repoSettingRow("sync_connection", "Work tracking", `<span class="dim" id="rpsyncnone">could not read the connections</span>`);
  const t = repoTracker(RP.rec, RP.sync);
  return repoSettingRow("sync_connection", "Work tracking",
    `<select id="rpsync" aria-label="The connection its boxes claim work through">${t.options.map(o => `<option value="${esc(o.value)}"${o.value === t.value ? " selected" : ""}>${esc(o.label)}</option>`).join("")}</select>`,
    `<span class="rphint" id="rpsyncsays">${esc(t.says)}</span>${repoTrackerOfferLine()}`)
    + repoSettingRow("plane_project", "Plane project",
      `<input type="text" id="rpplane" value="${esc(t.project)}" placeholder="the project's URL or uuid" spellcheck="false" aria-label="The Plane project its boxes' tokens bind to">`,
      t.projectSays ? `<span class="rphint" id="rpplanesays">${esc(t.projectSays)}</span>` : "");
}
// Its CI build folders and their size cap. Both fields are one record at the server, so each is sent
// with the other as the server last had it (`saveRepoCiBuilds`). Until it answers, the fields are
// drawn at their size and off, so nothing under them moves when it does.
function repoCiBuildRows() {
  const c = repoCiBuilds(RP.ci, { fmtBytes: fmtGB, fmtMib: fmtGb });
  const off = c ? "" : " disabled";
  const hint = (id, says) => `<span class="rphint rpcihint${!c && RP.ciUnread ? " bad" : ""}" id="${id}">${esc(c ? says : RP.ciUnread ? `Not read: ${RP.ciUnread}` : "asking…")}</span>`;
  return repoSettingRow("ci_dirs", "CI build folders", "",
    `<textarea id="rpcidirs" rows="2"${off} placeholder=".cache/my-ci-target" spellcheck="false" aria-label="CI build folders, one on each line">${esc(c ? c.dirs : "")}</textarea>${hint("rpciholds", c && c.holds)}`)
    + repoSettingRow("ci_cap", "CI build size cap",
      `<input type="text" id="rpcicap"${off} value="${esc(c ? c.cap : "")}" placeholder="${esc(c ? c.placeholder : "")}" spellcheck="false" aria-label="The most the CI build folders may hold, such as 8g or 512m">`,
      hint("rpcicapsays", c && c.capSays));
}
// Each running box on the old caches, and its restart as the box view asks it and runs it
// (`boxRestarts`, box.js): one question and one answer for a box, whichever page it is on.
const repoRestartPlan = name => boxRestartPlan(boxNamed(name), groupOf, [...loginRestartAlso(name, NX.health), "caches"]);
function repoRestartLine() {
  const names = RP.restart.kinds || [];
  if (!names.length) return "";
  const asked = names.map(n => [n, boxRestarts.get(n)]).filter(([, r]) => r && r.asking);
  return `<div class="rprestart" id="rprestart"><span>Still on the old caches until restarted:</span>`
    + names.map(n => {
      const r = boxRestarts.get(n);
      return `<button type="button" class="btn" data-restart="${esc(n)}"${r && (r.busy || r.asking) ? " disabled" : ""}>${r && r.busy ? "Restarting" : "Restart"} ${esc(n)}${r && r.busy ? "…" : ""}</button>`;
    }).join("") + `</div>`
    + asked.map(([n, r]) => `<div class="updask" role="group" aria-label="${esc(r.plan.question)}" data-restart-ask="${esc(n)}"><span><b>${esc(r.plan.question)}</b> ${esc(r.plan.says)}</span>`
      + `<span class="updacts"><button type="button" class="btn" data-restart-no="${esc(n)}">Cancel</button>`
      + `<button type="button" class="btn primary" data-restart-yes="${esc(n)}">${esc(r.plan.button)}</button></span></div>`).join("");
}

function renderRepo() {
  if (!repoEl) return;
  const id = RP.id;
  if (!id) { repoEl.innerHTML = ""; return; }
  const rec = RP.rec;
  if (rec === false) {
    redraw(repoEl, `<div class="phead"><h1>${esc(id)}</h1></div><div class="note" id="rpnote">skein has no repo called ${esc(id)} any more.</div>`, id);
    return;
  }
  if (!rec && RP.unread) {
    redraw(repoEl, `<div class="phead"><h1>${esc(id)}</h1></div>${unreadNote("this repo", RP.unread)}`, id);
    return;
  }
  const rows = repoBoxRows(NX.boxes, id, { groupOf, labelOf, railDot, stamp: localStamp });
  const slug = rec && rec.slug;
  const mv = repoMove(rec);
  // A repo that lives only on this machine has no GitHub side: no identity to act as, and none to wait for.
  const local = !!(rec && rec.machine_only);
  const sub = [`${rows.length} box${rows.length === 1 ? "" : "es"}`, local ? "only on this machine" : repoGone(rec) ? "its GitHub identity is gone" : rec && rec.identity ? `acts as ${rec.identity}` : rec && rec.no_identity ? "no GitHub identity" : rec ? "no GitHub identity yet" : ""].filter(Boolean).join(" · ");
  let html = `<div class="phead"><h1>${esc(id)}</h1>${slug ? `<span class="mono dim">${esc(slug)}</span>` : ""}<span class="dim" id="rpsub">${esc(sub)}</span><span class="pgrow"></span>`
    + (slug ? `<a class="btn quiet" href="https://github.com/${esc(slug)}" target="_blank" rel="noopener">Open on GitHub</a>` : "")
    + `<button type="button" class="btn quiet" id="rpmem" title="The files this repo's agents remember by">Memories</button>`
    + (mv ? `<span class="dim" id="rparchived">${esc(mv.title)}</span>` : rec && rec.archived ? `<span class="dim" id="rparchived">Archived</span>` : `<button type="button" class="btn primary" id="rpnew">New box</button>`)
    + (RP.said.new ? `<span class="rpsaid bad" id="rpnewsaid">${esc(RP.said.new.text)}</span>` : "") + `</div>`;
  html += `<div class="rppage"><div class="rpmain">`;
  html += repoMovedBackRows(rec);
  html += `<div class="rprow rphead">${["Box", "State", "Branch", "Disk"].map((t, i) => `<span class="lab"${i === 3 ? ' style="text-align:right"' : ""}>${t}</span>`).join("")}</div>`;
  html += rows.length ? rows.map(r => {
    const l = repoBoxLoss(RP.losses[r.name]);
    return `<div class="rprow" data-row="${esc(r.name)}"><button type="button" class="rpbn" data-box="${esc(r.name)}"><span class="dot ${r.dot}"></span>${esc(r.name)}</button>`
      + `<span class="rpst">${esc(r.label)}</span>`
      + `<span class="rpbr"><span class="mono">${esc(r.branch || "—")}</span><span class="rploss ${l.tone}" title="${esc(l.says)}">${esc(l.says)}</span></span>`
      + `<span class="rpdisk mono" title="${esc(r.diskHint)}">${esc(r.disk)}</span></div>`;
  }).join("") : NX.unread.boxes && !NX.boxesAt ? unreadNote("the boxes", NX.unread.boxes) : `<div class="note">${NX.boxesAt ? "No boxes yet. New box makes one." : "Reading the fleet…"}</div>`;
  html += `</div><aside class="rpside" aria-label="Settings for this repo"><div class="rpshead">Settings for this repo</div>`;
  if (!rec) html += `<div class="note">asking for ${esc(id)}'s settings…</div>`;
  else {
    if (local) {
      html += `<div class="rpset" data-row="machine_only"><div class="rpsk"><span class="rpsl">Lives</span><span class="mono">only on this machine</span></div>`
        + `<span class="rpwhen" id="rplocalsays">Its boxes clone from a master copy skein keeps and push to it, and nothing of it leaves this machine.</span></div>`;
      // A one-time copy says where it came from (`Repo::copied_from`): nothing in the master copy does.
      if (rec.copied_from) html += `<div class="rpset" data-row="copied_from"><div class="rpsk"><span class="rpsl">Copied from</span><span class="mono" id="rpcopiedfrom">${esc(rec.copied_from)}</span></div>`
        + `<span class="rpwhen">Once, when it was added. Nothing is fetched from there again.</span></div>`;
      html += repoLocalIdentityRow();
    } else {
      html += repoGithubIdentityRow(rec);
      html += repoCiRow(rec);
    }
    html += repoSettingRow("base_branch", "New boxes branch from",
      `<input type="text" id="rpbase" value="${esc(rec.base_branch || "")}" placeholder="${local ? "its default branch" : "the remote's default"}" spellcheck="false" aria-label="Branch new boxes start from">`);
    html += repoSettingRow("kinds", "Shared caches for", repoKindsControl(), repoRestartLine());
    // Off until the owner turns it on (`Repo::jobs_may_leave`, SKEIN-1800).
    html += repoSettingRow("jobs_may_leave", "Heavy jobs may run on other machines",
      `<button type="button" class="sw${rec.jobs_may_leave ? " on" : ""}" role="switch" aria-checked="${!!rec.jobs_may_leave}" id="rpleave" aria-label="Heavy jobs may run on other machines"><span></span></button>`);
    html += repoCiBuildRows();
    html += repoTrackerRows();
    // A move just finished here (started, or brought back) says so where its rows were.
    const moveSaid = repoMv.said ? `<div class="rpset" data-row="move"><div class="rpsaid${repoMv.said.tone ? ` ${repoMv.said.tone}` : ""}" data-said="move" aria-live="polite">${esc(repoMv.said.text)}</div></div>` : "";
    if (mv) html += repoMoveRows(mv);
    // A repo that runs here can be moved (SKEIN-1750, repo-move.js).
    else html += (rec.archived ? "" : repoMoveOffer()) + repoMoveRestartedRow(rec) + moveSaid;
    html += `<div class="rpshead rpsub">Removing</div>`;
    const a = repoArchive(rec, rows);
    const asaid = RP.said.archive;
    // A repo moved away or waiting here is not unarchived by hand (`set_archived` refuses both):
    // its move's own rows above are how it comes back or starts.
    if (!mv || mv.kind === "moving") html += `<div class="rpset" data-row="archive"><div class="rpsk"><span class="rpsl">${a.archived ? "Archived" : "Archive"}</span>`
      + `<button type="button" class="btn" id="rparchive"${archiveBusy ? " disabled" : ""}>${esc(archiveBusy ? (a.archived ? "Unarchiving…" : "Archiving…") : a.button)}</button></div>`
      + `<span class="rpwhen" id="rparchivesays">${esc(a.says)}</span>`
      + `<div class="rpsaid${asaid && asaid.tone ? ` ${asaid.tone}` : ""}" data-said="archive" aria-live="polite">${esc((asaid && asaid.text) || "")}</div>`
      + (RP.archiveAsk && !a.archived ? `<div class="updask" role="group" aria-label="Confirm" id="rparchiveask"><span>${esc(RP.archiveAsk)}</span><span class="updacts">`
        + `<button type="button" class="btn" id="rparchivekeep">Not now</button><button type="button" class="btn danger" id="rparchivego">Stop and archive</button></span></div>` : "") + `</div>`;
    // The copy a move left here goes by Delete the copy here, which removes its files too.
    if (!mv || mv.kind !== "moved") html += `<div class="rpset"><div class="rpsk"><span class="rpsl">Remove from skein</span><button type="button" class="btn danger" id="rprm">Remove…</button></div>`
      + `<span class="rpwhen">First lists the boxes it deletes and the unpushed work they would lose.</span></div>`;
  }
  html += `</aside></div>`;
  redraw(repoEl, html, id);
  renderRepoRemove();
  renderRepoMoveBox();
}

// ---------- a master copy that moved backwards (SKEIN-1695) ----------
function repoMovedBackRows(rec) {
  const back = repoMovedBack(rec);
  const said = repoBack.id === RP.id ? repoBack.said : null;
  if (!back.length && !said) return "";
  const busy = repoBack.id === RP.id ? repoBack.busy : "";
  let html = `<div class="rpback" id="rpback" role="region" aria-label="The master copy moved backwards">`;
  html += back.map(m => `<div class="rpbackone" data-back="${esc(m.branch)}">`
    + `<div class="rpbackt">${esc(m.title)}</div>`
    + `<span class="rpwhen" data-back-says>${esc(m.says)}</span>`
    + `<span class="rpwhen">${esc(m.restoreSays)}</span>`
    + repoCommand(`rpbackcmd-${m.branch.replace(/[^A-Za-z0-9_-]/g, "_")}`, m.restore)
    + `<span class="rpwhen">${esc(m.acceptSays)}</span>`
    + `<div class="rpbackbtns"><button type="button" class="btn" data-accept="${esc(m.branch)}" data-now="${esc(m.now || "")}"${busy ? " disabled" : ""}>${esc(busy === m.branch ? "Accepting…" : m.button)}</button></div>`
    + `</div>`).join("");
  if (back.length) html += `<div class="rpbackbtns"><button type="button" class="btn" id="rpbackcheck"${busy ? " disabled" : ""}>${esc(busy === "check" ? "Checking…" : "Check again")}</button></div>`;
  html += `<div class="rpsaid${said && said.tone ? ` ${said.tone}` : ""}" id="rpbacksaid" aria-live="polite">${esc((said && said.text) || "")}</div>`;
  return html + `</div>`;
}
// Check again and Accept answer what is still moved backwards; the record on screen takes it, and
// a notice cleared says so where it was. `send` makes the request, written whole at each call with
// its method, so the route check (`tools/route-check.py`) can see which route the page calls and
// how.
async function repoBackPost(what, send) {
  const id = RP.id;
  if (!id || (repoBack.id === id && repoBack.busy)) return;
  const before = repoMovedBack(RP.rec).length;
  repoBack = { id, busy: what, said: null };
  renderRepo();
  try {
    const r = await send();
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    const d = await r.json();
    if (RP.id !== id) return;
    RP.rec = { ...RP.rec, moved_back: d.moved_back || [] };
    const left = repoMovedBack(RP.rec).length;
    const text = what !== "check" ? `Accepted. The mirror now has the master copy's ${what}.`
      : left < before ? "Checked: the master copy has the old tip back, so the mirror and the master copy agree again."
      : "Checked: the master copy still has the new history, so the old tip is still kept in the mirror.";
    repoBack = { id, busy: "", said: { text: left ? text : `${text} Nothing in the master copy has moved backwards now.`, tone: "ok" } };
  } catch (e) {
    if (RP.id !== id) return;
    repoBack = { id, busy: "", said: { text: `${what === "check" ? "Not checked" : "Not accepted"}: ${e.message}`, tone: "bad" } };
    // A refusal for a master copy that moved again: what it says now is read back.
    if (what !== "check") {
      const repos = await readJson("/api/repos").catch(() => null);
      const fresh = Array.isArray(repos) ? repos.find(r => r.id === id) : null;
      if (fresh && RP.id === id) RP.rec = { ...RP.rec, moved_back: fresh.moved_back || [] };
    }
  }
  renderRepo();
}

// ---------- Remove (screen 11) ----------
function renderRepoRemove() {
  let el = document.getElementById("rprmbox");
  if (!RP.rm.open) { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "rprmbox";
    el.className = "rpover";
    document.body.appendChild(el);
  }
  const id = RP.id;
  const rows = repoBoxRows(NX.boxes, id, { groupOf, labelOf, railDot });
  const r = repoRemoval(id, rows, RP.losses, { github: !!(RP.rec && RP.rec.slug), machineOnly: !!(RP.rec && RP.rec.machine_only) });
  const armed = repoRemoveArmed(id, RP.rm.typed) && !RP.rm.busy;
  redraw(el, `<div class="rpcard" role="dialog" aria-label="Remove ${esc(id)} from skein">`
    + `<div class="rpchead"><h2>Remove ${esc(id)} from skein</h2><span class="grow"></span><button type="button" class="btn quiet" data-rm="close" aria-label="Close">×</button></div>`
    + `<div class="rpcbody"><div id="rprmsays">${esc(r.says)}</div>`
    + (r.lines.length ? `<div class="rplose">${r.lines.map(l => {
      const saved = repoSaves[l.name] || {};
      return `<div class="rplrow" data-lose="${esc(l.name)}"><span class="mono rpln">${esc(l.name)}</span>`
      + `<span class="rplw"><span class="mono dim">${esc(l.branch || "")}</span><span class="rploss ${l.tone}">${esc(l.says)}</span>`
      + (saved.text ? `<span class="rpsaid ${saved.tone || ""}" data-saved="${esc(l.name)}">${esc(saved.text)}</span>` : "")
      + `</span>`
      + (l.push ? `<button type="button" class="btn" data-push="${esc(l.name)}" title="Opens the box and types the request into its agent, not sent">Push branch</button>` : "")
      + (saveOffered(RP.losses[l.name]) ? `<button type="button" class="btn" data-save="${esc(l.name)}" title="${esc(SAVE_SAYS)}"${saved.busy ? " disabled" : ""}>${saved.busy ? "Saving…" : "Save to this Mac"}</button>` : "")
      + `</div>`;
    }).join("")}</div>` : "")
    + (r.lines.some(l => saveOffered(RP.losses[l.name])) ? `<div class="dim" id="rpsavesays">${esc(SAVE_SAYS)}</div>` : "")
    + `<div class="dim">${esc(r.kept)}</div>`
    + `<label class="rptype">Type <span class="mono">${esc(id)}</span> to confirm<input type="text" id="rptyped" value="${esc(RP.rm.typed)}" spellcheck="false" autocomplete="off" aria-label="The repo's name"></label>`
    + `<div class="rpsaid bad" id="rprmsaid" aria-live="polite">${esc(RP.rm.said)}</div></div>`
    + `<div class="rpcfoot"><span class="dim" id="rprmfoot">${esc(r.foot)}</span><span class="grow"></span>`
    + `<button type="button" class="btn quiet" data-rm="recheck">Check again</button>`
    + (RP.rec && !RP.rec.archived ? `<button type="button" class="btn" data-rm="archive" title="${esc(repoArchive(RP.rec, rows).says)}">Archive instead</button>` : "")
    + `<button type="button" class="btn" data-rm="close">Keep ${esc(id)}</button>`
    + `<button type="button" class="btn danger" id="rprmgo"${armed ? "" : " disabled"}>${esc(RP.rm.busy ? "Removing…" : r.button)}</button></div></div>`, RP.id);
}
function closeRepoRemove() { RP.rm = { open: false, typed: "", busy: false, said: "" }; repoSaves = {}; renderRepoRemove(); }
async function repoSaveBox(name) {
  if ((repoSaves[name] || {}).busy) return;
  repoSaves[name] = { busy: true };
  renderRepoRemove();
  let said;
  try { said = { text: await saveBoxToMac(name), tone: "ok" }; }
  catch (e) { said = { text: `Not saved: ${e.message}`, tone: "bad" }; }
  if (!RP.rm.open) return;
  repoSaves[name] = said;
  renderRepoRemove();
}
async function removeRepoNow() {
  const id = RP.id;
  if (!repoRemoveArmed(id, RP.rm.typed) || RP.rm.busy) return;
  RP.rm.busy = true; RP.rm.said = "";
  renderRepoRemove();
  let d;
  try {
    const r = await fetch(`/api/repos/${encodeURIComponent(id)}`, {
      method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: RP.rm.typed.trim() }),
    });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    d = await r.json().catch(() => ({}));
  } catch (e) {
    RP.rm.busy = false; RP.rm.said = `Not removed: ${e.message}`;
    renderRepoRemove();
    loadBoxes();
    return;
  }
  for (const name of d.deleted || []) if (NX.tabs.includes(name)) closeBox(name, true);
  closeRepoRemove();
  RP = { id: "", rec: null, kinds: null, ids: null, losses: {}, said: {}, restart: {}, rm: { open: false, typed: "", busy: false, said: "" } };
  go("fleet");
  await Promise.all([loadBoxes(), loadRepos()]);
  // Said in the page, above the fleet it has gone back to, and it stays until it is closed: the
  // repo's own page is gone, and a browser alert leaves nothing to read afterwards (SKEIN-1670).
  if ((d.warnings || []).length) notice(`${id} is removed, but: ${d.warnings.join(" ")}`, "warn");
}
// The safe step for one box: its Agent tab opened with the request typed and not sent, as a box's
// own Delete does (`askAgentToPush`). The page leaves the repo for the box, so Remove closes.
async function repoAskPush(name) {
  closeRepoRemove();
  if (await typeToAgent(name, DESTROY_PUSH_ASK)) return;
  notice(`Nothing was typed to ${name}: its terminal is not connected. Once its Agent tab shows the agent again, ask it there to push its branches.`, "warn");
}
document.addEventListener("click", e => {
  const over = e.target.closest("#rprmbox");
  if (!over) return;
  // A click on the backdrop, and Escape, are the dialog layer's (dialog.js).
  if (e.target.closest('[data-rm="close"]')) { closeRepoRemove(); return; }
  if (e.target.closest('[data-rm="recheck"]')) { askRepoLosses(RP.id).then(renderRepoRemove); return; }
  if (e.target.closest('[data-rm="archive"]')) { closeRepoRemove(); pressArchive(); return; }
  const push = e.target.closest("[data-push]");
  if (push) { repoAskPush(push.dataset.push); return; }
  const save = e.target.closest("[data-save]");
  if (save) { repoSaveBox(save.dataset.save); return; }
  if (e.target.closest("#rprmgo")) removeRepoNow();
});
document.addEventListener("input", e => {
  if (e.target.id !== "rptyped") return;
  RP.rm.typed = e.target.value;
  const go = document.getElementById("rprmgo");
  if (go) go.disabled = !repoRemoveArmed(RP.id, RP.rm.typed) || RP.rm.busy;
});
document.addEventListener("keydown", e => {
  if (RP.rm.open && e.key === "Enter" && e.target.id === "rptyped") removeRepoNow();
});

// ---------- a repo in a move (SKEIN-1774) ----------
// A command the person can run instead, shown whole and copyable: the page never withholds it. A
// `git` line for the master copy; never a `skein` one, which nothing the person reaches has.
function repoCommand(id, command) {
  return `<span class="rpcmd"><span class="mono" id="${id}">${esc(command)}</span>`
    + `<button type="button" class="btn quiet" data-copy="${esc(command)}">Copy</button></span>`;
}
function repoMoveRows(mv) {
  const m = repoMv;
  const said = m.said;
  const saidHtml = `<div class="rpsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said="move" aria-live="polite">${esc((said && said.text) || "")}`
    + (said && said.code ? `<span class="rpmvanswer">Give this code to ${esc(said.where)}: <span class="mono" id="rpmvanswered">${esc(said.code)}</span></span>` : "")
    + `</div>`;
  const field = (label, placeholder, button) => `<label class="rptype">${esc(label)}<input type="text" id="rpmvcode" value="${esc(m.code)}" placeholder="${esc(placeholder)}" spellcheck="false" autocomplete="off"></label>`
    + `<button type="button" class="btn" id="rpmvgo"${m.busy ? " disabled" : ""}>${esc(m.busy ? "Asking…" : button)}</button>`;
  let html = `<div class="rpshead rpsub">Move</div><div class="rpset" data-row="move"><div class="rpsk"><span class="rpsl" id="rpmvtitle">${esc(mv.title)}</span></div>`
    + `<span class="rpwhen" id="rpmvsays">${esc(mv.says)}</span>` + repoMoveRestartedRow(RP.rec);
  if (mv.kind === "arrival") {
    html += `<span class="rpmvanswer">Give this code to the machine it came from: <span class="mono" id="rpmvarrival">${esc(mv.code)}</span></span>`
      + `<span class="rpwhen" id="rpmvstarts">${esc(mv.startsSays)}</span>`
      + field("The code it answers with", "16 letters and digits", mv.button);
  } else if (mv.kind === "moving") {
    html += repoMoveFileRow(RP.rec) + field(`The code the import on ${mv.to} ended with`, "16 letters and digits", mv.button);
  } else {
    const c = m.copy;
    const disk = !c ? "Measuring the copy here…" : c.error ? `Could not list the copy here: ${c.error}` : `The copy here takes ${c.size} of disk, in ${c.paths.length} place${c.paths.length === 1 ? "" : "s"}.`;
    html += `<span class="rpwhen" id="rpmvdisk">${esc(disk)}</span>`
      + `<div class="rpmvbtns"><button type="button" class="btn" id="rpmvback">${esc(mv.back.button)}…</button>`
      + `<button type="button" class="btn danger" id="rpmvdel">${esc(mv.del.button)}…</button></div>`
      + `<span class="rpwhen">${esc(mv.again)}</span>`
      + field(`The code the import on ${mv.to} ended with`, "16 letters and digits", "Show the code again");
  }
  return html + saidHtml + `</div>`;
}
async function askCopyLeftBehind(id) {
  let copy;
  try {
    const r = await fetch(`/api/repos/${encodeURIComponent(id)}/copy-left-behind`);
    copy = r.ok ? await r.json() : { error: ((await r.text()) || r.statusText).trim().split("\n")[0] };
  } catch (e) { copy = { error: e.message }; }
  if (repoMv.id !== id) return;
  repoMv.copy = copy;
  renderRepo();
}
// The code typed into the move's field, sent to the route its state names: the machine it left
// records the arrival and answers a code; the machine it reached starts it with that answer.
async function repoMoveCode() {
  const id = RP.id;
  const mv = repoMove(RP.rec);
  const code = repoMv.code.trim();
  if (!mv || repoMv.busy) return;
  if (!code) { repoMv.said = { text: "Type the code first.", tone: "bad" }; renderRepo(); return; }
  repoMv.busy = true; repoMv.said = null;
  renderRepo();
  let d;
  try {
    // Each route written whole where it is called, so the route gate reads which one is asked.
    const r = mv.kind === "arrival"
      ? await fetch(`/api/repos/${encodeURIComponent(id)}/finish-arrival`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code }) })
      : await fetch(`/api/repos/${encodeURIComponent(id)}/record-arrival`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code }) });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    d = await r.json();
  } catch (e) {
    repoMv.busy = false;
    repoMv.said = { text: `${mv.kind === "arrival" ? "Not started" : "Not recorded"}: ${e.message}`, tone: "bad" };
    renderRepo();
    return;
  }
  if (repoMv.id !== id) return;
  repoMv.busy = false; repoMv.code = "";
  if (mv.kind === "arrival") {
    const started = (d.started || []).length ? ` Started ${d.started.join(", ")}.` : "";
    const warn = (d.warnings || []).length ? ` ${d.warnings.join(" ")}` : "";
    repoMv.said = { text: `${id} runs here now.${started}${warn}`, tone: warn ? "bad" : "ok" };
  } else {
    repoMv.said = {
      text: `Recorded: ${id} is moved, and the copy here is not started from now on.`, tone: "ok",
      where: mv.to, code: d.answer,
    };
  }
  await Promise.all([loadRepoPage(id), loadBoxes(), loadRepos()]);
}
// Bring it back here and Delete the copy here (screen 13's after state): each says what it costs
// before anything is pressed, offers keeping it as it is, and goes only with the name typed again,
// as the server checks it.
function renderRepoMoveBox() {
  let el = document.getElementById("rpmvbox");
  const mv = repoMove(RP.rec);
  if (!repoMv.open || !mv || mv.kind !== "moved") { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "rpmvbox";
    el.className = "rpover";
    document.body.appendChild(el);
  }
  const id = RP.id;
  const del = repoMv.open === "del";
  const a = del ? mv.del : mv.back;
  const armed = repoRemoveArmed(id, repoMv.typed) && !repoMv.busy;
  const c = repoMv.copy;
  let body = `<div id="rpmvboxsays">${esc(a.says)}</div>`;
  if (del) {
    body += !c ? `<div class="dim">Listing the copy here…</div>`
      : c.error ? `<div class="rpsaid bad">Could not list the copy here: ${esc(c.error)}</div>`
      : `<div class="rplose" id="rpmvpaths">${c.paths.map(p => `<div class="rplrow" data-path="${esc(p.path)}"><span class="mono rpmvpath">${esc(p.path)}</span><span class="mono dim">${esc(p.size)}</span></div>`).join("")}</div>`
        + `<div id="rpmvtotal">${esc(c.size)} in all. ${esc(a.kept)}</div>`;
  } else {
    body += `<div class="dim" id="rpmvsafe">${esc(a.safe)}</div>`;
  }
  body += `<label class="rptype">Type <span class="mono">${esc(id)}</span> to confirm<input type="text" id="rpmvtyped" value="${esc(repoMv.typed)}" spellcheck="false" autocomplete="off" aria-label="The repo's name"></label>`
    + `<div class="rpsaid bad" id="rpmvboxsaid" aria-live="polite">${esc(repoMv.dsaid)}</div>`;
  redraw(el, `<div class="rpcard" role="dialog" aria-label="${esc(a.button)}">`
    + `<div class="rpchead"><h2>${esc(a.button)}: ${esc(id)}</h2><span class="grow"></span><button type="button" class="btn quiet" data-mv="close" aria-label="Close">×</button></div>`
    + `<div class="rpcbody">${body}</div>`
    + `<div class="rpcfoot"><span class="grow"></span><button type="button" class="btn" data-mv="close">Keep it as it is</button>`
    + `<button type="button" class="btn${del ? " danger" : ""}" id="rpmvboxgo"${armed ? "" : " disabled"}>${esc(repoMv.busy ? (del ? "Deleting…" : "Bringing it back…") : a.go)}</button></div></div>`, RP.id);
}
function closeRepoMoveBox() { repoMv.open = ""; repoMv.typed = ""; repoMv.dsaid = ""; renderRepoMoveBox(); }
async function repoMoveBoxGo() {
  const id = RP.id;
  const del = repoMv.open === "del";
  if (!repoRemoveArmed(id, repoMv.typed) || repoMv.busy) return;
  repoMv.busy = true; repoMv.dsaid = "";
  renderRepoMoveBox();
  let d;
  try {
    const name = repoMv.typed.trim();
    const r = del
      ? await fetch(`/api/repos/${encodeURIComponent(id)}/delete-copy`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name }) })
      : await fetch(`/api/repos/${encodeURIComponent(id)}/bring-back`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name }) });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim());
    d = await r.json().catch(() => ({}));
  } catch (e) {
    repoMv.busy = false; repoMv.dsaid = `${del ? "Not deleted" : "Not brought back"}: ${e.message}`;
    renderRepoMoveBox();
    return;
  }
  repoMv.busy = false;
  closeRepoMoveBox();
  if (del) {
    RP = { id: "", rec: null, kinds: null, ids: null, losses: {}, said: {}, restart: {}, rm: { open: false, typed: "", busy: false, said: "" } };
    repoMv = repoMvFresh("");
    go("fleet");
    await Promise.all([loadBoxes(), loadRepos()]);
    const warn = (d.warnings || []).length ? ` But: ${d.warnings.join(" ")}` : "";
    notice(`The copy of ${id} left here is deleted: ${(d.removed || []).length} place${(d.removed || []).length === 1 ? "" : "s"} removed. ${id} on the machine it went to is not touched.${warn}`, warn ? "warn" : "");
    return;
  }
  repoMv.said = { text: `${id} is back here. Its boxes start again when started.`, tone: "ok" };
  await Promise.all([loadRepoPage(id), loadBoxes(), loadRepos()]);
}
document.addEventListener("click", e => {
  const copy = e.target.closest("[data-copy]");
  if (copy && (copy.closest("#repopage") || copy.closest("#rpmvbox"))) {
    if (navigator.clipboard?.writeText) navigator.clipboard.writeText(copy.dataset.copy).catch(() => {});
    copy.textContent = "Copied";
    return;
  }
  const over = e.target.closest("#rpmvbox");
  if (!over) return;
  if (e.target === over || e.target.closest('[data-mv="close"]')) { closeRepoMoveBox(); return; }
  if (e.target.closest("#rpmvboxgo")) repoMoveBoxGo();
});
document.addEventListener("input", e => {
  if (e.target.id === "rpmvcode") { repoMv.code = e.target.value; return; }
  if (e.target.id !== "rpmvtyped") return;
  repoMv.typed = e.target.value;
  const go = document.getElementById("rpmvboxgo");
  if (go) go.disabled = !repoRemoveArmed(RP.id, repoMv.typed) || repoMv.busy;
});
document.addEventListener("keydown", e => {
  if (e.key === "Enter" && e.target.id === "rpmvcode") { repoMoveCode(); return; }
  if (!repoMv.open) return;
  if (e.key === "Escape") { e.preventDefault(); closeRepoMoveBox(); }
  else if (e.key === "Enter" && e.target.id === "rpmvtyped") repoMoveBoxGo();
});

// ---------- Archive (SKEIN-1657) ----------
// Archive's press: at once when no box of the repo has work running, and otherwise the row names
// those that have and asks. The jobs are read again, since they decide it.
async function pressArchive() {
  const id = RP.id;
  await loadJobs();
  if (RP.id !== id) return;
  RP.archiveAsk = repoArchiveAsk(repoWorking(NX.boxes, NX.jobs, id, groupOf));
  if (!RP.archiveAsk) { archiveRepoNow(true); return; }
  renderRepo();
  document.getElementById("rparchiveask")?.scrollIntoView({ block: "nearest" });
}
// The flag is written and the running boxes stopped by the server; this redraws from its answer
// and says which boxes stopped, or which would not.
async function archiveRepoNow(on) {
  const id = RP.id;
  if (!id || archiveBusy) return;
  archiveBusy = true; RP.archiveAsk = ""; RP.said.archive = null; repoWrites++;
  renderRepo();
  try {
    const r = await fetch(`/api/repos/${encodeURIComponent(id)}/archive`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ archived: on }),
    });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    const d = await r.json().catch(() => ({}));
    if (RP.id !== id) return;
    // A move called off by unarchiving is gone from the record, which leaves the field out.
    if (d.repo && d.repo.id === id) RP.rec = { ...RP.rec, archived: !!d.repo.archived, moving: d.repo.moving };
    const stopped = (d.stopped || []).length ? ` Stopped ${d.stopped.join(", ")}.` : "";
    const warn = (d.warnings || []).length ? ` ${d.warnings.join(" ")}` : "";
    RP.said.archive = { text: `${on ? "Archived." : "Unarchived."}${stopped}${warn}`, tone: warn ? "bad" : "ok" };
  } catch (e) {
    RP.said.archive = { text: `Not ${on ? "archived" : "unarchived"}: ${e.message}`, tone: "bad" };
  }
  archiveBusy = false; repoWrites++;
  renderRepo();
  await Promise.all([loadBoxes(), loadRepos()]);
}

// ---------- saving a setting ----------
// Draw after the event a save began in: a Tab out of a field fires its change before the focus
// moves, and a field rebuilt in between loses the focus to the page's body.
function renderRepoAfterEvent() { setTimeout(renderRepo); }
// One save at a time, whichever setting: two of one field arrive in the order they were made, and
// the CI build folders and their cap, which are one record at the server, never put each other back.
// `fields` are the ones it carries (`rdSent`, redraw.js), so what is typed or chosen meanwhile stays.
// `send(id)` makes the save and answers what to say; it runs even if the person has gone to another
// page, and a refusal then is a notice, since the row it belongs to is not on screen.
let repoSaving = Promise.resolve();
const repoLastSave = new Map();     // repo and setting -> its latest save, the one the row speaks of
function repoSave(key, fields, send) {
  const id = RP.id, row = `${id} ${key}`, settle = rdSent(fields);
  repoLastSave.set(row, settle);
  RP.said[key] = { text: "saving…", tone: "" };
  renderRepoAfterEvent();
  repoSaving = repoSaving.then(async () => {
    let said, ok = true;
    try { said = await send(id); }
    catch (e) { ok = false; said = { text: `Not saved: ${e.message}`, tone: "bad" }; }
    settle(ok);
    const latest = repoLastSave.get(row) === settle;
    if (latest) repoLastSave.delete(row);
    if (RP.id !== id) { if (latest && said.tone === "bad") notice(`In ${id}'s settings: ${said.text}`, "warn"); return; }
    if (latest) RP.said[key] = said;
    renderRepo();
  });
  return repoSaving;
}
function saveRepoSetting(key, body, fields = []) {
  repoWrites++;
  return repoSave(key, fields, async id => {
    try { return await sendRepoSetting(id, key, body); } finally { repoWrites++; }
  });
}
async function sendRepoSetting(id, key, body) {
  const r = await fetch(`/api/repos/${encodeURIComponent(id)}/settings`, {
    method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
  });
  if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
  const rec = await r.json().catch(() => null);
  // A change of connection retires the tokens its boxes held from the old one (SKEIN-1753), and
  // the answer says what became of them: revoked, or not yet and why.
  const t = rec && rec.tracking;
  const told = t ? [t.said, ...(t.warnings || [])].filter(Boolean) : [];
  const said = { text: ["Saved.", ...told].join(" "), tone: t && (t.warnings || []).length ? "bad" : "ok" };
  if (RP.id !== id) return said;
  if (rec && rec.id === id) { const { tracking, ...fields } = rec; RP.rec = { ...RP.rec, ...fields }; }
  // The record leaves out an identity it does not have and reading only when it is off, so the
  // merge above would keep the old ones.
  if (rec && rec.id === id && key === "local_identity") RP.rec = { ...RP.rec, identity: rec.identity || "", identity_reads_only: !!rec.identity_reads_only };
  if (rec && rec.id === id && key === "identity") {
    RP.rec = { ...RP.rec, identity: rec.identity || "", no_identity: !!rec.no_identity, identity_note: rec.identity_note || "", identity_candidates: rec.identity_candidates || [] };
    // The identities to pick from are read only for a repo with none (`loadRepoPage`).
    if (!RP.ids && !RP.idsUnread && !rec.identity) loadRepoPage(id);
  }
  // And the switch when it is off.
  if (rec && rec.id === id && key === "jobs_may_leave") RP.rec = { ...RP.rec, jobs_may_leave: !!rec.jobs_may_leave };
  if (key === "kinds") {
    const kinds = await readJson(`/api/repos/${encodeURIComponent(id)}/kinds`).catch(() => null);
    if (RP.id !== id) return said;
    if (kinds) RP.kinds = kinds;
  }
  RP.restart[key] = repoStillOld(repoBoxRows(NX.boxes, id, { groupOf, labelOf, railDot }), key);
  return said;
}
// Asked apart from the rest of the page: the server measures the folders to answer. An answer a save
// overtook is dropped, since the save asks again.
async function readRepoCiBuilds(id) {
  const wrote = repoCiWrites;
  let ci = null, unread = "";
  try { ci = await readJson(`/api/repos/${encodeURIComponent(id)}/ci-builds`); } catch (e) { unread = e.message; }
  if (!ci && !unread) unread = "skein did not answer with them.";
  if (RP.id !== id || wrote !== repoCiWrites) return;
  if (ci || !RP.ci) { RP.ci = ci; RP.ciUnread = unread; }
  renderRepo();
}
let repoCiWrites = 0;
function saveRepoCiBuilds(key, el) {
  const sent = el.value;
  return repoSave(key, [el], async id => {
    const url = `/api/repos/${encodeURIComponent(id)}/ci-builds`;
    const kept = RP.id === id && RP.ci ? RP.ci : await readJson(url);
    if (!kept) throw new Error("skein did not answer with its CI build folders. Open the repo's page and change it again.");
    const was = kept.output.declared;
    const body = { dirs: was.dirs || [], cap: was.cap || "" };
    if (key === "ci_dirs") body.dirs = sent.split("\n").map(d => d.trim()).filter(Boolean);
    else body.cap = sent.trim();
    const r = await fetch(`/api/repos/${encodeURIComponent(id)}/ci-builds`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
    if (!r.ok) throw new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    const declared = await r.json();
    repoCiWrites++;
    if (RP.id === id) {
      const ci = RP.ci || kept;
      RP.ci = { ...ci, output: { ...ci.output, declared } };
      // What the folders hold and the cap in force are the server's to say.
      readRepoCiBuilds(id);
    }
    return { text: "Saved.", tone: "ok" };
  });
}
function askRestartFromRepo(name) {
  const plan = repoRestartPlan(name), mine = boxRestarts.get(name);
  if (mine && (mine.busy || mine.asking)) return;
  if (!plan || !plan.can) {
    RP.said.kinds = { text: `${name} not restarted: ${plan ? plan.why : "it is no longer here."}`, tone: "bad" };
    renderRepo();
    return;
  }
  askBoxRestart(name, plan);
  renderRepo();
  // Cancel has the focus, so a stray Enter costs nothing.
  repoEl.querySelector(`[data-restart-no="${CSS.escape(name)}"]`)?.focus();
}
async function restartFromRepo(name) {
  const id = RP.id, r = boxRestarts.get(name);
  if (!r || !r.asking) return;
  const run = restartBoxNow(name, r.plan);
  renderRepo();
  await run;
  const came = boxRestarts.get(name);
  if (RP.id !== id || !came || came.asking) return;
  const ok = came.tone === "ok";
  if (ok) RP.restart.kinds = (RP.restart.kinds || []).filter(n => n !== name);
  RP.said.kinds = { text: ok ? `${name} restarted with the new caches.` : came.said, tone: came.tone };
  renderRepo();
}
if (repoEl) {
  repoEl.addEventListener("click", e => {
    const box = e.target.closest("[data-box]");
    if (box) { openBox(box.dataset.box); return; }
    const restart = e.target.closest("[data-restart]");
    if (restart) { askRestartFromRepo(restart.dataset.restart); return; }
    const no = e.target.closest("[data-restart-no]");
    if (no) { cancelBoxRestart(no.dataset.restartNo); renderRepo(); return; }
    const yes = e.target.closest("[data-restart-yes]");
    if (yes) { restartFromRepo(yes.dataset.restartYes); return; }
    if (e.target.closest("#rpmem")) { openMemories(RP.id); return; }
    if (e.target.closest("#rpnew")) { newBoxFromRepo(RP.id); return; }
    if (e.target.closest("#rparchive")) { if (RP.rec && RP.rec.archived) archiveRepoNow(false); else pressArchive(); return; }
    if (e.target.closest("#rparchivekeep")) { RP.archiveAsk = ""; renderRepo(); return; }
    if (e.target.closest("#rparchivego")) { archiveRepoNow(true); return; }
    if (e.target.closest("#rpmvgo")) { repoMoveCode(); return; }
    if (e.target.closest("#rpleave")) { saveRepoSetting("jobs_may_leave", { jobs_may_leave: !(RP.rec && RP.rec.jobs_may_leave) }); return; }
    if (e.target.closest("#rpbackcheck")) { repoBackPost("check", () => fetch(`/api/repos/${encodeURIComponent(RP.id)}/check-master`, { method: "POST" })); return; }
    const accept = e.target.closest("[data-accept]");
    if (accept) { repoBackPost(accept.dataset.accept, () => fetch(`/api/repos/${encodeURIComponent(RP.id)}/accept-history`, {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ branch: accept.dataset.accept, now: accept.dataset.now || null }),
      }));
      return;
    }
    const mvOpen = e.target.closest("#rpmvback, #rpmvdel");
    if (mvOpen) {
      repoMv.open = mvOpen.id === "rpmvdel" ? "del" : "back"; repoMv.typed = ""; repoMv.dsaid = "";
      renderRepoMoveBox();
      document.getElementById("rpmvtyped")?.focus();
      return;
    }
    if (e.target.closest("#rprm")) {
      RP.rm = { open: true, typed: "", busy: false, said: "" };
      renderRepoRemove();
      document.getElementById("rptyped")?.focus();
    }
  });
  repoEl.addEventListener("change", e => {
    if (e.target.id === "rpbase") saveRepoSetting("base_branch", { base_branch: e.target.value.trim() }, [e.target]);
    else if (e.target.id === "rpsync") saveRepoSetting("sync_connection", { sync_connection: e.target.value }, [e.target]);
    else if (e.target.id === "rpplane") saveRepoSetting("plane_project", { plane_project: e.target.value.trim() }, [e.target]);
    else if (e.target.id === "rpcidirs") saveRepoCiBuilds("ci_dirs", e.target);
    else if (e.target.id === "rpcicap") saveRepoCiBuilds("ci_cap", e.target);
    else if (e.target.id === "rplid" || e.target.id === "rplaccess") {
      const identity = document.getElementById("rplid").value;
      const access = document.getElementById("rplaccess");
      saveRepoSetting("local_identity", { identity, identity_reads_only: !!identity && !!access && access.value === "read" },
        [document.getElementById("rplid"), access].filter(Boolean));
    }
    else if (e.target.dataset.kind) {
      const boxes = [...repoEl.querySelectorAll("[data-kind]")];
      saveRepoSetting("kinds", { kinds: boxes.filter(x => x.checked).map(x => x.dataset.kind) }, boxes);
    }
  });
}
// A new box from the repo's page: the suggested short name, the repo's base branch, and the box
// opened at once so its start steps are on screen (the box view draws them, SKEIN-1629).
async function newBoxFromRepo(id) {
  const btn = document.getElementById("rpnew");
  if (btn) { btn.disabled = true; btn.textContent = "Making a box…"; }
  try {
    const named = await (await fetch(`/api/repos/${encodeURIComponent(id)}/box-name`)).json();
    if (!named.box) throw new Error(named.error || "no name was suggested");
    const r = await fetch(`/api/boxes/${encodeURIComponent(named.box)}/create`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ repo: id }),
    });
    if (r.status !== 202) throw new Error(((await r.json().catch(() => ({}))).error) || r.statusText);
    await loadBoxes();
    openBox(named.box);
  } catch (e) {
    RP.said.new = { text: `No box was made: ${e.message}`, tone: "bad" };
    renderRepo();
  }
}
