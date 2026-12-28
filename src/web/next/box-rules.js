// ---------- a box's Rules: the standing rules it keeps, and the owner's hand on them (SKEIN-1995) ----------
//
// `GET /api/boxes/<name>/rules` answers every rule with who set it, when, and what became of it,
// and the box's asks (`box_rules::BoxRules`, src/box_rules.rs): the owner's record kept on the
// host, and the box's own read inside it. The owner adds, edits, retracts and merges rules, and
// answers the asks, with `POST` on the same path (`box_rules::Change`), which answers with the
// rules after the change. The box's keeper reads both records at each session start and
// compaction (src/plugin/hooks/keeper.ts), so a change reaches the agent then.
//
// skein does not tidy the rules itself; the keeper reminds the agent now and then that it may.
// The pure parts are cockpit/src/rules.mjs.
const rulesPane = document.getElementById("bp-rules");
const rulesRead = new Map();   // box -> the last answer, for the tab's count
const rulesShown = name => NX.place === "box" && NX.box === name && paneOf(name) === "rules";
// What the tab is doing for the box on screen: `mode` is "", "add", "edit" (of `id`), "retract"
// (of `id`) or "merge" (of `picked`); `draft` the text being written.
const rulesFresh = box => ({ box, mode: "", id: "", picked: new Set(), draft: "", scope: "box", said: null, unread: "", busy: false, past: false, q: "", putBack: false });
let RL = rulesFresh("");
// The rule being written, kept over a reload (typed.js) until it is sent or cancelled: `at` is whose
// rules it is among, `S` the form's state, here or on the Memory page. Nothing is stored over what is
// kept until that was put back (`S.putBack`).
function rulesKeep(at, S) {
  if (!S.putBack) return;
  if (["add", "edit", "merge"].includes(S.mode) && S.draft.trim()) {
    FORM_WORDS.set(at, { mode: S.mode, id: S.id, draft: S.draft, scope: S.scope, picked: [...(S.picked || [])] });
  } else FORM_WORDS.delete(at);
}
// Puts it back in `S`, over the rules `active` now. One that would change a rule no longer there has
// nowhere to go.
function rulesPutBack(at, S, active) {
  const kept = !S.putBack && !S.mode && FORM_WORDS.get(at);
  S.putBack = true;
  if (!kept) return;
  const there = new Set(active.map(r => r.id));
  if (kept.mode === "edit" && !there.has(kept.id)) { FORM_WORDS.delete(at); return; }
  Object.assign(S, { mode: kept.mode, id: kept.id, draft: kept.draft, scope: kept.scope });
  if (S.picked) S.picked = new Set(kept.picked.filter(id => there.has(id)));
}
const rulesAt = box => `rule/box/${box}`;

// Reads the box's rules. The last ones read stay when it fails, for `showRules` to draw under why.
async function loadRules(name) {
  try {
    rulesRead.set(name, await boxAsk(`/api/boxes/${encodeURIComponent(name)}/rules`));
    return null;
  } catch (e) {
    return e.message;
  } finally {
    if (NX.place === "box" && NX.box === name) renderBoxTabs();
  }
}
async function showRules(name) {
  if (RL.box !== name) RL = rulesFresh(name);
  if (!rulesRead.has(name)) rulesPane.innerHTML = `<div class="note">asking the box…</div>`;
  const failed = await loadRules(name);
  if (!rulesShown(name)) return;
  RL.unread = failed || "";
  if (rulesRead.has(name)) rulesPutBack(rulesAt(name), RL, rulesLists(rulesRead.get(name)).active);
  if (failed && !rulesRead.has(name)) { rulesPane.innerHTML = `<div class="note" id="rulesnote">could not read this box's rules: ${esc(failed)}</div>`; return; }
  renderRules();
}

// One change, as the owner. The answer is the rules after it; a refusal keeps what was typed.
async function sendRuleChange(body) {
  const name = RL.box;
  if (!body || RL.busy) return;
  RL.busy = true; RL.said = { text: "saving…", tone: "" };
  renderRules();
  let after = null, err = "";
  try {
    after = await ask(`/api/boxes/${encodeURIComponent(name)}/rules`, { method: "POST", json: body, line: 300 });
  } catch (e) { err = e.message; }
  if (after) FORM_WORDS.delete(rulesAt(name));
  if (RL.box !== name) return;
  RL.busy = false;
  if (after) {
    rulesRead.set(name, after);
    RL.unread = "";
    RL.mode = ""; RL.id = ""; RL.picked = new Set(); RL.draft = ""; RL.scope = "box";
    RL.said = { text: rulesDoneSays(body.action), tone: "ok" };
    if (NX.place === "box" && NX.box === name) renderBoxTabs();
  } else {
    RL.said = { text: `Not changed: ${err}`, tone: "bad" };
  }
  if (!rulesShown(name)) return;
  renderRules();
  // A refused change leaves its form open with what was typed, and the caret back in it.
  if (!after) document.getElementById("ruledraft")?.focus();
}

