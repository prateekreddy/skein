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
// Beside each box's Push branch, "Download" (SKEIN-1658): the box's branches no remote
// has, bundled by `POST /api/boxes/<name>/bundle` and saved by the browser (`saveBoxToMac`, in
// box-settings.js). Each box's save is its own press with its own line, and Remove neither waits
// on one nor asks for one.
const repoEl = document.getElementById("repopage");
// What the page knows about a repo, as its page opens: its record, its kinds, each box's unpushed
// answer (by name; absent while asking), what was last said under each setting (`backSaid` under the
// moved-backwards notice), and the state of Remove and of a move: the code typed, what was last said,
// the copy left here as the server listed it, and which dialog is open ("back" or "del").
const repoFresh = id => ({
  id, rec: null, unread: "", kinds: null, ids: null, idsUnread: "", sync: null, ci: null, ciUnread: "",
  losses: {}, said: {}, restart: {}, archiveAsk: "", backSaid: null,
  rm: { open: false, typed: "", said: "" },
  move: { code: "", said: null, copy: null, open: "", typed: "", dsaid: "" },
});
// Each repo's state is its own, by id, and `RP` is the one on screen. What waits for an answer keeps
// the state it began with and writes to that, so an answer lands on its own repo whichever page is
// open by then. Kept while a repo's page is closed: `busy`, its presses in flight by name, and the
// counts its reads are told by: `ticket`, its latest read, and `writes` and `ciWrites`, moved at the
// start and at the end of each save, so a read a save overlapped is not drawn over what the save
// answered (SKEIN-1779, opening the page already on screen while its identity was being saved).
const repoPages = new Map();
function repoPage(id) {
  const rp = Object.assign(repoPages.get(id) || { busy: {}, ticket: 0, writes: 0, ciWrites: 0 }, repoFresh(id));
  if (id) repoPages.set(id, rp);
  return rp;
}
let RP = repoPage("");
// A refusal that comes once another repo's page is open: a notice that names the repo it is about.
function repoRefused(rp, text) { if (RP !== rp) notice(`${rp.id}: ${text}`, "warn"); }
// Each box's save from the Remove dialog, by name: `{ busy, text, tone }`. Cleared when it closes.
let repoSaves = {};

