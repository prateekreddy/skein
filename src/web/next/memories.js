// ---------- a repo's memory files (SKEIN-1648; screen 7's memories) ----------
//
// The files in the repo store's `memory/` directory, which every box of the repo reads and writes:
// the list on the left, the one open on the right with its history under it. skein does not own
// their format, so a file is shown as its text and nothing in it is parsed. The routes are
// `GET /api/repos/<id>/memory` for the list, `GET /api/repos/<id>/memory/file?name=` for one file
// and its history (`&at=<commit>` for how it read at a step), `POST` on the same path for an edit
// and `DELETE` for a delete (src/memories.rs). Every change is a commit in a history skein keeps
// outside the store, and a deleted file is put back from it.
//
// What is drawn is only ever the answer for the repo and the file on screen (`memoryIsFor`): a late
// answer for a repo the owner has left is dropped.
//
// Above the files, the rules that reach more than one box (SKEIN-1525): those for every box in
// every repo, which are changed only here, and those for every box of this repo. `GET` and `POST
// /api/repos/<id>/rules` (`box_rules::SharedRules` and `box_rules::Change`); a change is written to
// every box it reaches, which reads it from its next session start or compaction. A box's own
// rules, and its asks, stay on its Rules tab and in the Inbox.
const memEl = document.getElementById("mempage");
const memFresh = repo => ({
  repo, list: null, err: "", sel: "", file: null, fileErr: "", past: null, draft: null, theirs: null,
  said: null, del: false, busy: false,
});
let MM = memFresh("");
let memTicket = 0;
// The rules on the page: `mode` is "", "add", "edit" (of `id`) or "retract" (of `id`).
const mrFresh = repo => ({ repo, read: null, err: "", mode: "", id: "", scope: "repo", draft: "", said: null, busy: false });
let MR = mrFresh("");

function memoryCommands() {
  const repos = [...NX.repos].sort();
  return [
    ...repos.map(id => ({ sec: "Repos", label: `${id} memories`, meta: "what its agents remember, and its rules", run: () => openMemories(id) })),
    // Shown on any repo's Memory page, so the one open last, else the first.
    ...(repos.length ? [{ sec: "Repos", label: "Rules for every box", meta: "kept by every box in every repo", run: openMemoryPlace }] : []),
  ];
}
// The repo the rail's Memory entry and the palette's "Rules for every box" open (`memoryRailRepo`).
function memoryPlaceRepo() {
  const box = NX.place === "box" ? NX.boxes.find(b => b.name === NX.box) : null;
  return memoryRailRepo(NX.repos, MM.repo, box ? box.repo : "");
}
function openMemoryPlace() { openMemories(memoryPlaceRepo()); }
function openMemories(repo) {
  if (!repo) { go("inbox"); return; }
  // Another repo's page is not opened over text here that is not saved: this one is shown instead,
  // saying so, as another file is not (`pickMemory`).
  if (MM.repo && MM.repo !== repo && (memDirty() || mrTyped())) {
    if (memDirty()) { MM.past = null; MM.said = { text: `${MM.sel} has changes that are not saved. Save or discard them first, then open ${repo}'s.`, tone: "bad" }; }
    else MR.said = { text: `The rule you are writing is not saved. Save or cancel it first, then open ${repo}'s.`, tone: "bad" };
    NX.repo = MM.repo;
    go("memories");
    renderMemories();
    return;
  }
  if (MM.repo !== repo) MM = memFresh(repo);
  NX.repo = repo;
  go("memories");
  loadMemories();
}
// One request, answered with the body or thrown with the server's own words. Each caller writes its
// URL and its method out where it asks, which is what the server's route check reads.
async function memAsk(url, opts) {
  const r = await fetch(url, opts);
  if (!r.ok) {
    const e = new Error(((await r.text()) || r.statusText).trim().split("\n")[0]);
    e.status = r.status;
    throw e;
  }
  return r.json();
}
// Whether a rule is being written that is not what the page has for it.
function mrTyped() {
  if (MR.mode === "add") return !!MR.draft.trim();
  if (MR.mode !== "edit") return false;
  const { person, repo } = rulesShared(MR.read);
  return MR.draft !== (([...person.active, ...repo.active].find(r => r.id === MR.id) || {}).text || "");
}
const memDirty = () => !!MM.file && memoryChanged(MM.file.text, MM.draft);