function rulesStart(mode, id = "") {
  const lists = rulesLists(rulesRead.get(RL.box));
  const box = boxNamed(RL.box);
  RL.mode = mode; RL.id = id; RL.said = null; RL.scope = rulesAddScope(box && box.repo);
  RL.picked = new Set();
  RL.draft = mode === "edit" ? ((lists.active.find(r => r.id === id) || {}).text || "") : "";
  renderRules();
  const focus = mode === "retract" ? "rulekeep" : mode === "merge" ? "" : "ruledraft";
  if (focus) document.getElementById(focus)?.focus();
}
function rulesStop() { RL.mode = ""; RL.id = ""; RL.picked = new Set(); RL.draft = ""; renderRules(); }

// The submit of the form open now, or null when what is typed would be refused.
function rulesSubmit() {
  const { active } = rulesLists(rulesRead.get(RL.box));
  const c = rulesClean(RL.draft);
  if (RL.mode === "add") return c.problem ? null : rulesChange("add", { text: c.text, scope: RL.scope });
  if (RL.mode === "edit") return c.problem ? null : rulesChange("edit", { id: RL.id, text: c.text });
  if (RL.mode === "merge") {
    if (rulesMergeProblem(RL.picked, active) || c.problem) return null;
    return rulesChange("merge", { ids: active.filter(r => RL.picked.has(r.id)).map(r => r.id), text: c.text });
  }
  return null;
}
// What stops the form from being sent, said under it; "" when it can be.
function rulesProblem() {
  const { active } = rulesLists(rulesRead.get(RL.box));
  if (RL.mode === "merge") {
    const m = rulesMergeProblem(RL.picked, active);
    if (m) return m;
  }
  return RL.draft.trim() ? rulesClean(RL.draft).problem : "";
}
// The form's text is kept as it is typed and the pane is not redrawn under the caret: only the
// submit button and the problem line under it are.
function rulesFormState() {
  rulesKeep(rulesAt(RL.box), RL);
  const go = document.getElementById("rulego");
  if (go) go.disabled = RL.busy || !rulesSubmit();
  const p = document.getElementById("ruleproblem");
  if (p) p.textContent = rulesProblem();
}

function rulesFormHtml(label) {
  const box = boxNamed(RL.box);
  const repo = RL.mode === "add" && box && box.repo ? box.repo : "";
  return `<div class="rlform" id="ruleform">`
    + `<textarea id="ruledraft" class="rldraft" rows="${RL.mode === "merge" ? 4 : 2}" aria-label="${esc(label)}" placeholder="One rule, in one line"${RL.busy ? " disabled" : ""}>${esc(RL.draft)}</textarea>`
    + (RL.mode === "add" ? `<div class="rlscope" role="radiogroup" aria-label="Which boxes keep it">`
      + rulesScopeChoices(repo).map(c => `<label><input type="radio" name="rulescope" value="${esc(c.scope)}"${RL.scope === c.scope ? " checked" : ""}> ${esc(c.label)}</label>`).join("")
      + `</div>` : "")
    + `<div class="rlproblem" id="ruleproblem">${esc(rulesProblem())}</div>`
    + `<div class="rlbtns"><button type="button" class="btn primary" id="rulego"${RL.busy || !rulesSubmit() ? " disabled" : ""}>${esc(label)}</button>`
    + `<button type="button" class="btn quiet" id="rulecancel">Cancel</button></div></div>`;
}

