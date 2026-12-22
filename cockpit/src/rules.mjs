// A box's Rules tab (SKEIN-1995): its standing rules as `GET /api/boxes/:name/rules` answers them
// (`box_rules::BoxRules` in src/box_rules.rs), and what the owner's changes send to
// `POST /api/boxes/:name/rules` (`box_rules::Change`).
//
// skein does not tidy the rules on its own. The owner adds, edits, retracts and merges them here,
// and answers the box's asks; the box's agent tidies its own with `change_rule` when it chooses.
//
// Every text here is the owner's or the box's own words, escaped by the page.

// The longest rule, in characters: `box_rules::RULE_MAX`.
export const RULES_TEXT_MAX = 500;

// From this many active rules the tab offers a filter: a list that no longer fits a screen.
export const RULES_FILTER_AT = 12;

// How far a rule reaches: `box_rules::Rule::scope`. Anything not named is this box's alone.
export function rulesScope(s) {
  return s === "repo" || s === "person" ? s : "box";
}

// The scope the Add form starts at: the repo, when the box has one. The owner decided at the
// November 2026 checkpoint (its question 12) that a rule given to one box reaches its siblings by
// default, with "this box only" the exception.
export function rulesAddScope(repo) {
  return repo ? "repo" : "box";
}

// The box tab's Add form's choices of reach, in order: every box of the repo only when the box has
// one. A rule for every box in every repo is added on the Memory page, which keeps those.
export function rulesScopeChoices(repo) {
  return [
    { scope: "box", label: "This box" },
    ...(repo ? [{ scope: "repo", label: `Every box of ${repo}` }] : []),
  ];
}

// The Memory page's rules (SKEIN-1525), as `GET /api/repos/:id/rules` answers them
// (`box_rules::SharedRules`): the active ones for every box in every repo, and the active ones for
// every box of the repo, each drawn as the box tab draws a rule, and how many have gone from each.
export function rulesShared(read) {
  const repo = (read && read.repo) || "";
  const all = [...((read && read.person) || []), ...((read && read.repoRules) || [])];
  const byId = new Map(all.filter(e => e && e.id).map(e => [e.id, e]));
  const of = entries => {
    const mine = Array.isArray(entries) ? entries : [];
    const { active } = rulesLists({ entries: mine });
    // How each gone rule went, counted: "2 retracted · 1 widened to every box".
    const counts = new Map();
    for (const e of mine.filter(e => e && (e.state === "retracted" || e.state === "replaced"))) {
      const how = rulesGoneSays(e, byId.get(e.replacedBy), repo).replace(/^merged into.*/, "merged");
      counts.set(how, (counts.get(how) || 0) + 1);
    }
    return { active, gone: [...counts].map(([how, n]) => `${n} ${how}`).join(" · ") };
  };
  return { person: of(read && read.person), repo: of(read && read.repoRules) };
}

// The line under each of the Memory page's two lists: which boxes keep them, and how many that is now.
export function rulesReachSays(scope, read, repo) {
  const n = Number((read && (scope === "person" ? read.boxes : read.repoBoxes)) || 0);
  const boxes = `${n} box${n === 1 ? "" : "es"} now`;
  return scope === "person"
    ? `Every box in every repo keeps these, ${boxes}, and any box made later. Only you set them; a box asks you in the Inbox.`
    : `Every box of ${repo} keeps these, ${boxes}, and any box of it made later.`;
}

// The Memory page's Add form's choices, in order: the repo first, as a rule given to a repo's box
// reaches its siblings by default (decision 12).
export function rulesSharedChoices(repo) {
  return [
    { scope: "repo", label: `Every box of ${repo}` },
    { scope: "person", label: "Every box, in every repo" },
  ];
}

// Who set a rule, as the tab says it: a rule that reaches past this box is said so whoever set it,
// since that is what matters about it; otherwise the owner or the box.
export function rulesWho(rule) {
  if (rule && rule.scope === "person") return { key: "repo", label: "every box", title: "Kept by every box in every repo, set by you" };
  if (rule && rule.scope === "repo") return { key: "repo", label: "repo-wide", title: "Kept by every box of this box's repo" };
  if (rule && rule.setBy === "owner") return { key: "owner", label: "you", title: "Set by you" };
  return { key: "box", label: "the box", title: "Set in the box, by its agent or at its terminal" };
}

// The answer split for the tab: the active rules in the order they were set, the box's asks that
// wait, and the history (retracted and replaced rules), most recently gone first.
// What became of a rule that is gone, as its history says it: retracted, merged into another, or
// widened (SKEIN-1525), which is a replacement by a copy at a wider reach whose first step is
// `widen`. `repo` names the repo a widened rule now reaches every box of.
export function rulesGoneSays(e, into, repo = "") {
  if (e.state === "retracted") return "retracted";
  const first = into && Array.isArray(into.history) ? into.history[0] : null;
  if (into && first && first.op === "widen") {
    return into.scope === "person" ? "widened to every box" : `widened to every box of ${repo || "its repo"}`;
  }
  return into ? `merged into: ${into.text}` : "merged into another rule";
}