async function loadSharedRules() {
  const repo = MM.repo;
  if (MR.repo !== repo) MR = mrFresh(repo);
  let read = null, err = "";
  try { read = await memAsk(`/api/repos/${encodeURIComponent(repo)}/rules`); } catch (e) { err = e.message; }
  if (MM.repo !== repo || MR.repo !== repo) return;
  if (read && read.repo !== repo) { read = null; err = "skein answered for another repo, so nothing is shown."; }
  // A rule being written stays on the page with the rules last read, and the failure is said above it.
  if (err && MR.mode && MR.read) { MR.said = { text: `The rules could not be read again: ${err}`, tone: "bad" }; renderMemRules(); return; }
  MR.read = read; MR.err = err;
  renderMemRules();
}
// One change, as the owner. The answer is the rules after it; a refusal keeps what was typed.
async function sendSharedRule(body) {
  const repo = MR.repo;
  if (!body || MR.busy) return;
  MR.busy = true; MR.said = { text: "saving…", tone: "" };
  renderMemRules();
  let after = null, err = "";
  try {
    after = await memAsk(`/api/repos/${encodeURIComponent(repo)}/rules`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
  } catch (e) { err = e.message; }
  if (MR.repo !== repo) return;
  MR.busy = false;
  if (after && after.repo === repo) {
    MR.read = after; MR.mode = ""; MR.id = ""; MR.draft = ""; MR.scope = "repo";
    MR.said = { text: body.action === "widen" ? "Every box in every repo keeps it from its next session start or compaction." : rulesDoneSays(body.action).replace("The box reads", "Every box it reaches reads"), tone: "ok" };
  } else {
    MR.said = { text: `Not changed: ${err || "skein answered for another repo"}`, tone: "bad" };
  }
  renderMemRules();
  if (!after) document.getElementById("mrdraft")?.focus();
}
function mrSubmit() {
  const c = rulesClean(MR.draft);
  if (c.problem) return null;
  if (MR.mode === "add") return rulesChange("add", { text: c.text, scope: MR.scope });
  if (MR.mode === "edit") return rulesChange("edit", { id: MR.id, text: c.text });
  return null;
}
function mrFormState() {
  const go = document.getElementById("mrgo");
  if (go) go.disabled = MR.busy || !mrSubmit();
  const p = document.getElementById("mrproblem");
  if (p) p.textContent = MR.draft.trim() ? rulesClean(MR.draft).problem : "";
}
function mrFormHtml(label) {
  return `<div class="rlform" id="mrform">`
    + `<textarea id="mrdraft" class="rldraft" rows="2" aria-label="${esc(label)}" placeholder="One rule, in one line"${MR.busy ? " disabled" : ""}>${esc(MR.draft)}</textarea>`
    + (MR.mode === "add" ? `<div class="rlscope" role="radiogroup" aria-label="Which boxes keep it">`
      + rulesSharedChoices(MR.repo).map(c => `<label><input type="radio" name="mrscope" value="${esc(c.scope)}"${MR.scope === c.scope ? " checked" : ""}> ${esc(c.label)}</label>`).join("")
      + `</div>` : "")
    + `<div class="rlproblem" id="mrproblem">${esc(MR.draft.trim() ? rulesClean(MR.draft).problem : "")}</div>`
    + `<div class="rlbtns"><button type="button" class="btn primary" id="mrgo"${MR.busy || !mrSubmit() ? " disabled" : ""}>${esc(label)}</button>`
    + `<button type="button" class="btn quiet" id="mrcancel">Cancel</button></div></div>`;
}
function mrRowHtml(r, scope) {
  let html = `<li class="rule rlrow${MR.mode && MR.id === r.id ? " on" : ""}" data-mrule="${esc(r.id)}"><div class="rt">`;
  html += MR.mode === "edit" && MR.id === r.id ? mrFormHtml("Save") : `<div class="rltext">${esc(r.text)}</div>`;
  const when = r.setAt ? `<span class="dim" title="${esc(localStamp(r.setAt))}">${esc(ago((Date.now() - Date.parse(r.setAt)) / 1000))}</span>` : "";
  html += `<div class="rlmeta">${when}<span class="mono dim">${esc(r.id)}</span></div>`;
  if (MR.mode === "retract" && MR.id === r.id) {
    html += `<div class="rldel" role="alertdialog" aria-label="Retract this rule">`
      + rulesRetractSays(r).map(l => `<div>${esc(l)}</div>`).join("")
      + `<div class="rlbtns"><button type="button" class="btn" id="mrkeep">Keep it</button>`
      + `<button type="button" class="btn danger" id="mrgone"${MR.busy ? " disabled" : ""}>${MR.busy ? "Retracting…" : "Retract"}</button></div></div>`;
  }
  html += `</div>`;
  if (!MR.mode) {
    html += `<span class="rlacts"><button type="button" class="btn quiet" data-mredit="${esc(r.id)}">Edit</button>`
      + `<button type="button" class="btn quiet" data-mrretract="${esc(r.id)}">Retract…</button>`
      + (scope === "repo" ? `<button type="button" class="btn quiet" data-mrwiden="${esc(r.id)}" title="Every box in every repo keeps it instead">For every box</button>` : "")
      + `</span>`;
  }
  return html + `</li>`;
}
function memRulesHtml() {
  const repo = MR.repo;
  if (MR.err) return `<div class="note" id="mrnote">The rules for more than one box could not be read: ${esc(MR.err)}</div>`;
  if (!MR.read) return `<div class="note" id="mrnote">reading the rules for more than one box…</div>`;
  const { person, repo: ofRepo } = rulesShared(MR.read);
  const list = (title, id, scope, part) => `<div class="mrpart" id="${id}"><div class="lab">${esc(title)} (${part.active.length})</div>`
    + `<div class="dim mrsays">${esc(rulesReachSays(scope, MR.read, repo))}${part.gone ? ` No longer kept: ${part.gone}.` : ""}</div>`
    + (part.active.length ? `<ol class="rules">${part.active.map(r => mrRowHtml(r, scope)).join("")}</ol>` : `<div class="dim">None yet.</div>`) + `</div>`;
  let html = `<div class="rhd"><h2>Rules for more than one box</h2><span class="pgrow"></span>`
    + (MR.mode ? "" : `<button type="button" class="btn" id="mradd">Add a rule</button>`) + `</div>`
    + `<div class="rlsaid${MR.said && MR.said.tone ? ` ${MR.said.tone}` : ""}" id="mrsaid" role="status">${MR.said ? esc(MR.said.text) : ""}</div>`;
  if (MR.mode === "add") html += `<div class="rlbox">${mrFormHtml("Add")}</div>`;
  html += list("For every box, in every repo", "mrperson", "person", person) + list(`For every box of ${repo}`, "mrrepo", "repo", ofRepo);
  return html + `<div class="rfoot2 dim">A rule for one box is on that box's Rules tab, and a box's asks are in the Inbox.</div>`;
}
const memRulesSubject = () => `${MR.repo}:${MR.mode}:${MR.id}`;
function renderMemRules() {
  redraw(document.getElementById("memrules"), memRulesHtml(), memRulesSubject());
}
function mrStart(mode, id = "") {
  const { person, repo } = rulesShared(MR.read);
  MR.mode = mode; MR.id = id; MR.said = null; MR.scope = "repo";
  MR.draft = mode === "edit" ? ([...person.active, ...repo.active].find(r => r.id === id) || {}).text || "" : "";
  renderMemRules();
  document.getElementById(mode === "retract" ? "mrkeep" : "mrdraft")?.focus();
}

async function loadMemories() {
  const repo = MM.repo;
  renderMemories();
  loadSharedRules();
  let list = null, err = "";
  try { list = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory`); } catch (e) { err = e.message; }
  if (MM.repo !== repo) return;
  if (list && !memoryIsFor(list, repo)) { list = null; err = "skein answered for another repo, so nothing is shown."; }
  MM.list = list; MM.err = err;
  renderMemories();
  if (list && !MM.sel) {
    const first = memoryRows(list)[0];
    if (first) pickMemory(first.name);
  }
}
// Open one file. A file with changes not saved is not left without a word.
function pickMemory(name) {
  if (name !== MM.sel && memDirty()) {
    // From an earlier version back to the text typed, where Save and Discard are.
    MM.past = null;
    MM.said = { text: `${MM.sel} has changes that are not saved. Save or discard them first.`, tone: "bad" };
    renderMemories();
    return;
  }
  MM.sel = name; MM.file = null; MM.fileErr = ""; MM.past = null; MM.draft = null; MM.theirs = null; MM.said = null; MM.del = false;
  loadMemoryFile();
}
async function loadMemoryFile() {
  const repo = MM.repo, name = MM.sel;
  const ticket = ++memTicket;
  renderMemories();
  let file = null, err = "";
  try { file = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory/file?name=${encodeURIComponent(name)}`); } catch (e) { err = e.message; }
  if (ticket !== memTicket || MM.repo !== repo || MM.sel !== name) return;
  if (file && !memoryIsFor(file, repo, name)) { file = null; err = "skein answered for another file, so nothing is shown."; }
  MM.file = file; MM.fileErr = err;
  if (file && MM.draft == null && typeof file.text === "string") MM.draft = file.text;
  renderMemories();
}
async function showMemoryStep(commit) {
  const repo = MM.repo, name = MM.sel;
  const ticket = ++memTicket;
  let past = null;
  try { past = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory/file?name=${encodeURIComponent(name)}&at=${encodeURIComponent(commit)}`); }
  catch (e) { MM.said = { text: `That version could not be read: ${e.message}`, tone: "bad" }; }
  if (ticket !== memTicket || MM.repo !== repo || MM.sel !== name) return;
  if (past && !memoryIsFor(past, repo, name)) past = null;
  MM.past = past;
  if (past) MM.said = null;
  renderMemories();
}

// An edit, or a past version put back. `text` goes to the store's file and is one commit, the
// owner's. A file that moved since it was read is not overwritten: the answer is 409, the text typed
// stays in the editor, and what the file says now is shown under it. What is typed while it is being
// saved stays too, as a change not saved yet.
async function saveMemory(text, done) {
  const repo = MM.repo, name = MM.sel, was = MM.draft;
  if (!MM.file || MM.busy) return;
  MM.busy = true; MM.said = { text: "saving…", tone: "" };
  renderMemories();
  try {
    const file = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory/file`, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name, text, base: MM.file.rev }),
    });
    if (MM.repo !== repo || MM.sel !== name) { MM.busy = false; return; }
    if (!memoryIsFor(file, repo, name)) throw new Error("skein answered for another file");
    const more = MM.draft !== was;
    MM.file = file; MM.past = null; MM.theirs = null;
    if (!more) MM.draft = file.text;
    MM.said = { text: `${done} Every box of ${repo} reads the new text the next time it opens the file.${more && memDirty() ? " What you typed after that is not saved yet." : ""}`, tone: "ok" };
  } catch (e) {
    if (MM.repo !== repo || MM.sel !== name) { MM.busy = false; return; }
    MM.said = { text: `Not saved: ${e.message}`, tone: "bad" };
    if (e.status === 409) {
      try {
        const now = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory/file?name=${encodeURIComponent(name)}`);
        if (memoryIsFor(now, repo, name) && MM.repo === repo && MM.sel === name) {
          MM.file = now; MM.theirs = typeof now.text === "string" ? now.text : "";
          MM.said = { text: `${name} changed after you opened it, so nothing was written. Your text is still in the editor and what the file says now is under it. Save writes yours over it.`, tone: "bad" };
        }
      } catch { /* the refusal already says what happened */ }
    }
  }
  MM.busy = false;
  renderMemories();
  refreshMemoryList(repo);
}
async function deleteMemory() {
  const repo = MM.repo, name = MM.sel;
  if (!MM.file || MM.busy) return;
  MM.busy = true;
  renderMemories();
  try {
    const list = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory/file`, {
      method: "DELETE", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name, base: MM.file.rev }),
    });
    if (MM.repo !== repo) { MM.busy = false; return; }
    if (!memoryIsFor(list, repo)) throw new Error("skein answered for another repo");
    MM.list = list; MM.del = false; MM.draft = null; MM.theirs = null; MM.past = null; MM.busy = false;
    MM.said = { text: `${name} is deleted. Its earlier versions are below, and any of them can be put back.`, tone: "ok" };
    await loadMemoryFile();
    return;
  } catch (e) {
    if (MM.repo !== repo) { MM.busy = false; return; }
    MM.said = { text: `Not deleted: ${e.message}`, tone: "bad" };
    MM.del = false;
  }
  MM.busy = false;
  renderMemories();
  if (MM.sel === name) loadMemoryFile();
}
async function refreshMemoryList(repo) {
  try {
    const list = await memAsk(`/api/repos/${encodeURIComponent(repo)}/memory`);
    if (MM.repo === repo && memoryIsFor(list, repo)) { MM.list = list; renderMemoryList(); }
  } catch { /* the list on screen stays */ }
}