function rulesRowHtml(r, n) {
  const pick = RL.mode === "merge";
  const when = r.setAt ? `<span class="dim" title="${esc(localStamp(r.setAt))}">${esc(ago((Date.now() - Date.parse(r.setAt)) / 1000))}</span>` : "";
  let html = `<li class="rule rlrow${RL.mode && RL.id === r.id ? " on" : ""}" data-rule="${esc(r.id)}">`
    + (pick && r.scope !== "person" ? `<input type="checkbox" class="rlpick" data-pick="${esc(r.id)}" aria-label="Merge this rule"${RL.picked.has(r.id) ? " checked" : ""}>` : `<span class="rn mono">${n}</span>`)
    + `<div class="rt">`;
  if (RL.mode === "edit" && RL.id === r.id) {
    html += rulesFormHtml("Save");
  } else {
    html += `<div class="rltext">${esc(r.text)}</div>`;
  }
  html += `<div class="rlmeta"><span class="rlwho ${r.who.key}" title="${esc(r.who.title)}">${esc(r.who.label)}</span>${when}<span class="mono dim">${esc(r.id)}</span></div>`;
  if (RL.mode === "retract" && RL.id === r.id) {
    html += `<div class="rldel" role="alertdialog" aria-label="Retract this rule">`
      + rulesRetractSays(r).map(l => `<div>${esc(l)}</div>`).join("")
      + `<div class="rlbtns"><button type="button" class="btn" id="rulekeep">Keep it</button>`
      + `<button type="button" class="btn danger" id="rulegone"${RL.busy ? " disabled" : ""}>${RL.busy ? "Retracting…" : "Retract"}</button></div></div>`;
  }
  html += `</div>`;
  // A rule for every box in every repo is kept on the Memory page (SKEIN-1525), so it is changed
  // there, where every box it reaches is in view.
  if (!RL.mode && r.scope === "person") {
    html += `<span class="rlacts"><button type="button" class="btn quiet" data-memory="${esc(r.id)}" title="Rules for every box are changed on the Memory page">Change on the Memory page</button></span>`;
  } else if (!RL.mode) {
    html += `<span class="rlacts"><button type="button" class="btn quiet" data-edit="${esc(r.id)}">Edit</button>`
      + `<button type="button" class="btn quiet" data-retract="${esc(r.id)}">Retract…</button></span>`;
  }
  return html + `</li>`;
}

function rulesAsksHtml(asks) {
  if (!asks.length) return "";
  return `<div class="rlasks" id="ruleasks"><div class="lab">The box asks (${asks.length})</div>`
    + asks.map(a => {
      const rule = inboxRule(a.item);
      const notes = inboxRuleNotes(rule);
      return `<div class="rlask" data-ask="${esc(a.id)}">${ruleAskHtml(rule)}`
        + (a.reason ? `<div class="idwhy"><span class="lab">Its reason, in its own words</span><span>${esc(a.reason)}</span></div>` : "")
        + `<div class="idopts"><button type="button" class="opt" data-accept="${esc(a.id)}"${RL.busy ? " disabled" : ""}><span class="ot">Accept</span><span class="on">${esc(notes.accept)}</span></button>`
        + `<button type="button" class="opt" data-decline="${esc(a.id)}"${RL.busy ? " disabled" : ""}><span class="ot">Decline</span><span class="on">${esc(notes.decline)}</span></button></div></div>`;
    }).join("") + `</div>`;
}

function rulesPastHtml(past) {
  if (!past.length) return "";
  let html = `<div class="rlpast"><button type="button" class="btn quiet" id="rulepast" aria-expanded="${RL.past}">${RL.past ? "Hide" : "Show"} history (${past.length})</button>`;
  if (RL.past) {
    html += `<ol class="rules rlgone" id="rulespast">` + past.map(r => `<li class="rule"><div class="rt"><div class="rltext">${esc(r.text)}</div>`
      + `<div class="rlmeta"><span>${esc(r.how)}</span>${r.goneAt ? `<span class="dim">${esc(localStamp(r.goneAt))}</span>` : ""}`
      + `<span class="rlwho ${r.who.key}" title="${esc(r.who.title)}">${esc(r.who.label)}</span></div></div></li>`).join("") + `</ol>`;
  }
  return html + `</div>`;
}

