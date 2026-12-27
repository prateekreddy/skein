// The rail's box list: which repos are open, which fold to one line, and where stopped boxes go.
//
// The agreed design (the sketches' fourth round, ~/shared/skein-notes/product-review/ux/SKETCHES.md)
// has to survive many repos, so most of them fold. Read off the drawing rather than its caption:
// the caption says "repos with running boxes are open", and the drawing folds `billing` with two
// boxes working. What every open repo in it has, and no folded one does, is a box open in a tab or a
// box that needs you. So that is the rule, and running alone does not open a repo:
//
//   * a repo is OPEN when one of its running boxes is open in a tab, or needs you (`attn`, `error`);
//   * otherwise it FOLDS to one line saying how many of its boxes are running;
//   * every stopped box, whatever its repo, sits in one folded line at the end;
//   * a person's own click on a repo or on the stopped line overrides the rule for that line;
//   * a filter shows every match unfolded, the stopped ones too, because a search that answers
//     "it is in there somewhere, folded" has not answered;
//   * an archived repo (SKEIN-1657) is not in the rail at all, nor are its boxes, filter or no
//     filter: only its name, in one line of archived repos at the very end, to reach its page.
//
// Leaf functions only, like every module here (cockpit/build.mjs concatenates them and refuses an
// import): `groupOf` from groups.mjs is the caller's to pass, so the page and the tests use the one
// definition of what a state means rather than a second copy of it.

// The line that stopped boxes fold into, as the key a person's click is remembered under. Not a
// legal repo id (repo ids are slugs), so it cannot collide with one.
export const RAIL_STOPPED = " stopped";

// Every visiting box's name starts with this (`repos::VISITING_PREFIX`): a box skein made to run
// another machine's heavy job (SKEIN-1742). No repo a person adds may take the prefix (SKEIN-1796),
// and every box of a person's repo is named after its repo, so the name is skein's alone to give.
export const VISITING_PREFIX = "visiting-";

// The boxes the page shows, from `/api/boxes` (SKEIN-1799): a visiting box is not one. It has no
// agent, so nothing a box row offers (open, attach, ask, restart) means anything for it, and its
// job is already on Fleet's Heavy jobs, as "from m3-max · synapse/amber-fox" (SKEIN-1744). An entry
// with no name is nothing the page could draw, and goes too.
export function personsBoxes(boxes) {
  return (Array.isArray(boxes) ? boxes : [])
    .filter(b => b && typeof b.name === "string" && !b.name.startsWith(VISITING_PREFIX));
}

// The engine's states the groups do not know (SKEIN-1629), each with the dot it means: a start under
// way is work, a failed start needs you, and a box whose engine went quiet is up but unread, which
// is its own dim dot and never the hollow stopped one (a stopped box is filed under "Stopped boxes").
const RAIL_ENGINE_DOTS = { starting: "work", failed: "attn", "not-reporting": "quiet" };

// What the rail says when it has no box to list, or "" when it says nothing: `listed` is whether
// anything else is drawn (an archived repos' line, say). With no repo but archived ones and no box,
// it says where repos will be listed whether or not anything else is drawn (screen 15), and only
// once both the boxes and the repos have been read, so a page still reading does not say it.
export function railEmpty({ filter = "", boxesRead = false, reposRead = false, repos = [], archived = [], boxes = [], listed = false } = {}) {
  if (filter) return listed ? "" : "No box matches.";
  if (!boxesRead) return listed ? "" : "Reading the fleet…";
  const live = (repos || []).filter(r => !(archived || []).includes(r));
  if (reposRead && !live.length && !(boxes || []).length) return "No repos yet. Each repo you add is listed here with its boxes.";
  return listed ? "" : "No boxes yet.";
}

// Which coloured dot a state is drawn with, in the sketch's four colours plus the hollow stopped one
// and the dim quiet one.
export function railDot(state, groupOf) {
  if (Object.prototype.hasOwnProperty.call(RAIL_ENGINE_DOTS, state)) return RAIL_ENGINE_DOTS[state];
  const g = groupOf(state);
  if (g === "error") return "attn";
  if (g === "attn") return "wait";
  if (g === "working") return "work";
  if (g === "stale") return "stop";
  // Not the hollow one, and not under "Stopped boxes": it may be running (SKEIN-2095).
  if (g === "unknown") return "quiet";
  return "done";
}

// The dot of an open tab, whose box may not be in the list: hollow is a box known not to run, so
// until the list has been read (`boxesRead`) the tab has the dim dot of one skein cannot tell about.
export function tabDot(box, boxesRead, dotOf) {
  return box ? dotOf(box.state) : boxesRead ? "stop" : "quiet";
}

// Most urgent first, for the one dot a folded repo shows.
const RAIL_URGENCY = ["attn", "wait", "work", "done", "quiet"];