function openRepo(id) {
  if (!id) return;
  if (RP.id !== id) RP = repoPage(id);
  go("repo", id);
  loadRepoPage(id);
}
async function loadRepoPage(id) {
  const rp = RP, ticket = ++rp.ticket, wrote = rp.writes;
  renderRepo();
  let repos = null, kinds = null, sync = null, unread = "";
  try {
    [repos, kinds, sync] = await Promise.all([
      readOrWhy("/api/repos").catch(e => { unread = e.message; return null; }),
      readJson(`/api/repos/${encodeURIComponent(id)}/kinds`).catch(() => null),
      readJson("/api/sync").catch(() => null),
    ]);
  } catch { /* each says its own */ }
  if (ticket !== rp.ticket) return;
  // A list that was not read says nothing about this repo: the record in hand stays, and with none
  // the page says why (`unread`) and not that the repo is gone.
  rp.unread = unread;
  if (Array.isArray(repos)) { if (wrote === rp.writes || !rp.rec) rp.rec = repos.find(r => r.id === id) || false; }
  else if (!rp.rec) rp.rec = null;
  rp.kinds = kinds;
  rp.sync = sync && Array.isArray(sync.connections) ? sync.connections : null;
  renderRepo();
  const mv = repoMove(rp.rec);
  if (mv && mv.kind === "moved") askCopyLeftBehind(rp);
  // The identities it can be given, for its identity row, and whether the one it has is still there.
  if (rp.rec) {
    const grants = await readJson("/api/fleet/git-grants").catch(() => null);
    if (ticket !== rp.ticket) return;
    // Not read, an identity it has is not called gone: `ids` stays unread for it, and for every
    // repo when skein said it cannot read them, with what it said in `idsUnread`.
    rp.idsUnread = idnUnread(grants);
    rp.ids = grants && Array.isArray(grants.identities) ? grants.identities : rp.idsUnread || (rp.rec.identity && !rp.rec.machine_only) ? null : [];
    renderRepo();
    readRepoCiBuilds(rp);
  }
  askRepoLosses(rp);
}
// Each box asked once per opening, one at a time: a running box answers from inside it, and the
// page should not ask every box of a large repo at once. Another repo's page opened ends it.
async function askRepoLosses(rp) {
  const rows = repoBoxRows(NX.boxes, rp.id, { groupOf, labelOf, railDot });
  for (const r of rows) {
    delete rp.losses[r.name];
  }
  renderRepo();
  for (const r of rows) {
    let u;
    try {
      u = await ask(`/api/boxes/${encodeURIComponent(r.name)}/unpushed`);
    } catch (e) { u = { known: false, why: e.message }; }
    if (RP !== rp) return;
    rp.losses[r.name] = u;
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
      `<input type="text" id="rpplane" value="${esc(t.project)}" placeholder="its URL or uuid" spellcheck="false" aria-label="The Plane project its boxes' tokens bind to">`,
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
  const sub = [NX.boxesAt ? `${rows.length} box${rows.length === 1 ? "" : "es"}` : "", local ? "only on this machine" : rec && !slug ? "not on GitHub" : repoGone(rec) ? "its GitHub identity is gone" : rec && rec.identity ? `acts as ${rec.identity}` : rec && rec.no_identity ? "no GitHub identity" : rec ? "no GitHub identity yet" : ""].filter(Boolean).join(" · ");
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
    const moved = RP.move.said;
    const moveSaid = moved ? `<div class="rpset" data-row="move"><div class="rpsaid${moved.tone ? ` ${moved.tone}` : ""}" data-said="move" aria-live="polite">${esc(moved.text)}</div></div>` : "";
    if (mv) html += repoMoveRows(mv);
    // A repo that runs here can be moved (SKEIN-1750, repo-move.js).
    else html += (rec.archived ? "" : repoMoveOffer()) + repoMoveRestartedRow(rec) + moveSaid;
    html += `<div class="rpshead rpsub">Removing</div>`;
    const a = repoArchive(rec, rows);
    const asaid = RP.said.archive;
    // A repo moved away or waiting here is not unarchived by hand (`set_archived` refuses both):
    // its move's own rows above are how it comes back or starts.
    if (!mv || mv.kind === "moving") html += `<div class="rpset" data-row="archive"><div class="rpsk"><span class="rpsl">${a.archived ? "Archived" : "Archive"}</span>`
      + `<button type="button" class="btn" id="rparchive"${RP.busy.archive ? " disabled" : ""}>${esc(RP.busy.archive ? (a.archived ? "Unarchiving…" : "Archiving…") : a.button)}</button></div>`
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
  const said = RP.backSaid, busy = RP.busy.back || "";
  if (!back.length && !said) return "";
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
// its method, for the route check.
async function repoBackPost(what, send) {
  const rp = RP, id = rp.id;
  if (!id || rp.busy.back) return;
  const before = repoMovedBack(rp.rec).length;
  rp.busy.back = what; rp.backSaid = null;
  renderRepo();
  try {
    const d = await send();
    rp.rec = { ...rp.rec, moved_back: d.moved_back || [] };
    const left = repoMovedBack(rp.rec).length;
    const text = what !== "check" ? `Accepted. The mirror now has the master copy's ${what}.`
      : left < before ? "Checked: the master copy has the old tip back, so the mirror and the master copy agree again."
      : "Checked: the master copy still has the new history, so the old tip is still kept in the mirror.";
    rp.backSaid = { text: left ? text : `${text} Nothing in the master copy has moved backwards now.`, tone: "ok" };
  } catch (e) {
    rp.backSaid = { text: `${what === "check" ? "Not checked" : "Not accepted"}: ${e.message}`, tone: "bad" };
    repoRefused(rp, rp.backSaid.text);
    // A refusal for a master copy that moved again: what it says now is read back.
    if (what !== "check") {
      const repos = await readJson("/api/repos").catch(() => null);
      const fresh = Array.isArray(repos) ? repos.find(r => r.id === id) : null;
      if (fresh) rp.rec = { ...rp.rec, moved_back: fresh.moved_back || [] };
    }
  }
  rp.busy.back = "";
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
  const r = repoRemoval(id, rows, RP.losses, { github: !!(RP.rec && RP.rec.slug), machineOnly: !!(RP.rec && RP.rec.machine_only), boxesRead: !!NX.boxesAt });
  const armed = repoRemoveArmed(id, RP.rm.typed) && !RP.busy.rm;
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
      + (saveOffered(RP.losses[l.name]) ? `<button type="button" class="btn" data-save="${esc(l.name)}" title="${esc(SAVE_SAYS)}"${saved.busy ? " disabled" : ""}>${saved.busy ? "Saving…" : "Download"}</button>` : "")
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
    + `<button type="button" class="btn danger" id="rprmgo"${armed ? "" : " disabled"}>${esc(RP.busy.rm ? "Removing…" : r.button)}</button></div></div>`, RP.id);
}
function closeRepoRemove() { RP.rm = { open: false, typed: "", said: "" }; repoSaves = {}; renderRepoRemove(); }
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
// A repo that is not here any more: its state goes, and its page to Fleet when it is the one open.
function repoGoneFromHere(rp) {
  repoPages.delete(rp.id);
  if (RP !== rp) return;
  RP = repoPage("");
  go("fleet");
}
async function removeRepoNow() {
  const rp = RP, id = rp.id;
  if (!repoRemoveArmed(id, rp.rm.typed) || rp.busy.rm) return;
  rp.busy.rm = true; rp.rm.said = "";
  renderRepoRemove();
  let d;
  try {
    d = await ask(`/api/repos/${encodeURIComponent(id)}`, { method: "DELETE", json: { name: rp.rm.typed.trim() } }) || {};
  } catch (e) {
    rp.busy.rm = false; rp.rm.said = `Not removed: ${e.message}`;
    repoRefused(rp, rp.rm.said);
    renderRepoRemove();
    loadBoxes();
    return;
  }
  for (const name of d.deleted || []) if (NX.tabs.includes(name)) closeBox(name, true);
  if (RP === rp) closeRepoRemove();
  repoGoneFromHere(rp);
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
  if (e.target.closest('[data-rm="recheck"]')) { askRepoLosses(RP).then(renderRepoRemove); return; }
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
  if (go) go.disabled = !repoRemoveArmed(RP.id, RP.rm.typed) || RP.busy.rm;
});
document.addEventListener("keydown", e => {
  if (RP.rm.open && e.key === "Enter" && e.target.id === "rptyped") removeRepoNow();
});

