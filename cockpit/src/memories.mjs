// A repo's memory files (SKEIN-1648): what the list shows, what each step of a file's
// history says, what a delete would cost, and whether an answer is still about what is on screen.
// Pure: the page (src/web/next/memories.js) asks the routes and draws what these say. skein does
// not own the format of a memory, so nothing here reads inside a file; the one name it knows is the
// index the engine keeps beside them.
export const MEMORY_INDEX = "MEMORY.md";

// A file's size in the unit a person would say it in.
export function memoryBytes(n) {
  if (!(n >= 0)) return "";
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(n < 10240 ? 1 : 0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

// The rows of the list: the index first, since it is what an agent reads first, then every other
// file by name, then the deleted ones that can still be put back. `sel` marks the one open.
export function memoryRows(listing, sel = "") {
  const files = [...((listing && listing.files) || [])].sort((a, b) =>
    (a.name === MEMORY_INDEX) !== (b.name === MEMORY_INDEX) ? (a.name === MEMORY_INDEX ? -1 : 1)
      : a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  const rows = files.map(f => ({
    name: f.name,
    size: memoryBytes(f.bytes),
    modified: f.modified || "",
    note: f.name === MEMORY_INDEX ? "the index" : f.indexed ? "" : "not in the index",
    deleted: false,
    on: f.name === sel,
  }));
  for (const name of (listing && listing.deleted) || []) {
    rows.push({ name, size: "", modified: "", note: "deleted", deleted: true, on: name === sel });
  }
  return rows;
}

// Is this answer about the repo, and the file, the page is showing now? A late answer for a repo
// or a file the owner has left is dropped rather than drawn: one repo's memory is never shown
// under another's name.
export function memoryIsFor(answer, repo, name) {
  if (!answer || !repo || answer.repo !== repo) return false;
  return name == null || answer.name === name;
}

// What one step of a file's history says. `by` is who it is from: `owner` is the cockpit, `outside`
// is anything else that wrote the directory (a box's agent, a person at a shell), which skein
// commits when it next looks, and `start` is what was there when the history began.
export function memoryStepSays(step) {
  const by = step && step.by, change = step && step.change;
  if (by === "start") return "Here when skein began keeping history";
  if (by === "owner") {
    return change === "deleted" ? "You deleted it here" : change === "added" ? "You put it back here" : "You edited it here";
  }
  return change === "deleted" ? "Deleted outside the cockpit, by an agent or at a shell"
    : change === "added" ? "Written outside the cockpit, by an agent or at a shell"
      : "Changed outside the cockpit, by an agent or at a shell";
}

// What deleting a file costs, said before it is deleted. `entry` is its row in the listing.
export function memoryDeleteSays(repo, entry) {
  const name = entry && entry.name;
  const lines = [`Every box of ${repo} stops seeing ${name} at once. Its history is kept, and it can be put back from this page.`];
  if (name === MEMORY_INDEX) {
    lines.push(`This is the index ${repo}'s agents read first: without it they are not told the other files exist.`);
  } else if (entry && entry.indexed) {
    lines.push(`${MEMORY_INDEX} still names it. Edit ${MEMORY_INDEX} too, or an agent will be pointed at a file that is gone.`);
  }
  return lines;
}

// Whether the text in the editor differs from what was read, so Save is offered only for a change
// and leaving does not drop one silently.
export function memoryChanged(read, typed) {
  return typeof read === "string" && typeof typed === "string" && read !== typed;
}

// Which repo's Memory page the rail's Memory entry opens: the one open there last, else the repo of
// the box on screen, else the first by name, so the rules for every box, shown on any repo's page,
// are one click from anywhere. "" with no repo, when there is no page to open.
export function memoryRailRepo(repos, last = "", boxRepo = "") {
  const list = (Array.isArray(repos) ? repos : []).filter(Boolean);
  if (last && list.includes(last)) return last;
  if (boxRepo && list.includes(boxRepo)) return boxRepo;
  return [...list].sort()[0] || "";
}