function memListHtml() {
  if (MM.err) return `<div class="note" id="memnote">${esc(MM.repo)}'s memory files could not be read: ${esc(MM.err)}</div>`;
  if (!MM.list) return `<div class="note" id="memnote">reading ${esc(MM.repo)}'s memory files…</div>`;
  const rows = memoryRows(MM.list, MM.sel);
  if (!rows.length) return `<div class="note" id="memnote">${esc(MM.repo)}'s agents have not written a memory file yet.</div>`;
  return rows.map(r => `<button type="button" class="mmrow${r.on ? " on" : ""}${r.deleted ? " gone" : ""}" data-mem="${esc(r.name)}" aria-pressed="${r.on}">`
    + `<span class="mmn mono">${esc(r.name)}</span><span class="mmm dim">${esc([r.note, r.size, r.modified ? ago((Date.now() - Date.parse(r.modified)) / 1000) : ""].filter(Boolean).join(" · "))}</span></button>`).join("");
}
function renderMemoryList() {
  const el = document.getElementById("memlist");
  if (el) redraw(el, memListHtml(), `${MM.repo}:${MM.sel}`);
}
function memHistoryHtml(f) {
  if (!f.history.length) return "";
  return `<div class="mmhist" id="memhist"><div class="lab">History</div>`
    + f.history.map(s => `<button type="button" class="mmstep${MM.past && MM.past.at === s.commit ? " on" : ""}" data-at="${esc(s.commit)}" title="Show how it read at this step">`
      + `<span class="mmhw">${esc(memoryStepSays(s))}</span><span class="mono dim">${esc(localStamp(s.at))}</span></button>`).join("") + `</div>`;
}
// The confirmation, in the page: what the delete costs, and the two answers.
function memDeleteHtml(f, entry) {
  return `<div class="mmdel" id="memdelbox" role="alertdialog" aria-label="Delete ${esc(f.name)}">`
    + memoryDeleteSays(MM.repo, entry).map(l => `<div>${esc(l)}</div>`).join("")
    + `<div class="mmdelb"><button type="button" class="btn" id="memdelkeep">Keep ${esc(f.name)}</button>`
    + `<button type="button" class="btn danger" id="memdelgo"${MM.busy ? " disabled" : ""}>${MM.busy ? "Deleting…" : `Delete ${esc(f.name)}`}</button></div></div>`;
}
function memFileHtml() {
  if (!MM.sel) return MM.list && MM.list.files.length ? `<div class="note">Choose a file.</div>` : "";
  const said = MM.said ? `<div class="mmsaid${MM.said.tone ? ` ${MM.said.tone}` : ""}" id="memsaid" role="status">${esc(MM.said.text)}</div>` : `<div class="mmsaid" id="memsaid" role="status"></div>`;
  let html = `<div class="mmhead"><h2 class="mono" id="memname">${esc(MM.sel)}</h2><span class="pgrow"></span>`;
  const f = MM.file;
  if (MM.fileErr) return html + `</div>${said}<div class="note" id="memfilenote">${esc(MM.sel)} could not be read: ${esc(MM.fileErr)}</div>`;
  if (!f) return html + `</div><div class="note" id="memfilenote">reading ${esc(MM.sel)}…</div>`;
  const entry = (MM.list && MM.list.files.find(x => x.name === f.name)) || { name: f.name, indexed: false };
  if (MM.past) {
    const step = f.history.find(s => s.commit === MM.past.at);
    html += (typeof MM.past.text === "string" ? `<button type="button" class="btn primary" id="memputback"${MM.busy ? " disabled" : ""}>Put this version back</button>` : "")
      + `<button type="button" class="btn" id="memnow">${f.exists ? "Back to the file now" : "Close this version"}</button></div>${said}`
      + `<div class="mmwas dim" id="mempastsays">How it read at ${esc(localStamp(MM.past.at && step ? step.at : ""))}: ${esc(step ? memoryStepSays(step) : "")}.</div>`
      + (typeof MM.past.text === "string" ? `<pre class="mmtext" id="mempast">${esc(MM.past.text)}</pre>` : `<div class="note" id="mempastnote">${esc(MM.past.note || "No text at this step.")}</div>`);
    return html + memHistoryHtml(f);
  }
  if (typeof f.text === "string") {
    const dirty = memDirty();
    html += `<button type="button" class="btn primary" id="memsave"${dirty && !MM.busy ? "" : " disabled"}>Save</button>`
      + `<button type="button" class="btn quiet" id="memdiscard"${dirty && !MM.busy ? "" : " disabled"}>Discard changes</button>`
      + `<button type="button" class="btn danger" id="memdel"${MM.busy ? " disabled" : ""}>Delete…</button></div>${said}`;
    if (MM.del) html += memDeleteHtml(f, entry);
    html += `<textarea class="mmtext" id="memtext" spellcheck="false" aria-label="${esc(f.name)}">${esc(MM.draft == null ? f.text : MM.draft)}</textarea>`;
    if (MM.theirs != null) html += `<div class="mmwas dim">What the file says now:</div><pre class="mmtext" id="memtheirs">${esc(MM.theirs)}</pre>`;
  } else {
    html += (f.exists ? `<button type="button" class="btn danger" id="memdel"${MM.busy ? " disabled" : ""}>Delete…</button>` : "") + `</div>${said}`;
    if (MM.del && f.exists) html += memDeleteHtml(f, entry);
    html += `<div class="note" id="memfilenote">${esc(f.note || "Nothing to show.")}</div>`;
  }
  return html + memHistoryHtml(f);
}
function renderMemories() {
  if (!memEl) return;
  const repo = MM.repo;
  if (!repo) { memEl.innerHTML = ""; return; }
  const n = MM.list ? MM.list.files.length : 0;
  const note = MM.list && MM.list.historyNote ? `<div class="note mmwarn" id="memhistnote">${esc(MM.list.historyNote)}</div>` : "";
  redraw(memEl, `<div class="phead"><h1>Memory</h1><button type="button" class="btn quiet mono" id="memrepo" title="Open ${esc(repo)}'s page">${esc(repo)}</button>`
    + `<span class="dim psub" id="memsub">${MM.list ? `${n} file${n === 1 ? "" : "s"} its agents share. Every box of ${esc(repo)} reads and writes them.` : ""}</span>`
    + `<span class="pgrow"></span><button type="button" class="btn quiet" id="memagain">Check again</button></div>${note}`
    + `<section class="mrrules" id="memrules" data-subject="${esc(memRulesSubject())}" aria-label="Rules for more than one box">${MR.repo === repo ? memRulesHtml() : ""}</section>`
    + `<h2 class="mmfiles">Memory files</h2><div class="mmpage"><div class="mmlist" id="memlist">${memListHtml()}</div><div class="mmfile" id="memfile" data-subject="${esc(MM.sel)}">${memFileHtml()}</div></div>`, repo);
}
if (memEl) {
  memEl.addEventListener("click", e => {
    const t = e.target;
    if (t.closest("#memrules")) {
      if (MR.busy) return;
      if (t.closest("#mradd")) { mrStart("add"); return; }
      if (t.closest("#mrcancel") || t.closest("#mrkeep")) { MR.mode = ""; MR.id = ""; MR.draft = ""; renderMemRules(); return; }
      if (t.closest("#mrgo")) { sendSharedRule(mrSubmit()); return; }
      if (t.closest("#mrgone")) { sendSharedRule(rulesChange("retract", { id: MR.id })); return; }
      const b = t.closest("[data-mredit],[data-mrretract],[data-mrwiden]");
      if (!b) return;
      if (b.dataset.mredit) mrStart("edit", b.dataset.mredit);
      else if (b.dataset.mrretract) mrStart("retract", b.dataset.mrretract);
      else if (b.dataset.mrwiden) sendSharedRule(rulesChange("widen", { id: b.dataset.mrwiden, scope: "person" }));
      return;
    }
    const row = e.target.closest("[data-mem]");
    if (row) { pickMemory(row.dataset.mem); return; }
    const step = e.target.closest("[data-at]");
    if (step) { showMemoryStep(step.dataset.at); return; }
    if (e.target.closest("#memrepo")) { openRepo(MM.repo); return; }
    if (e.target.closest("#memagain")) {
      loadMemories();
      // The file too, unless there is text typed that reading it again would replace.
      if (MM.sel && !memDirty()) { MM.draft = null; MM.past = null; loadMemoryFile(); }
      return;
    }
    if (e.target.closest("#memsave")) { saveMemory(MM.draft, "Saved."); return; }
    if (e.target.closest("#memdiscard")) {
      // The field is set back too: a redraw keeps what a field holds when the page draws the same
      // value again (redraw.js), and Discard draws the same file text.
      MM.draft = MM.file.text; MM.theirs = null; MM.said = null;
      const field = document.getElementById("memtext");
      if (field) field.value = MM.file.text;
      renderMemories(); return;
    }
    if (e.target.closest("#memdel")) { MM.del = true; renderMemories(); document.getElementById("memdelkeep")?.focus(); return; }
    if (e.target.closest("#memdelkeep")) { MM.del = false; renderMemories(); return; }
    if (e.target.closest("#memdelgo")) { deleteMemory(); return; }
    if (e.target.closest("#memnow")) { MM.past = null; renderMemories(); return; }
    if (e.target.closest("#memputback") && MM.past && typeof MM.past.text === "string") saveMemory(MM.past.text, "Put back.");
  });
  // The text typed is kept as it is typed and the page is not redrawn under the caret: only the two
  // buttons that depend on it are.
  memEl.addEventListener("change", e => {
    if (e.target.name === "mrscope") { MR.scope = rulesScope(e.target.value); mrFormState(); }
  });
  memEl.addEventListener("input", e => {
    if (e.target.id === "mrdraft") { MR.draft = e.target.value; mrFormState(); return; }
    if (e.target.id !== "memtext") return;
    MM.draft = e.target.value;
    const dirty = memDirty() && !MM.busy;
    for (const id of ["memsave", "memdiscard"]) { const b = document.getElementById(id); if (b) b.disabled = !dirty; }
  });
  memEl.addEventListener("keydown", e => {
    if (e.key === "Escape" && MR.mode && !MR.busy && e.target.closest("#memrules")) { e.preventDefault(); MR.mode = ""; MR.id = ""; MR.draft = ""; renderMemRules(); return; }
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && e.target.id === "mrdraft") { e.preventDefault(); sendSharedRule(mrSubmit()); return; }
    if (e.key === "Escape" && MM.del) { e.preventDefault(); MM.del = false; renderMemories(); }
  });
}