// The short note on a box's row. Only what the dot cannot say. `asked` is whether the Inbox holds
// something of it for its owner, which a box at work can have.
export function railNote(box, groupOf, asked = false) {
  const g = groupOf(box.state);
  if (g === "attn") return "needs you";
  if (g === "error") return "error";
  if (g === "stale") return "stopped";
  if (g === "working") return asked ? "asked you" : "";
  // "?" is the board's word for a time it cannot tell.
  if (g === "waiting") return box.age && box.age !== "?" ? `finished ${box.age}` : "finished";
  return g;
}

// Does the box match what was typed into the filter: its name, branch, repo or headline.
export function railMatches(box, filter) {
  const q = String(filter || "").trim().toLowerCase();
  if (!q) return true;
  return [box.name, box.branch, box.repo, box.headline]
    .some(f => String(f || "").toLowerCase().includes(q));
}

// The rail as data. `boxes` is `/api/boxes`'s rows; `repos` the registered repo ids, so a repo with
// no box at all still has its line. `open` is the names open in a tab; `folds` is what the person
// clicked, `{ [repo or RAIL_STOPPED]: true (folded) | false (unfolded) }`. `engineState` is
// boxview.mjs's `boxEngineState`, the caller's to pass like `groupOf`, and gives a starting, failed
// or quiet box its note ("step 3 of 7", "failed", "quiet 4 min"); `now` is what the quiet one is aged
// against, in milliseconds since the epoch. `archived` is the archived repos' ids: they and their
// boxes are left out, and come back as `archived`, sorted. `asks` is the names of the boxes with
// something in the Inbox that needs you.
//
// Returns `{ repos, stopped, archived }`:
//   repos:   [{ repo, folded, running, dot, boxes: [{ name, state, dot, note, open, branch }] }],
//            the open ones first and the folded ones after, each part in repo-name order. `boxes` is
//            all that are not stopped, and `running` how many of those are not `unknown`;
//   stopped: { folded, boxes: [...] } — `boxes` is every stopped box, folded or not.
export function railTree(boxes, { repos = [], archived = [], open = [], folds = {}, filter = "", asks = [], groupOf, engineState, now = 0 } = {}) {
  const asking = new Set(asks);
  const tabbed = new Set(open);
  const filtering = !!String(filter || "").trim();
  const away = new Set(archived);
  const byRepo = new Map();
  for (const id of repos) if (!away.has(id)) byRepo.set(id, []);
  const stopped = [];
  for (const b of boxes || []) {
    if (away.has(b.repo || "")) continue;
    if (!railMatches(b, filter)) continue;
    const e = engineState ? engineState(b, now) : null;
    const row = {
      name: b.name, state: b.state, branch: b.branch || "", repo: b.repo || "",
      dot: railDot(b.state, groupOf), note: e ? e.note : railNote(b, groupOf, asking.has(b.name)), open: tabbed.has(b.name),
    };
    // A repo whose boxes are all stopped still has its line ("none running"); the boxes go below.
    if (!byRepo.has(row.repo)) byRepo.set(row.repo, []);
    if (row.dot === "stop") stopped.push(row);
    else byRepo.get(row.repo).push(row);
  }
  const byName = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  const lines = [];
  for (const [repo, rows] of byRepo) {
    // While filtering, a repo with no match has nothing to say.
    if (filtering && !rows.length) continue;
    rows.sort(byName);
    const wants = rows.some(r => r.open || r.dot === "attn" || r.dot === "wait");
    const folded = filtering ? false : repo in folds ? !!folds[repo] : !wants;
    const dot = RAIL_URGENCY.find(d => rows.some(r => r.dot === d)) || "";
    lines.push({ repo, folded, running: rows.filter(r => r.state !== "unknown").length, dot, boxes: rows });
  }
  const byRepoName = (a, b) => (a.repo < b.repo ? -1 : a.repo > b.repo ? 1 : 0);
  const repoLines = [
    ...lines.filter(l => !l.folded).sort(byRepoName),
    ...lines.filter(l => l.folded).sort(byRepoName),
  ];
  stopped.sort(byName);
  const stoppedFolded = filtering ? false : RAIL_STOPPED in folds ? !!folds[RAIL_STOPPED] : true;
  return { repos: repoLines, stopped: { folded: stoppedFolded, boxes: stopped }, archived: [...away].sort() };
}

// What a folded repo's line says on its right. Nothing until the boxes have been read: the repos may
// come first, and a line with no box yet is not one with none running.
export function foldedNote(line, boxesRead) {
  if (!boxesRead) return "";
  const unknown = line.boxes.length - line.running;
  const said = line.running || !unknown ? [line.running ? `${line.running} running` : "none running"] : [];
  return [...said, ...(unknown ? [`${unknown} unknown`] : [])].join(", ");
}

// The names in the order the rail shows them, open lines only — what j/k and the palette walk.
export function railOrder(tree) {
  const out = [];
  for (const l of tree.repos) if (!l.folded) for (const b of l.boxes) out.push(b.name);
  if (!tree.stopped.folded) for (const b of tree.stopped.boxes) out.push(b.name);
  return out;
}
