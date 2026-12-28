// A repo's page (SKEIN-1604, screen 4; its Remove is screen 11): which of the fleet's
// boxes are this repo's, when each of its settings takes effect, and what removing it would lose.
// Pure: the page (src/web/next/repo.js) asks the routes and draws what these say.

// The rows of the repo's box table: every box whose `repo` is this one, running ones first, then by
// name. `running` is the box Stop would stop (`boxCanStop`'s rule, cockpit/src/boxview.mjs): not
// stopped, not `unknown` and not a failed start, and a box up with its agent gone quiet counts (SKEIN-2011), which
// is also the box a setting read at start is still waiting on. `stamp` is ago.mjs's `localStamp`, for
// when a box's disk was measured (`disk_at`).
export function repoBoxRows(boxes, id, { groupOf, labelOf, railDot, stamp }) {
  const gib = mb => (mb / 1024).toFixed(mb >= 10240 ? 0 : 1);
  return (boxes || [])
    .filter(b => b && b.repo === id)
    .map(b => {
      const state = b.state || "";
      const running = state === "not-reporting" || (state !== "failed" && !["stale", "unknown"].includes(groupOf(state)));
      const disk = b.disk_mb == null ? ""
        : b.disk_limit_mb ? `${gib(b.disk_mb)} / ${gib(b.disk_limit_mb)} GB` : `${gib(b.disk_mb)} GB`;
      return {
        name: b.name,
        dot: railDot(state, groupOf),
        label: labelOf(state),
        branch: b.branch || "",
        running,
        disk,
        diskHint: disk && stamp && b.disk_at ? `measured at ${stamp(b.disk_at, true)}` : "",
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
  identity: "A change reaches its boxes' GitHub tokens at skein's next token refresh, and who they commit as at each box's next start.",
  local_identity: "Its boxes' GitHub tokens change at skein's next token refresh, and who they commit as at each box's next start.",
  // Both read when a box is wired up (`tracking::sync_provision_box`, through `connection_for_box`
  // and the repo's `plane_project`). A change of connection also revokes, at once, the token each
  // box that follows the repo holds from the old one (`tracking::retire_tokens_for_repo_change`,
  // SKEIN-1753); a change of project revokes nothing.
  sync_connection: "From each box's next wiring. A box already wired has its old token revoked at once, and claims no work until it is wired up again. A box with a connection of its own keeps it.",
  plane_project: "From each box's next wiring: a box's tracker token is bound to the project when it is minted.",
  // Read when a job is sent (`remotejob::send`, SKEIN-1800): the next `skein-job run --on`.
  jobs_may_leave: "From the next job. The agent chooses per job, with skein-job run --on <machine>; off, such a job runs here and says why.",
  // Both read as skein measures the disk (`fleet::cibuild::charge_ci_builds`).
  ci_dirs: "Folders in a box's home where this repo's CI keeps its builds, one on each line. What is in them counts against the repo instead of the box, up to the size below, from the next time skein measures the disk.",
  ci_cap: "The most those folders may hold in all of the repo's boxes together. Past it, each box is charged for its part of the rest.",
};

// The repo's CI build folders and their size cap, from `GET /api/repos/<id>/ci-builds`: what each
// field holds, the cap in force and whether it is the repo's own or the fleet's default, and what
// the folders hold now. `null` for an answer that is not one. `fmtBytes` and `fmtMib` are sizes.mjs's.
export function repoCiBuilds(answer, { fmtBytes, fmtMib }) {
  const out = answer && answer.output;
  if (!out || !out.declared) return null;
  const dirs = Array.isArray(out.declared.dirs) ? out.declared.dirs : [];
  const cap = out.declared.cap || "";
  const usual = answer.default_cap_mib;
  const from = "the fleet's Per-box disk share, in Settings → Fleet";
  const capSays = cap
    ? `${fmtMib(out.cap_mib || 0)}, set here for this repo. Empty it to use ${from}.`
    : usual ? `${fmtMib(usual)}, from ${from}.`
      : `No size is set here or as ${from}, so every folder still counts against its box.`;
  const found = Array.isArray(out.dirs) ? out.dirs : [];
  const over = !out.exempt && out.cap_mib && found.length ? ", which is over the size below" : "";
  const holds = !dirs.length ? "None set: a CI build counts against the box it is in."
    : !found.length ? "No box has any of them now."
      : `They hold ${fmtBytes(out.bytes)} now${over}: ${found.map(d => `${d.shown} in ${d.box} ${fmtBytes(d.bytes)}`).join(", ")}.`;
  return { dirs: dirs.join("\n"), cap, placeholder: usual ? fmtMib(usual) : "no limit", capSays, holds };
}

// The repo's work tracking (SKEIN-1723): which connection its boxes claim work through, from
// `Repo::sync_connection` and `GET /api/sync`'s connections, and the Plane project their tokens
// bind to, with a line under it when a connection is chosen and no project is. A box can choose its
// own connection in its settings, which outranks this one.
export function repoTracker(rec, connections) {
  const conns = connections || [];
  const value = (rec && rec.sync_connection) || "";
  const options = [{ value: "", label: "Not tracked" },
    ...conns.map(c => ({ value: c.id, label: c.ready ? c.label || c.id : `${c.label || c.id} (not usable yet)` }))];
  const c = conns.find(x => x.id === value);
  const says = !conns.length
    ? "There are no connections yet. Add one under Settings → Work tracking."
    : !value
      ? "Its boxes claim work from nowhere, unless one is given a connection of its own in its settings."
      : !c
        ? `skein has no connection called ${value} any more, so its boxes claim work from nowhere.`
        : !c.ready
          ? `${c.label || c.id} is not usable yet: it needs both a gateway URL and a token, under Settings → Work tracking.`
          : `Its boxes claim work from ${c.label || c.id}. Each is wired up from Wire up in its own settings.`;
  const project = (rec && rec.plane_project) || "";
  // An answer given in the Inbox is posted on its item in this project (`tracking::comment_on_item`,
  // which refuses without one), so a connection with no project posts none of them.
  const projectSays = value && !project.trim()
    ? "Answers to this repo's items are not posted on them until a project is chosen."
    : "";
  return { value, options, says, project, projectSays };
}

// A repo that lives only on this machine and the GitHub identity the owner gave it (SKEIN-1605):
// none, one in full, or one for reading only (`Repo::identity` and `Repo::identity_reads_only`,
// chosen on its page and given to its boxes by `gitgate::refresh_tokens` and `grant_identity`).
// `ids` is `GET /api/fleet/git-grants`'s `identities`. What the page draws: the identity chosen
// ("" for none), whether it is for reading only, the choices, and what the choice gives its boxes.
export function repoLocalIdentity(rec, ids) {
  const choices = (ids || []).map(i => ({ id: i.id, label: (i.name || "").trim() || i.id }));
  const id = (rec && rec.identity) || "";
  const known = choices.find(c => c.id === id);
  // One recorded and since removed is still listed, so the select does not read as none.
  if (id && !known) choices.push({ id, label: `${id} (no longer one of yours)` });
  const name = known ? known.label : id;
  const reads = !!id && !!(rec && rec.identity_reads_only);
  const says = !id
    ? "Its boxes get no GitHub token and act as no GitHub identity."
    : !known
      ? `skein no longer has ${id}, so its boxes get no GitHub token until another is chosen.`
      : reads
        ? `Its boxes read GitHub as ${name} and commit as ${name}. They cannot push to GitHub or open pull requests there: the Inbox turns down their asks to, and says why.`
        : `Its boxes act as ${name}, as a GitHub repo's boxes would: they read what ${name} can, commit as ${name}, and can push to and open pull requests on a repo of ${name}'s once the Inbox grants it.`;
  return { id, reads, choices, says };
}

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
  if (u.from === "nothing") return { tone: "none", says: "It never started, so it holds nothing.", loses: false };
  if (u.from === "kept") return { tone: "none", says: `It never started. The folder ${u.folder} is left as it is.`, loses: false };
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
export function repoRemoval(id, rows, losses = {}, { github = true, machineOnly = false, boxesRead = true } = {}) {
  const n = (rows || []).length;
  // A repo that lives only on this machine has no remote to leave untouched (SKEIN-1660): what
  // stays is its master copy, the only copy of what its boxes pushed.
  const where = machineOnly ? "Its master copy, with everything its boxes pushed, stays on this machine."
    : github ? "The repo on GitHub is not touched." : "Its remote is not touched.";
  const says = n
    ? `This deletes the ${repoCount(n, "box", "boxes")} of ${id} and their checkouts from this machine. ${where}`
    : !boxesRead ? `This deletes every box of ${id} and its checkout from this machine. skein is still reading which boxes it has. ${where}`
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

// Repo `id`'s boxes with work running, from the box list and `GET /api/fleet/jobs`: mid-turn, waiting
// on an answer in the middle of a turn, or with a heavy job running. Archive names them before it
// stops them.
export function repoWorking(boxes, jobs, id, groupOf) {
  const running = (jobs && Array.isArray(jobs.jobs) ? jobs.jobs : []).filter(j => j && j.repo === id && j.state === "granted").map(j => j.box);
  return (Array.isArray(boxes) ? boxes : [])
    .filter(b => b && b.repo === id && (["working", "attn"].includes(groupOf(b.state)) || running.includes(b.name)))
    .map(b => b.name)
    .sort();
}

// What Archive asks first, given those boxes; "" when nothing is running, and it asks nothing.
export function repoArchiveAsk(working) {
  if (!working.length) return "";
  return `${working.join(", ")} ${working.length === 1 ? "has" : "have"} work running. Archiving stops ${working.length === 1 ? "it" : "them"} at once, and what runs is lost; files and conversations are kept.`;
}

// Archive's row on the page (SKEIN-1657), from the repo's record and its box rows: what it does
// before it is pressed, and once archived, how to bring the repo back. The safe step beside Remove,
// so it deletes nothing and says so; `running` is how many boxes it would stop.
export function repoArchive(rec, rows) {
  const running = (rows || []).filter(r => r.running).length;
  // Archived for a move that has not arrived: unarchiving is how the move is called off
  // (`set_archived`), and the copy on the other machine then never starts.
  if (rec && rec.archived && rec.moving && !rec.moving.arrived) {
    const to = rec.moved_to || "the other machine";
    return {
      archived: true,
      button: "Unarchive",
      says: `Archived for its move to ${to}. Unarchive calls the move off: its boxes may start here again, and the copy on ${to} is never started.`,
    };
  }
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

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// The day a move began, as "on 11 Dec", from its RFC 3339 `at`; "" when it cannot be read.
export function repoMoveDay(at) {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(String(at || ""));
  if (!m || +m[2] < 1 || +m[2] > 12) return "";
  return ` on ${+m[3]} ${MONTHS[+m[2] - 1]}`;
}

// A repo in a move (`docs/designs/move-a-repo.md` §6, "Never running on both"), from its record as
// `GET /api/repos` gives it: `moving` on the machine it left, `arrival` on the machine it reached,
// with `moved_to` and `arrival_code` the server's words for them (`move_to_text`, `arrival_code`).
// `null` for a repo in no move. Otherwise `{ kind, ... }`:
//
//   * `arrival`: moved here and waiting for the machine it left to record that; `code` is what to
//     give that machine, and `starts` the boxes the answer starts.
//   * `moving`: leaving for `to`, not yet confirmed there; the code the import there ends with
//     records it.
//   * `moved`: confirmed on `to`. The copy here comes back (`back`) or goes (`del`) only by the
//     repo's name typed again; each says its cost. Neither carries a `skein` command to run
//     instead: there is no `skein` on the host or in a box shell, so the line was one nobody
//     reading the page could run (SKEIN-1939).
//
// Taking over is never automatic, so Bring it back here is always the confirm-in-words case:
// the machine it went to cannot be asked yet (SKEIN-1749).
export function repoMove(rec) {
  if (!rec || !rec.id) return null;
  const id = rec.id;
  if (rec.arrival) {
    const code = rec.arrival_code || "";
    const starts = rec.arrival.start || [];
    return {
      kind: "arrival",
      title: "Moved here, waiting to start",
      code,
      starts,
      says: `${id} was moved here and checked. Nothing of it starts until the machine it came from records the move, so that machine can no longer call it off and run it there.`,
      startsSays: starts.length
        ? `The answer starts ${starts.join(", ")}, which ${starts.length === 1 ? "was" : "were"} running there when the move began. The rest stay stopped.`
        : "No box of it was running when the move began, so the answer starts none.",
      button: "Start it here",
    };
  }
  const m = rec.moving;
  if (!m) return null;
  const to = rec.moved_to || "the other machine";
  const day = repoMoveDay(m.at);
  if (!m.arrived) {
    return {
      kind: "moving",
      title: `Moving to ${to}`,
      to,
      says: `${id} is moving to ${to}${day}. Its boxes here are stopped and none can start. When the import on ${to} ends, it shows a code: type it here, and this machine records the move and answers with the code that starts it there.`,
      button: "Record the arrival",
    };
  }
  // Where it went, as "skein cannot see …" says it: a file reaches a machine nobody named.
  const where = m.to && m.to.machine ? m.to.machine : "the machine the file went to";
  return {
    kind: "moved",
    title: `Moved to ${to}${day}`,
    to,
    says: m.restarted && m.stage === "start"
      ? `${id} is on ${to}, and is not known to run there yet. The copy here is switched off, and nothing of it starts.`
      : `${id} runs on ${to} now. The copy here is switched off, and nothing of it starts.`,
    again: `Lost the code that starts it on ${to}? Type the import's code again and the same answer is shown.`,
    back: {
      button: "Bring it back here",
      says: `skein cannot see ${where}. If ${id} runs there, both machines will work on it. What was done there since the move${day} is not here.`,
      safe: "Its boxes here come back stopped. Moving it back from there brings its work with it.",
      go: `Bring ${id} back here`,
    },
    del: {
      button: "Delete the copy here",
      says: `Deleting the copy of ${id} left here removes, for good:`,
      kept: `${id} on ${to} is not touched.`,
      go: `Delete the copy of ${id}`,
    },
  };
}

// What a restart of skein during a repo's move left (SKEIN-2115), from its record: `{ says, open }`,
// `open` when its steps are still to be seen; `null` when no restart touched it.
export function repoMoveRestarted(rec) {
  const m = rec && rec.moving;
  if (m && m.restarted) {
    return { says: m.said || "skein restarted during this move, and it goes on.", open: m.stage !== "done" };
  }
  const ended = !m && rec && rec.move_ended;
  return ended && ended.restarted ? { says: ended.said, open: false } : null;
}

// What the rail's line of archived repos says after a repo's name (SKEIN-1778): where a moved repo
// went, from `repoMove`, as the design's "synapse · moved to mac-studio on 11 Dec"; "archived" for one
// archived by hand.
export function repoRailNote(rec) {
  const mv = repoMove(rec);
  if (!mv) return "archived";
  if (mv.kind === "arrival") return "waiting to start";
  // A file's path is too long for the rail, and says nothing of where the repo runs.
  const to = rec.moving.to && rec.moving.to.file ? "by file" : `to ${mv.to}`;
  if (mv.kind === "moving") return `moving ${to}`;
  return `moved ${to}${repoMoveDay(rec.moving.at)}`;
}

// A repo that lives only on this machine whose master copy moved a branch backwards (SKEIN-1695):
// rewritten there, so its tip no longer contains the one the mirror had, or deleted. The mirror
// keeps the old tip, and `moved_back` is the server's record of each such branch
// (`repos::moved_back_view`), with `restore`, the command that puts the old tip back. `[]` for a
// repo with none. Each entry is what the page draws for one branch: what happened, what is kept,
// the command, and the accept button with what it does.
export function repoMovedBack(rec) {
  const list = (rec && rec.machine_only && Array.isArray(rec.moved_back)) ? rec.moved_back : [];
  const short = sha => String(sha || "").slice(0, 7);
  return list.filter(m => m && m.branch && m.kept).map(m => {
    const b = m.branch;
    const day = repoMoveDay(m.seen);
    const deleted = !m.now;
    return {
      branch: b,
      now: m.now || null,
      title: deleted ? `${b} was deleted from the master copy` : `${b} was rewritten in the master copy`,
      says: deleted
        ? `skein found ${b} gone from the master copy${day}. The mirror still has it at ${short(m.kept)}, and new boxes are still made from that.`
        : `skein found ${b} in the master copy${day} at ${short(m.now)}, which does not contain ${short(m.kept)}, the tip skein had before. The mirror keeps ${b} at ${short(m.kept)}, and new boxes are still made from that.`,
      restoreSays: deleted
        ? `To put ${b} back in the master copy at its old tip, run this on the fleet, then press Check again:`
        : `To put ${b} back in the master copy at its old tip, run this on the fleet, then press Check again. It replaces the new history there, which is then only in the boxes that have it:`,
      restore: m.restore || "",
      button: deleted ? "Accept the deletion" : "Accept the new history",
      acceptSays: deleted
        ? `Or accept it: the mirror drops ${b}, and ${short(m.kept)} is no longer kept.`
        : `Or accept it: the mirror moves ${b} to ${short(m.now)}, and ${short(m.kept)} is no longer kept.`,
    };
  });
}

// Its CI, when skein cannot read it (SKEIN-1920): `GET /api/repos`'s `ci`, from `ci::not_watched`.
// Quiet, because reading CI is optional and only the red-branch alert uses it: `null` for a repo
// whose CI is read (or that has no GitHub remote), else what it says and, for a token that may not
// read check runs, how to let it. Never a fault and never an Inbox row.
export function repoCi(rec) {
  const ci = rec && rec.ci;
  if (!ci || typeof ci !== "object" || !String(ci.says || "").trim()) return null;
  return { label: "not watched", says: String(ci.says).trim(), grant: String(ci.grant || "").trim() };
}
