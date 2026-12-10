// A repo's page at /next (SKEIN-1604, screen 4; its Remove is screen 11): which of the fleet's
// boxes are this repo's, when each of its settings takes effect, and what removing it would lose.
// Pure: the page (src/web/next/repo.js) asks the routes and draws what these say.

// The rows of the repo's box table: every box whose `repo` is this one, running ones first, then by
// name. `running` is the box Stop would stop (`boxCanStop`'s rule): not stopped and not a failed
// start, which is also the box a setting read at start is still waiting on.
export function repoBoxRows(boxes, id, { groupOf, labelOf, railDot }) {
  const gib = mb => (mb / 1024).toFixed(mb >= 10240 ? 0 : 1);
  return (boxes || [])
    .filter(b => b && b.repo === id)
    .map(b => {
      const state = b.state || "";
      const running = state !== "failed" && groupOf(state) !== "stale";
      const disk = b.disk_mb == null ? ""
        : b.disk_limit_mb ? `${gib(b.disk_mb)} / ${gib(b.disk_limit_mb)} GB` : `${gib(b.disk_mb)} GB`;
      return {
        name: b.name,
        dot: railDot(state, groupOf),
        label: state === "failed" ? "failed to start" : labelOf(state),
        branch: b.branch || "",
        running,
        disk,
      };
    })
    .sort((a, b) => (a.running === b.running ? (a.name < b.name ? -1 : a.name > b.name ? 1 : 0) : a.running ? -1 : 1));
}

// When each of the repo's settings takes effect, from the code that reads it: the base branch is
// read by the clone a new box is made with (`Repo::base_branch`, `fleet::clone_script`); the kinds at
// each box's start (`Repo::kinds`, read at launch); the identity by what chooses a token for the
// repo's boxes on the server's token tick (`gitgate::refresh_tokens`, through `mint_token_from`) and
// by the committer a box is started with (`identity_committer`).
export const REPO_SETTING_WHEN = {
  base_branch: "From the next box. A box already made keeps the branch it was made on.",
  kinds: "From each box's next start. A running box keeps the caches it started with until it is restarted.",
  identity: "Its boxes push as it from skein's next token refresh, and commit as it from their next start.",
};

// The running boxes a just-saved setting has not reached yet, for the restart line under it. Only a
// setting read at a box's start leaves anything waiting: the base branch never reaches a box that
// already exists, so nothing is listed for it.
export function repoStillOld(rows, key) {
  if (key !== "kinds") return [];
  return (rows || []).filter(r => r.running).map(r => r.name);
}

const repoCount = (n, one, many) => `${n} ${n === 1 ? one : many}`;

// What removing box `name` would lose, in one line, from `GET /api/boxes/<name>/unpushed` (`u`);
// `undefined` while it is being asked.
export function repoBoxLoss(u) {
  if (u === undefined) return { tone: "asking", says: "asking what it has not pushed…", loses: false };
  if (!u || u.known !== true) {
    const why = String((u && u.why) || "").trim().replace(/\.$/, "") || "it did not answer";
    return { tone: "unknown", says: `Could not tell what it would lose: ${why}. Anything in it no remote has goes with it.`, loses: true };
  }
  const lost = [
    u.commits ? `${repoCount(u.commits, "commit", "commits")} not pushed` : "",
    u.changes ? `${repoCount(u.changes, "change", "changes")} not committed` : "",
    u.stashes ? repoCount(u.stashes, "stash", "stashes") : "",
  ].filter(Boolean);
  if (!lost.length) return { tone: "none", says: "Everything is pushed. Nothing to lose.", loses: false };
  return { tone: "loss", says: lost.join(" · "), loses: true };
}

// The whole of Remove before it is pressed: what it does, each box with what it would lose, how
// many would lose something, and the button's words. The button is never withheld for a loss: the
// typed name is what arms it, and this only tells (the owner's "inform and offer, never perform").
// `losses` maps a box's name to its unpushed answer; a box not in it is still being asked.
export function repoRemoval(id, rows, losses = {}, { github = true, machineOnly = false } = {}) {
  const n = (rows || []).length;
  // A repo that lives only on this machine has no remote to leave untouched (SKEIN-1660): what
  // stays is its master copy, the only copy of what its boxes pushed.
  const where = machineOnly ? "Its master copy, with everything its boxes pushed, stays on this machine."
    : github ? "The repo on GitHub is not touched." : "Its remote is not touched.";
  const says = n
    ? `This deletes the ${repoCount(n, "box", "boxes")} of ${id} and their checkouts from this machine. ${where}`
    : `${id} has no boxes, so this only stops skein listing it. ${where}`;
  const lines = (rows || []).map(r => {
    const l = repoBoxLoss(losses[r.name]);
    return { name: r.name, branch: r.branch, ...l, push: l.loses && l.tone !== "unknown" && r.running };
  });
  const losing = lines.filter(l => l.loses).length;
  const asking = lines.some(l => l.tone === "asking");
  const foot = asking ? "Asking each box what it has not pushed…"
    : losing ? `${repoCount(losing, "box", "boxes")} above would lose work. The button stays as it is; this only tells you.`
    : n ? "Nothing in them would be lost but the boxes." : "";
  return {
    says, lines, losing, foot,
    kept: machineOnly ? "Its master copy and shared store stay on disk. Add a repo of the same name, on this machine only and empty, to bring it back with its history."
      : "Its mirror and shared store stay on disk; skein stops reading them.",
    button: n ? `Remove ${id} and its ${repoCount(n, "box", "boxes")}` : `Remove ${id}`,
  };
}

// Whether what was typed is the repo's id: Remove is armed by that and nothing else, as the server
// checks it (`removal_refused`), spaces around it forgiven as there.
export function repoRemoveArmed(id, typed) {
  return !!id && String(typed || "").trim() === id;
}

// Archive's row on the page (SKEIN-1657), from the repo's record and its box rows: what it does
// before it is pressed, and once archived, how to bring the repo back. The safe step beside Remove,
// so it deletes nothing and says so; `running` is how many boxes it would stop.
export function repoArchive(rec, rows) {
  const running = (rows || []).filter(r => r.running).length;
  if (rec && rec.archived) {
    return {
      archived: true,
      button: "Unarchive",
      says: "Archived: its boxes are stopped and none can start. Unarchive lets them start again; it starts none.",
    };
  }
  const stops = running ? `Stops its ${repoCount(running, "running box", "running boxes")} and keeps` : "Keeps";
  return {
    archived: false,
    button: "Archive",
    says: `${stops} everything: boxes, branches, conversations, mirror and store. No box starts until it is unarchived.`,
  };
}