// ---------- a repo in a move (SKEIN-1774) ----------
// A command the person can run instead, shown whole and copyable: the page never withholds it. A
// `git` line for the master copy, or a line for the computer skein's sandbox runs on; never a bare
// `skein` one, which nothing the person reaches has.
function repoCommand(id, command) {
  return `<span class="rpcmd"><span class="mono" id="${id}">${esc(command)}</span>`
    + copyButton(command, "btn quiet") + `</span>`;
}
function repoMoveRows(mv) {
  const m = RP.move, busy = RP.busy.move;
  const said = m.said;
  const saidHtml = `<div class="rpsaid${said && said.tone ? ` ${said.tone}` : ""}" data-said="move" aria-live="polite">${esc((said && said.text) || "")}`
    + (said && said.code ? `<span class="rpmvanswer">Give this code to ${esc(said.where)}: <span class="mono" id="rpmvanswered">${esc(said.code)}</span></span>` : "")
    + `</div>`;
  const field = (label, placeholder, button) => `<label class="rptype">${esc(label)}<input type="text" id="rpmvcode" value="${esc(m.code)}" placeholder="${esc(placeholder)}" spellcheck="false" autocomplete="off"></label>`
    + `<button type="button" class="btn" id="rpmvgo"${busy ? " disabled" : ""}>${esc(busy ? "Asking…" : button)}</button>`;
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
    html += `<span class="rpwhen" id="rpmvdisk">${esc(disk)}</span>` + repoMoveLeftHtml(c && c.only_here, "rpmvleft")
      + `<div class="rpmvbtns"><button type="button" class="btn" id="rpmvback">${esc(mv.back.button)}…</button>`
      + `<button type="button" class="btn danger" id="rpmvdel">${esc(mv.del.button)}…</button></div>`
      + `<span class="rpwhen">${esc(mv.again)}</span>`
      + field(`The code the import on ${mv.to} ended with`, "16 letters and digits", "Show the code again");
  }
  return html + saidHtml + `</div>`;
}
async function askCopyLeftBehind(rp) {
  try {
    rp.move.copy = await ask(`/api/repos/${encodeURIComponent(rp.id)}/copy-left-behind`, { line: true });
  } catch (e) { rp.move.copy = { error: e.message }; }
  renderRepo();
}
// The code typed into the move's field, sent to the route its state names: the machine it left
// records the arrival and answers a code; the machine it reached starts it with that answer.
async function repoMoveCode() {
  const rp = RP, id = rp.id;
  const mv = repoMove(rp.rec);
  const code = rp.move.code.trim();
  if (!mv || rp.busy.move) return;
  if (!code) { rp.move.said = { text: "Type the code first.", tone: "bad" }; renderRepo(); return; }
  rp.busy.move = true; rp.move.said = null;
  renderRepo();
  let d;
  try {
    // Each route written whole where it is called, so the route gate reads which one is asked.
    d = mv.kind === "arrival"
      ? await ask(`/api/repos/${encodeURIComponent(id)}/finish-arrival`, { method: "POST", json: { code } })
      : await ask(`/api/repos/${encodeURIComponent(id)}/record-arrival`, { method: "POST", json: { code } });
  } catch (e) {
    rp.busy.move = false;
    rp.move.said = { text: `${mv.kind === "arrival" ? "Not started" : "Not recorded"}: ${e.message}`, tone: "bad" };
    repoRefused(rp, rp.move.said.text);
    renderRepo();
    return;
  }
  rp.busy.move = false; rp.move.code = "";
  if (mv.kind === "arrival") {
    const started = (d.started || []).length ? ` Started ${d.started.join(", ")}.` : "";
    const warn = (d.warnings || []).length ? ` ${d.warnings.join(" ")}` : "";
    rp.move.said = { text: `${id} runs here now.${started}${warn}`, tone: warn ? "bad" : "ok" };
  } else {
    const warn = (d.warnings || []).length ? ` ${d.warnings.join(" ")}` : "";
    rp.move.said = {
      text: `Recorded: ${id} is moved, and the copy here is not started from now on.${warn}`, tone: warn ? "bad" : "ok",
      where: mv.to, code: d.answer,
    };
  }
  await repoReadAgain(rp);
}
// After an act that changed a repo and its boxes: the lists, and its page when it is the one open.
const repoReadAgain = rp => Promise.all([RP === rp && loadRepoPage(rp.id), loadBoxes(), loadRepos()]);
// Bring it back here and Delete the copy here (screen 13's after state): each says what it costs
// before anything is pressed, offers keeping it as it is, and goes only with the name typed again,
// as the server checks it.
function renderRepoMoveBox() {
  let el = document.getElementById("rpmvbox");
  const mv = repoMove(RP.rec);
  if (!RP.move.open || !mv || mv.kind !== "moved") { if (el) el.remove(); return; }
  if (!el) {
    el = document.createElement("div");
    el.id = "rpmvbox";
    el.className = "rpover";
    document.body.appendChild(el);
  }
  const id = RP.id;
  const del = RP.move.open === "del";
  const a = del ? mv.del : mv.back;
  const armed = repoRemoveArmed(id, RP.move.typed) && !RP.busy.move;
  const c = RP.move.copy;
  let body = `<div id="rpmvboxsays">${esc(a.says)}</div>`;
  if (del) {
    body += !c ? `<div class="dim">Listing the copy here…</div>`
      : c.error ? `<div class="rpsaid bad">Could not list the copy here: ${esc(c.error)}</div>`
      : `<div class="rplose" id="rpmvpaths">${c.paths.map(p => `<div class="rplrow" data-path="${esc(p.path)}"><span class="mono rpmvpath">${esc(p.path)}</span><span class="mono dim">${esc(p.size)}</span></div>`).join("")}</div>`
        + `<div id="rpmvtotal">${esc(c.size)} in all. ${esc(a.kept)}</div>` + repoMoveLeftHtml(c.only_here, "rpmvonly");
  } else {
    body += `<div class="dim" id="rpmvsafe">${esc(a.safe)}</div>`;
  }
  body += `<label class="rptype">Type <span class="mono">${esc(id)}</span> to confirm<input type="text" id="rpmvtyped" value="${esc(RP.move.typed)}" spellcheck="false" autocomplete="off" aria-label="The repo's name"></label>`
    + `<div class="rpsaid bad" id="rpmvboxsaid" aria-live="polite">${esc(RP.move.dsaid)}</div>`;
  redraw(el, `<div class="rpcard" role="dialog" aria-label="${esc(a.button)}">`
    + `<div class="rpchead"><h2>${esc(a.button)}: ${esc(id)}</h2><span class="grow"></span><button type="button" class="btn quiet" data-mv="close" aria-label="Close">×</button></div>`
    + `<div class="rpcbody">${body}</div>`
    + `<div class="rpcfoot"><span class="grow"></span><button type="button" class="btn" data-mv="close">Keep it as it is</button>`
    + `<button type="button" class="btn${del ? " danger" : ""}" id="rpmvboxgo"${armed ? "" : " disabled"}>${esc(RP.busy.move ? (del ? "Deleting…" : "Bringing it back…") : a.go)}</button></div></div>`, RP.id);
}
function closeRepoMoveBox() { Object.assign(RP.move, { open: "", typed: "", dsaid: "" }); renderRepoMoveBox(); }
async function repoMoveBoxGo() {
  const rp = RP, id = rp.id, typed = rp.move.typed;
  const del = rp.move.open === "del";
  if (!repoRemoveArmed(id, typed) || rp.busy.move) return;
  rp.busy.move = true; rp.move.dsaid = "";
  renderRepoMoveBox();
  let d;
  try {
    const name = typed.trim();
    d = (del
      ? await ask(`/api/repos/${encodeURIComponent(id)}/delete-copy`, { method: "POST", json: { name } })
      : await ask(`/api/repos/${encodeURIComponent(id)}/bring-back`, { method: "POST", json: { name } })) || {};
  } catch (e) {
    rp.busy.move = false; rp.move.dsaid = `${del ? "Not deleted" : "Not brought back"}: ${e.message}`;
    repoRefused(rp, rp.move.dsaid);
    renderRepoMoveBox();
    return;
  }
  rp.busy.move = false;
  if (RP === rp) closeRepoMoveBox();
  if (del) {
    repoGoneFromHere(rp);
    await Promise.all([loadBoxes(), loadRepos()]);
    const warn = (d.warnings || []).length ? ` But: ${d.warnings.join(" ")}` : "";
    notice(`The copy of ${id} left here is deleted: ${(d.removed || []).length} place${(d.removed || []).length === 1 ? "" : "s"} removed. ${id} on the machine it went to is not touched.${warn}`, warn ? "warn" : "");
    return;
  }
  rp.move.said = { text: [`${id} is back here. Its boxes start again when started.`, ...(d.warnings || [])].join(" "), tone: "ok" };
  await repoReadAgain(rp);
}
document.addEventListener("click", e => {
  const over = e.target.closest("#rpmvbox");
  if (!over) return;
  if (e.target.closest('[data-mv="close"]')) { closeRepoMoveBox(); return; }
  if (e.target.closest("#rpmvboxgo")) repoMoveBoxGo();
});
document.addEventListener("input", e => {
  if (e.target.id === "rpmvcode") { RP.move.code = e.target.value; return; }
  if (e.target.id !== "rpmvtyped") return;
  RP.move.typed = e.target.value;
  const go = document.getElementById("rpmvboxgo");
  if (go) go.disabled = !repoRemoveArmed(RP.id, RP.move.typed) || RP.busy.move;
});
document.addEventListener("keydown", e => {
  if (e.key === "Enter" && e.target.id === "rpmvcode") { repoMoveCode(); return; }
  if (RP.move.open && e.key === "Enter" && e.target.id === "rpmvtyped") repoMoveBoxGo();
});