function renderRules() {
  const r = rulesRead.get(RL.box);
  if (!r || !rulesShown(RL.box)) return;
  rulesKeep(rulesAt(RL.box), RL);
  const box = boxNamed(RL.box);
  const { active, past, asks } = rulesLists(r, (box && box.repo) || "");
  const shown = rulesMatch(active, RL.q);
  let html = `<div class="rhd"><h2>Standing rules</h2><span class="dim">${active.length} active · kept across every compaction</span><span class="pgrow"></span>`;
  if (!RL.mode) {
    html += `<button type="button" class="btn" id="ruleadd">Add a rule</button>`
      + (active.length >= 2 ? `<button type="button" class="btn" id="rulemerge">Merge…</button>` : "");
  }
  html += `</div>`;
  // What is typed in the form or the filter stays, over the rules as last read.
  if (RL.unread) html += `<div class="rlsaid bad" id="rulesunread" role="status">${esc(`This box's rules could not be read again: ${RL.unread}. Below they are as last read.`)}</div>`;
  html += `<div class="rlsaid${RL.said && RL.said.tone ? ` ${RL.said.tone}` : ""}" id="rulessaid" role="status">${RL.said ? esc(RL.said.text) : ""}</div>`;
  if (RL.mode === "add") html += `<div class="rlbox">${rulesFormHtml("Add")}</div>`;
  if (RL.mode === "merge") {
    html += `<div class="rlbox"><div class="dim">Pick the rules to merge, then write the one rule that replaces them.</div>${rulesFormHtml(`Merge ${RL.picked.size} rules`)}</div>`;
  }
  html += rulesAsksHtml(asks);
  if (active.length >= RULES_FILTER_AT) {
    html += `<div class="rlfilter"><input type="search" id="rulefilter" placeholder="Filter the rules" aria-label="Filter the rules" value="${esc(RL.q)}">`
      + (RL.q ? `<span class="dim">${shown.length} of ${active.length}</span>` : "") + `</div>`;
  }
  // Numbered by place in the whole list, so a filtered row keeps its number.
  if (shown.length) html += `<ol class="rules" id="ruleslist">${shown.map(x => rulesRowHtml(x, active.indexOf(x) + 1)).join("")}</ol>`;
  if (r.note) html += `<div class="note" id="rulesnote">${esc(r.note)}</div>`;
  html += rulesPastHtml(past);
  html += `<div class="rfoot2 dim">The box's own record is <span class="mono">${esc(r.path)}</span>. Its agent may tidy the rules it set with change_rule, and asks you about yours.</div>`;
  redraw(rulesPane, html, RL.box);
}

if (rulesPane) {
  rulesPane.addEventListener("click", e => {
    const t = e.target;
    if (RL.busy) return;
    const on = sel => t.closest(sel);
    if (on("#ruleadd")) { rulesStart("add"); return; }
    if (on("#rulemerge")) { rulesStart("merge"); return; }
    if (on("#rulecancel") || on("#rulekeep")) { rulesStop(); return; }
    if (on("#rulego")) { sendRuleChange(rulesSubmit()); return; }
    if (on("#rulegone")) { sendRuleChange(rulesChange("retract", { id: RL.id })); return; }
    if (on("#rulepast")) { RL.past = !RL.past; renderRules(); return; }
    if (on("[data-memory]")) { const box = boxNamed(RL.box); openMemories((box && box.repo) || [...NX.repos].sort()[0] || ""); return; }
    const b = on("[data-edit],[data-retract],[data-accept],[data-decline]");
    if (!b) return;
    const d = b.dataset;
    if (d.edit) rulesStart("edit", d.edit);
    else if (d.retract) rulesStart("retract", d.retract);
    else if (d.accept) sendRuleChange(rulesChange("accept", { id: d.accept }));
    else if (d.decline) sendRuleChange(rulesChange("decline", { id: d.decline }));
  });
  rulesPane.addEventListener("change", e => {
    const t = e.target;
    if (t.name === "rulescope") { RL.scope = rulesScope(t.value); rulesFormState(); return; }
    if (t.dataset && t.dataset.pick) {
      const { active } = rulesLists(rulesRead.get(RL.box));
      const was = rulesMergeDraft(RL.picked, active);
      if (t.checked) RL.picked.add(t.dataset.pick); else RL.picked.delete(t.dataset.pick);
      // The merged text starts as the picked rules' texts, until the owner writes their own.
      if (RL.draft === was) RL.draft = rulesMergeDraft(RL.picked, active);
      renderRules();
    }
  });
  rulesPane.addEventListener("input", e => {
    if (e.target.id === "ruledraft") { RL.draft = e.target.value; rulesFormState(); return; }
    if (e.target.id === "rulefilter") { RL.q = e.target.value; renderRules(); }
  });
  rulesPane.addEventListener("keydown", e => {
    if (e.key === "Escape" && RL.mode && !RL.busy) { e.preventDefault(); e.stopPropagation(); rulesStop(); return; }
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey) && e.target.id === "ruledraft") {
      e.preventDefault();
      sendRuleChange(rulesSubmit());
    }
  });
}