export function rulesLists(read, repo = "") {
  const entries = (read && Array.isArray(read.entries) ? read.entries : [])
    .filter(e => e && typeof e.id === "string" && typeof e.text === "string");
  const byId = new Map(entries.map(e => [e.id, e]));
  const steps = e => (Array.isArray(e.history) ? e.history : []);
  const row = e => ({ id: e.id, text: e.text, scope: rulesScope(e.scope), setAt: String(e.setAt || ""), who: rulesWho(e) });
  const active = entries.filter(e => e.state === "active").map(row);
  const past = entries.filter(e => e.state === "retracted" || e.state === "replaced").map(e => {
    const last = steps(e).at(-1);
    const into = e.state === "replaced" ? byId.get(e.replacedBy) : null;
    return {
      ...row(e),
      goneAt: String((last && last.at) || ""),
      how: rulesGoneSays(e, into, repo),
    };
  });
  past.sort((a, b) => (a.goneAt < b.goneAt ? 1 : a.goneAt > b.goneAt ? -1 : 0));
  const asks = (read && Array.isArray(read.proposals) ? read.proposals : [])
    .filter(p => p && p.state === "waiting" && typeof p.id === "string" && p.id)
    .map(p => {
      const ids = Array.isArray(p.ids) ? p.ids : [];
      // The rules it is about as they read now; one the list no longer holds is left out rather
      // than drawn as an empty rule, as the Inbox does.
      const before = ids.map(id => byId.get(id)).filter(Boolean).map(e => e.text);
      return { id: p.id, reason: String(p.reason || ""), at: String(p.at || ""), item: { rule: { ...p, before } } };
    });
  return { active, past, asks };
}

// A rule's text as the server keeps it (`box_rules::clean`): runs of white space made one space.
// `problem` is what the server would refuse it for, or "".
export function rulesClean(text) {
  const t = String(text || "").split(/\s+/).filter(Boolean).join(" ");
  if (!t) return { text: t, problem: "A rule cannot be empty." };
  const n = [...t].length;
  if (n > RULES_TEXT_MAX) return { text: t, problem: `A rule is at most ${RULES_TEXT_MAX} characters, and this one is ${n}.` };
  return { text: t, problem: "" };
}

// Why the picked rules cannot be merged, or "" when they can: two or more, all of one scope, as
// `box_rules::plan` asks.
export function rulesMergeProblem(picked, active) {
  const rows = (Array.isArray(active) ? active : []).filter(r => picked && picked.has(r.id));
  if (rows.length < 2) return "Pick two rules or more to merge.";
  if (rows.some(r => r.scope !== rows[0].scope)) return "Rules that reach different boxes cannot be merged: pick ones that are all for this box, all repo-wide, or all for every box.";
  return "";
}

// The merged text a merge starts from: the picked rules' texts in the list's order, one after the
// other, for the owner to rewrite.
export function rulesMergeDraft(picked, active) {
  return (Array.isArray(active) ? active : []).filter(r => picked && picked.has(r.id)).map(r => r.text).join(" ");
}

// The body of one change, with only the fields that change uses (CONTRIBUTING rule 4).
export function rulesChange(action, { id = "", ids = [], text = "", scope = "" } = {}) {
  switch (action) {
    case "add": return { action, text, scope: rulesScope(scope) };
    case "edit": return { action, id, text };
    case "retract": return { action, id };
    case "merge": return { action, ids: [...ids], text };
    case "widen": return { action, id, scope: rulesScope(scope) };
    case "accept": case "decline": return { action, id };
    default: return null;
  }
}

// What a retract takes away, said before it is sent.
export function rulesRetractSays(rule) {
  const scope = rulesScope(rule && rule.scope);
  const who = scope === "person" ? "Every box, in every repo, stops keeping it"
    : scope === "repo" ? "Every box of this repo stops keeping it" : "The box stops keeping it";
  return [`Retract “${rule ? rule.text : ""}”?`, `${who} from its next session start or compaction. It stays in the history below.`];
}

// What the tab says once a change is made.
export function rulesDoneSays(action) {
  const when = "The box reads it from its next session start or compaction.";
  switch (action) {
    case "add": return `Added. ${when}`;
    case "edit": return `Saved. ${when}`;
    case "retract": return `Retracted. ${when}`;
    case "merge": return `Merged. ${when}`;
    case "accept": return `Accepted. ${when}`;
    case "decline": return "Declined. The rules stay as they are.";
    default: return "";
  }
}

// The rows whose text or id has every word of `query` in it, ignoring case.
export function rulesMatch(rows, query) {
  const words = String(query || "").toLowerCase().split(/\s+/).filter(Boolean);
  const list = Array.isArray(rows) ? rows : [];
  if (!words.length) return list;
  return list.filter(r => {
    const hay = `${r.text} ${r.id}`.toLowerCase();
    return words.every(w => hay.includes(w));
  });
}