// ---------- Archive (SKEIN-1657) ----------
// Archive's press: at once when no box of the repo has work running, and otherwise the row names
// those that have and asks. The jobs are read again, since they decide it.
async function pressArchive() {
  const rp = RP;
  await loadJobs();
  if (RP !== rp) return;
  rp.archiveAsk = repoArchiveAsk(repoWorking(NX.boxes, NX.jobs, rp.id, groupOf));
  if (!rp.archiveAsk) { archiveRepoNow(true); return; }
  renderRepo();
  document.getElementById("rparchiveask")?.scrollIntoView({ block: "nearest" });
}
// The flag is written and the running boxes stopped by the server; this redraws from its answer
// and says which boxes stopped, or which would not.
async function archiveRepoNow(on) {
  const rp = RP, id = rp.id;
  if (!id || rp.busy.archive) return;
  rp.busy.archive = true; rp.archiveAsk = ""; rp.said.archive = null; rp.writes++;
  renderRepo();
  try {
    const d = await ask(`/api/repos/${encodeURIComponent(id)}/archive`, { method: "POST", json: { archived: on }, line: true }) || {};
    // A move called off by unarchiving is gone from the record, which leaves the field out.
    if (rp.rec && d.repo && d.repo.id === id) rp.rec = { ...rp.rec, archived: !!d.repo.archived, moving: d.repo.moving };
    const stopped = (d.stopped || []).length ? ` Stopped ${d.stopped.join(", ")}.` : "";
    const warn = (d.warnings || []).length ? ` ${d.warnings.join(" ")}` : "";
    rp.said.archive = { text: `${on ? "Archived." : "Unarchived."}${stopped}${warn}`, tone: warn ? "bad" : "ok" };
    if (warn) repoRefused(rp, rp.said.archive.text);
  } catch (e) {
    rp.said.archive = { text: `Not ${on ? "archived" : "unarchived"}: ${e.message}`, tone: "bad" };
    repoRefused(rp, rp.said.archive.text);
  }
  rp.busy.archive = false; rp.writes++;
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
// `send(rp)` makes the save and answers what to say; it runs even if the person has gone to another
// page, and a refusal then is a notice, since the row it belongs to is not on screen.
let repoSaving = Promise.resolve();
const repoLastSave = new Map();     // repo and setting -> its latest save, the one the row speaks of
function repoSave(key, fields, send) {
  const rp = RP, row = `${rp.id} ${key}`, settle = rdSent(fields);
  repoLastSave.set(row, settle);
  rp.said[key] = { text: "saving…", tone: "" };
  renderRepoAfterEvent();
  repoSaving = repoSaving.then(async () => {
    let said, ok = true;
    try { said = await send(rp); }
    catch (e) { ok = false; said = { text: `Not saved: ${e.message}`, tone: "bad" }; }
    settle(ok);
    if (repoLastSave.get(row) === settle) {
      repoLastSave.delete(row);
      rp.said[key] = said;
      if (RP !== rp && said.tone === "bad") notice(`In ${rp.id}'s settings: ${said.text}`, "warn");
    }
    renderRepo();
  });
  return repoSaving;
}
function saveRepoSetting(key, body, fields = []) {
  RP.writes++;
  return repoSave(key, fields, async rp => {
    try { return await sendRepoSetting(rp, key, body); } finally { rp.writes++; }
  });
}
async function sendRepoSetting(rp, key, body) {
  const id = rp.id;
  const rec = await ask(`/api/repos/${encodeURIComponent(id)}/settings`, { method: "POST", json: body, line: true });
  // A change of connection retires the tokens its boxes held from the old one (SKEIN-1753), and
  // the answer says what became of them: revoked, or not yet and why.
  const t = rec && rec.tracking;
  const told = t ? [t.said, ...(t.warnings || [])].filter(Boolean) : [];
  if (rec && rec.id === id) {
    const { tracking, ...fields } = rec;
    rp.rec = { ...rp.rec, ...fields };
    // The record leaves out an identity it does not have and reading only when it is off, so the
    // merge above would keep the old ones; and the switch when it is off.
    if (key === "local_identity") Object.assign(rp.rec, { identity: rec.identity || "", identity_reads_only: !!rec.identity_reads_only });
    if (key === "jobs_may_leave") rp.rec.jobs_may_leave = !!rec.jobs_may_leave;
    if (key === "identity") {
      Object.assign(rp.rec, { identity: rec.identity || "", no_identity: !!rec.no_identity, identity_note: rec.identity_note || "", identity_candidates: rec.identity_candidates || [] });
      // The identities to pick from are read only for a repo with none (`loadRepoPage`).
      if (RP === rp && !rp.ids && !rp.idsUnread && !rec.identity) loadRepoPage(id);
    }
  }
  if (key === "kinds") rp.kinds = await readJson(`/api/repos/${encodeURIComponent(id)}/kinds`).catch(() => null) || rp.kinds;
  rp.restart[key] = repoStillOld(repoBoxRows(NX.boxes, id, { groupOf, labelOf, railDot }), key);
  return { text: ["Saved.", ...told].join(" "), tone: t && (t.warnings || []).length ? "bad" : "ok" };
}
// Asked apart from the rest of the page: the server measures the folders to answer. An answer a save
// overtook is dropped, since the save asks again.
async function readRepoCiBuilds(rp) {
  const wrote = rp.ciWrites;
  let ci = null, unread = "";
  try { ci = await readJson(`/api/repos/${encodeURIComponent(rp.id)}/ci-builds`); } catch (e) { unread = e.message; }
  if (!ci && !unread) unread = "skein did not answer with them.";
  if (wrote !== rp.ciWrites) return;
  if (ci || !rp.ci) { rp.ci = ci; rp.ciUnread = unread; }
  renderRepo();
}
function saveRepoCiBuilds(key, el) {
  const sent = el.value;
  return repoSave(key, [el], async rp => {
    const id = rp.id;
    const kept = rp.ci || await readJson(`/api/repos/${encodeURIComponent(id)}/ci-builds`);
    if (!kept) throw new Error("skein did not answer with its CI build folders. Open the repo's page and change it again.");
    const was = kept.output.declared;
    const body = { dirs: was.dirs || [], cap: was.cap || "" };
    if (key === "ci_dirs") body.dirs = sent.split("\n").map(d => d.trim()).filter(Boolean);
    else body.cap = sent.trim();
    const declared = await ask(`/api/repos/${encodeURIComponent(id)}/ci-builds`, { method: "POST", json: body, line: true });
    rp.ciWrites++;
    const ci = rp.ci || kept;
    rp.ci = { ...ci, output: { ...ci.output, declared } };
    // What the folders hold and the cap in force are the server's to say.
    readRepoCiBuilds(rp);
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
  const rp = RP, r = boxRestarts.get(name);
  if (!r || !r.asking) return;
  const run = restartBoxNow(name, r.plan);
  renderRepo();
  await run;
  const came = boxRestarts.get(name);
  if (!came || came.asking) return;
  const ok = came.tone === "ok";
  if (ok) rp.restart.kinds = (rp.restart.kinds || []).filter(n => n !== name);
  rp.said.kinds = { text: ok ? `${name} restarted with the new caches.` : came.said, tone: came.tone };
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
    if (e.target.closest("#rpbackcheck")) { repoBackPost("check", () => ask(`/api/repos/${encodeURIComponent(RP.id)}/check-master`, { method: "POST" })); return; }
    const accept = e.target.closest("[data-accept]");
    if (accept) { repoBackPost(accept.dataset.accept, () => ask(`/api/repos/${encodeURIComponent(RP.id)}/accept-history`, {
        method: "POST", json: { branch: accept.dataset.accept, now: accept.dataset.now || null },
      }));
      return;
    }
    const mvOpen = e.target.closest("#rpmvback, #rpmvdel");
    if (mvOpen) {
      Object.assign(RP.move, { open: mvOpen.id === "rpmvdel" ? "del" : "back", typed: "", dsaid: "" });
      renderRepoMoveBox();
      document.getElementById("rpmvtyped")?.focus();
      return;
    }
    if (e.target.closest("#rprm")) {
      RP.rm = { open: true, typed: "", said: "" };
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
// opened at once so its start steps are on screen (the box view draws them, SKEIN-1629). A person who
// has gone elsewhere since the press is left there: the rail has the box.
async function newBoxFromRepo(id) {
  const rp = RP;
  // What the last press was refused with is not said of this one.
  if (rp.said.new) { delete rp.said.new; renderRepo(); }
  const btn = document.getElementById("rpnew");
  const again = () => { if (btn) { btn.disabled = false; btn.textContent = "New box"; } };
  if (btn) { btn.disabled = true; btn.textContent = "Making a box…"; }
  try {
    const { box } = await ask(`/api/repos/${encodeURIComponent(id)}/box-name`);
    await ask(`/api/boxes/${encodeURIComponent(box)}/create`, { method: "POST", json: { repo: id } });
    await loadBoxes();
    if (NX.place === "repo" && NX.repo === id) openBox(box);
    else again();
  } catch (e) {
    rp.said.new = { text: `No box was made: ${e.message}`, tone: "bad" };
    repoRefused(rp, rp.said.new.text);
    again();
    renderRepo();
  }
}
