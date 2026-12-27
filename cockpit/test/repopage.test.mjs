import { strict as assert } from "node:assert";
import { test } from "node:test";
import { groupOf, labelOf } from "../src/groups.mjs";
import { railDot } from "../src/rail.mjs";
import {
  REPO_SETTING_WHEN, repoArchive, repoArchiveAsk, repoWorking, repoBoxLoss, repoCi, repoCiBuilds, repoBoxRows, repoLocalIdentity, repoMove, repoMoveDay, repoMoveRestarted, repoMovedBack, repoRailNote, repoRemoval, repoRemoveArmed,
  repoStillOld, repoTracker,
} from "../src/repopage.mjs";
import { fmtGB, fmtGb } from "../src/sizes.mjs";

const fns = { groupOf, labelOf, railDot };
const BOXES = [
  { name: "acme-zed", repo: "acme", state: "stale", branch: "old" },
  { name: "acme-amber", repo: "acme", state: "working", branch: "docs/api", disk_mb: 5120, disk_limit_mb: 10240 },
  { name: "other-x", repo: "other", state: "working", branch: "main" },
  { name: "acme-bad", repo: "acme", state: "failed", branch: "" },
];

// Broken by: the filter on `repo` dropped (other-x is listed); the running-first sort dropped (the
// stopped acme-zed sorts first by name); a failed start counted as running.
// What would make it fail: the moment dropped, or said of a box with no figure.
test("a box's disk says when it was measured, and only when there is a figure", () => {
  const ways = { groupOf: () => "active", labelOf: s => s, railDot: () => "", stamp: (iso, short) => `${iso}/${short}` };
  const hint = b => repoBoxRows([{ name: "a", repo: "r", state: "working", ...b }], "r", ways)[0].diskHint;
  assert.equal(hint({ disk_mb: 5, disk_at: "T" }), "measured at T/true");
  assert.equal(hint({ disk_at: "T" }), "");
  assert.equal(hint({ disk_mb: 5 }), "");
});

test("a repo's page lists only its own boxes, running ones first, with branch and disk", () => {
  const rows = repoBoxRows(BOXES, "acme", fns);
  assert.deepEqual(rows.map(r => r.name), ["acme-amber", "acme-bad", "acme-zed"]);
  assert.deepEqual(rows.map(r => r.running), [true, false, false]);
  assert.equal(rows[0].disk, "5.0 / 10 GB");
  assert.equal(rows[0].branch, "docs/api");
  assert.equal(rows[1].label, "failed to start");
  assert.equal(rows[2].disk, "");
  // A box up with its agent gone quiet is running, as Stop reads it (SKEIN-2011).
  assert.equal(repoBoxRows([{ name: "acme-q", repo: "acme", state: "not-reporting" }], "acme", fns)[0].running, true);
});

// Broken by: the kinds' restart list returning every box, stopped ones included, or the base branch
// listing boxes it never reaches.
test("a setting read at start lists the running boxes still waiting on it, and the base branch lists none", () => {
  const rows = repoBoxRows(BOXES, "acme", fns);
  assert.deepEqual(repoStillOld(rows, "kinds"), ["acme-amber"]);
  assert.deepEqual(repoStillOld(rows, "base_branch"), []);
  for (const k of ["base_branch", "kinds", "identity"]) assert.ok(REPO_SETTING_WHEN[k], k);
  assert.match(REPO_SETTING_WHEN.base_branch, /next box/);
  assert.match(REPO_SETTING_WHEN.kinds, /next start/);
  // SKEIN-1800: the switch's note says when it takes effect and who chooses.
  assert.match(REPO_SETTING_WHEN.jobs_may_leave, /From the next job\. The agent chooses per job/);
});

// Broken by: a known-clean answer read as a loss, or an unknown answer read as safe.
test("each box's line says what it would lose, and an answer skein could not get is not read as nothing", () => {
  assert.equal(repoBoxLoss(undefined).tone, "asking");
  assert.deepEqual(repoBoxLoss({ known: true, commits: 0, changes: 0, stashes: 0 }),
    { tone: "none", says: "Everything is pushed. Nothing to lose.", loses: false });
  assert.deepEqual(repoBoxLoss({ known: true, commits: 0, changes: 0, stashes: 0, from: "nothing" }),
    { tone: "none", says: "It never started, so it holds nothing.", loses: false });
  const l = repoBoxLoss({ known: true, commits: 2, changes: 3, stashes: 1 });
  assert.equal(l.says, "2 commits not pushed · 3 changes not committed · 1 stash");
  assert.ok(l.loses);
  const u = repoBoxLoss({ known: false, why: "the box did not answer." });
  assert.ok(u.loses);
  assert.match(u.says, /the box did not answer\. Anything/);
});

// Broken by: the button worded without the count; the foot not counting losses; Push offered for a
// stopped box (there is no agent to ask) or for one with nothing to push.
test("Remove says what it deletes, counts the boxes that would lose work, and offers Push only where it can work", () => {
  const rows = repoBoxRows(BOXES, "acme", fns);
  const losses = {
    "acme-amber": { known: true, commits: 1, changes: 0, stashes: 0 },
    "acme-bad": { known: true, commits: 0, changes: 0, stashes: 0 },
    "acme-zed": { known: true, commits: 4, changes: 0, stashes: 0, from: "checkout" },
  };
  const r = repoRemoval("acme", rows, losses);
  assert.equal(r.says, "This deletes the 3 boxes of acme and their checkouts from this machine. The repo on GitHub is not touched.");
  assert.equal(r.button, "Remove acme and its 3 boxes");
  assert.equal(r.losing, 2);
  assert.match(r.foot, /^2 boxes above would lose work\. The button stays as it is/);
  assert.deepEqual(r.lines.map(l => l.push), [true, false, false]);
  const asking = repoRemoval("acme", rows, {});
  assert.match(asking.foot, /^Asking/);
  const none = repoRemoval("acme", [], {}, { github: false });
  // Before the boxes have been read it is not said to have none (SKEIN-2158).
  assert.match(repoRemoval("acme", [], {}, { boxesRead: false }).says, /^This deletes every box of acme .* still reading which boxes it has\./);
  assert.equal(none.button, "Remove acme");
  assert.match(none.says, /no boxes.*Its remote is not touched/);
});

// Broken by: arming on any text, or on a prefix of the name.
test("Remove is armed only by the repo's name typed", () => {
  assert.equal(repoRemoveArmed("acme", ""), false);
  assert.equal(repoRemoveArmed("acme", "acm"), false);
  assert.equal(repoRemoveArmed("acme", "acme2"), false);
  assert.equal(repoRemoveArmed("acme", " acme "), true);
  assert.equal(repoRemoveArmed("", ""), false);
});

// SKEIN-1657. Broken by: the running count taken from every row (a stopped or failed box counted
// as one Archive stops), an archived record still offered Archive, or the row not saying that
// nothing is deleted.
test("Archive says how many boxes it stops and that it keeps everything; an archived repo offers Unarchive", () => {
  const rows = repoBoxRows(BOXES, "acme", fns);
  const a = repoArchive({ id: "acme" }, rows);
  assert.equal(a.button, "Archive");
  assert.match(a.says, /^Stops its 1 running box and keeps everything/);
  assert.match(repoArchive({ id: "acme" }, []).says, /^Keeps everything/);
  const back = repoArchive({ id: "acme", archived: true }, rows);
  assert.equal(back.button, "Unarchive");
  assert.equal(back.archived, true);
  assert.match(back.says, /none can start/);
});

// Broken by: a box waiting on an answer mid-turn, or one whose agent is at rest with a heavy job
// running, not counted as working; another repo's box named; a question asked when nothing runs.
test("Archive names the boxes with work running before it stops them, and asks nothing otherwise", () => {
  const boxes = [...BOXES, { name: "acme-ask", repo: "acme", state: "needs-input" }, { name: "acme-job", repo: "acme", state: "waiting" }, { name: "acme-idle", repo: "acme", state: "waiting" }];
  const jobs = { jobs: [{ repo: "acme", box: "acme-job", state: "granted" }, { repo: "acme", box: "acme-idle", state: "waiting" }] };
  const working = repoWorking(boxes, jobs, "acme", groupOf);
  assert.deepEqual(working, ["acme-amber", "acme-ask", "acme-job"]);
  assert.equal(repoArchiveAsk(working), "acme-amber, acme-ask, acme-job have work running. Archiving stops them at once, and what runs is lost; files and conversations are kept.");
  assert.equal(repoArchiveAsk(repoWorking(boxes, null, "none", groupOf)), "");
});

// Broken by: a machine-only repo's Remove saying GitHub, or a remote, is not touched: it has
// neither, and what the owner needs to know is that its only copy stays (SKEIN-1660).
test("removing a repo that lives only on this machine says its master copy stays, and how to bring it back", () => {
  const r = repoRemoval("notes", [], {}, { github: false, machineOnly: true });
  assert.equal(r.says, "notes has no boxes, so this only stops skein listing it. Its master copy, with everything its boxes pushed, stays on this machine.");
  assert.match(r.kept, /Add a repo of the same name, on this machine only and empty, to bring it back with its history/);
  assert.match(repoRemoval("a", [], {}, { github: true }).says, /The repo on GitHub is not touched\.$/);
});

// Broken by: reading only kept when no identity is chosen (none reads as "read GitHub as"); the
// recorded identity dropped from the choices once it is gone (the select falls back to None); the
// in-full and reading-only sentences swapped.
test("a repo that lives only on this machine says what each identity choice gives its boxes", () => {
  const ids = [{ id: "work", name: "Work" }, { id: "bot", name: "" }];
  const none = repoLocalIdentity({ machine_only: true, identity_reads_only: true }, ids);
  assert.deepEqual([none.id, none.reads], ["", false]);
  assert.deepEqual(none.choices.map(c => c.label), ["Work", "bot"]);
  assert.match(none.says, /no GitHub token/);
  const full = repoLocalIdentity({ identity: "work" }, ids);
  assert.equal(full.reads, false);
  assert.match(full.says, /^Its boxes act as Work, as a GitHub repo's boxes would/);
  assert.match(full.says, /push to and open pull requests/);
  const reads = repoLocalIdentity({ identity: "work", identity_reads_only: true }, ids);
  assert.equal(reads.reads, true);
  assert.match(reads.says, /^Its boxes read GitHub as Work and commit as Work\. They cannot push/);
  const gone = repoLocalIdentity({ identity: "old" }, ids);
  assert.deepEqual(gone.choices.at(-1), { id: "old", label: "old (no longer one of yours)" });
  assert.match(gone.says, /no longer has old/);
  assert.ok(REPO_SETTING_WHEN.local_identity);
});

// Broken by: the options leaving out "Not tracked" or a connection not yet usable; the select set
// to anything but the repo's own choice; one sentence for every case (each match below); the
// project left out; the missing-project line absent when a connection has no project, or shown
// when there is a project or no connection.
test("a repo's work tracking offers every connection and says what its boxes would claim from", () => {
  const conns = [
    { id: "plane", label: "Plane", ready: true, repos: ["acme"] },
    { id: "half", label: "Half", ready: false, repos: [] },
  ];
  const on = repoTracker({ sync_connection: "plane", plane_project: "https://plane.example/w/projects/1/issues" }, conns);
  assert.equal(on.value, "plane");
  assert.deepEqual(on.options, [
    { value: "", label: "Not tracked" },
    { value: "plane", label: "Plane" },
    { value: "half", label: "Half (not usable yet)" },
  ]);
  assert.match(on.says, /^Its boxes claim work from Plane\. Each is wired up from Wire up/);
  assert.equal(on.project, "https://plane.example/w/projects/1/issues");
  assert.equal(on.projectSays, "");
  assert.equal(repoTracker({ sync_connection: "plane", plane_project: "" }, conns).projectSays,
    "Answers to this repo's items are not posted on them until a project is chosen.");
  const off = repoTracker({ sync_connection: "" }, conns);
  assert.equal(off.value, "");
  assert.match(off.says, /claim work from nowhere, unless one is given a connection of its own/);
  assert.equal(off.project, "");
  assert.equal(off.projectSays, "");
  assert.match(repoTracker({ sync_connection: "half" }, conns).says, /^Half is not usable yet: it needs both a gateway URL and a token/);
  assert.match(repoTracker({ sync_connection: "gone" }, conns).says, /no connection called gone any more/);
  assert.match(repoTracker({ sync_connection: "" }, []).says, /no connections yet\. Add one under Settings → Work tracking/);
  assert.ok(REPO_SETTING_WHEN.sync_connection && REPO_SETTING_WHEN.plane_project);
});

// Broken by: the day read in another order or off by a month, or an unreadable one said as a day.
test("a move's day reads as the day and the month's name", () => {
  assert.equal(repoMoveDay("2026-12-11T10:00:00Z"), " on 11 Dec");
  assert.equal(repoMoveDay("2026-01-03T00:00:00Z"), " on 3 Jan");
  assert.equal(repoMoveDay(""), "");
  assert.equal(repoMoveDay("2026-13-01"), "");
});

// Broken by: a repo in no move read as one; the arrival not carrying the server's code or the
// boxes it starts; a move not arrived offering Bring it back or Delete; an arrived one without the
// warning that both machines would work on it; any of them carrying a `skein` command to run
// instead, which nothing the person reaches can run.
test("a repo in a move reads as waiting here, moving, or moved, each with what it offers", () => {
  assert.equal(repoMove({ id: "acme" }), null);
  assert.equal(repoMove(null), null);

  const here = repoMove({ id: "acme", archived: true, arrival: { bundle: "0123456789abcdef99", start: ["acme-one"] }, arrival_code: "0123456789abcdef" });
  assert.equal(here.kind, "arrival");
  assert.equal(here.code, "0123456789abcdef");
  assert.equal(here.command, undefined);
  assert.match(here.startsSays, /starts acme-one, which was running there/);
  assert.match(repoMove({ id: "acme", arrival: { bundle: "x" }, arrival_code: "x" }).startsSays, /starts none/);

  const moving = { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z", bundle: "b", arrived: false };
  const going = repoMove({ id: "acme", archived: true, moving, moved_to: "mac-studio" });
  assert.equal(going.kind, "moving");
  assert.ok(!going.back && !going.del);
  assert.match(going.says, /moving to mac-studio on 11 Dec/);

  const gone = repoMove({ id: "acme", archived: true, moving: { ...moving, arrived: true }, moved_to: "mac-studio" });
  assert.equal(gone.kind, "moved");
  assert.equal(gone.title, "Moved to mac-studio on 11 Dec");
  assert.match(gone.back.says, /^skein cannot see mac-studio\. If acme runs there, both machines will work on it\./);
  // No `skein` line to run instead: there is no `skein` on the host or in a box (SKEIN-1939).
  assert.equal(gone.back.command, undefined);
  assert.equal(gone.del.command, undefined);
  assert.equal(gone.del.kept, "acme on mac-studio is not touched.");

  const byFile = repoMove({ id: "acme", moving: { to: { file: "/tmp/acme.skein" }, at: "", arrived: true }, moved_to: "the file /tmp/acme.skein" });
  assert.match(byFile.back.says, /^skein cannot see the machine the file went to\./);
});

// Broken by: a restart during a move left unsaid; what is said of one called off lost with the move;
// a move no restart touched saying anything new.
test("a repo whose move a restart touched says how it goes or how it ended", () => {
  const moving = { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z", stage: "send" };
  assert.equal(repoMoveRestarted({ id: "acme", moving: { ...moving, said: "x" } }), null);
  assert.equal(repoMoveRestarted({ id: "acme", move_ended: { said: "x" } }), null);
  assert.deepEqual(repoMoveRestarted({ id: "acme", moving: { ...moving, restarted: true, said: "it waits" } }), { says: "it waits", open: true });
  assert.match(repoMoveRestarted({ id: "acme", moving: { ...moving, restarted: true } }).says, /it goes on/);
  assert.deepEqual(repoMoveRestarted({ id: "acme", move_ended: { said: "called off", restarted: true } }), { says: "called off", open: false });
  const start = { ...moving, arrived: true, restarted: true, stage: "start" };
  assert.match(repoMove({ id: "acme", moving: start, moved_to: "mac-studio" }).says, /not known to run there yet/);
});

// Broken by: a move not arrived reading as a plain archive, which hides that Unarchive calls it off.
test("Unarchive on a repo moving away says it calls the move off", () => {
  const a = repoArchive({ id: "acme", archived: true, moving: { to: { machine: "m" }, arrived: false }, moved_to: "m" }, []);
  assert.equal(a.button, "Unarchive");
  assert.match(a.says, /calls the move off/);
});

// Broken by: every archived repo said as "archived"; a move not confirmed said as moved; the day left
// off a move that arrived.
test("the rail says where a repo in a move went", () => {
  const moving = { to: { machine: "mac-studio" }, at: "2026-12-11T10:00:00Z" };
  assert.equal(repoRailNote({ id: "acme", archived: true }), "archived");
  assert.equal(repoRailNote({ id: "acme", archived: true, moving, moved_to: "mac-studio" }), "moving to mac-studio");
  assert.equal(repoRailNote({ id: "acme", archived: true, moving: { ...moving, arrived: true }, moved_to: "mac-studio" }), "moved to mac-studio on 11 Dec");
  assert.equal(repoRailNote({ id: "acme", archived: true, arrival: { bundle: "ab" }, arrival_code: "ab" }), "waiting to start");
  const byFile = { to: { file: "/home/agent/.skein/moves/acme.sealed" }, at: "2026-12-11T10:00:00Z" };
  assert.equal(repoRailNote({ id: "acme", archived: true, moving: byFile, moved_to: "the file /home/agent/.skein/moves/acme.sealed" }), "moving by file");
  assert.equal(repoRailNote({ id: "acme", archived: true, moving: { ...byFile, arrived: true }, moved_to: "the file x" }), "moved by file on 11 Dec");
});

// SKEIN-1695. Broken by: `repoMovedBack` reading `moved_back` off a repo with a remote (the
// `other` record is listed); a deleted branch read as rewritten (`now` taken as present); the
// restore command not passed through ("" drawn).
test("a master copy that moved a branch backwards is said per branch, with the command and the accept", () => {
  const kept = "a".repeat(40), now = "b".repeat(40);
  const rec = {
    machine_only: true,
    moved_back: [
      { branch: "gone", kept, seen: "2026-12-12T09:00:00Z", restore: "git -C m push … '+aaa:refs/heads/gone'" },
      { branch: "main", kept, now, seen: "2026-12-12T09:00:00Z", restore: "git -C m push … '+aaa:refs/heads/main'" },
    ],
  };
  const [gone, main] = repoMovedBack(rec);
  assert.equal(gone.title, "gone was deleted from the master copy");
  assert.equal(gone.now, null);
  assert.equal(gone.button, "Accept the deletion");
  assert.match(gone.says, /on 12 Dec\. The mirror still has it at aaaaaaa/);
  assert.equal(gone.restore, rec.moved_back[0].restore);
  assert.equal(main.title, "main was rewritten in the master copy");
  assert.equal(main.now, now);
  assert.equal(main.button, "Accept the new history");
  assert.match(main.says, /at bbbbbbb, which does not contain aaaaaaa/);
  assert.match(main.acceptSays, /moves main to bbbbbbb/);
  assert.deepEqual(repoMovedBack({ machine_only: false, moved_back: rec.moved_back }), []);
  assert.deepEqual(repoMovedBack({ machine_only: true }), []);
  assert.deepEqual(repoMovedBack(null), []);
});

// Broken by: a line drawn for a repo whose CI is read (no `ci`), a grant invented for a 401 or
// dropped for a 403, or the server's words replaced (SKEIN-1920).
test("a repo's page says quietly that its CI is not watched, and how to grant Checks: read only when that is why", () => {
  assert.equal(repoCi({ id: "web" }), null);
  assert.equal(repoCi({ id: "web", ci: { says: "  " } }), null);
  assert.deepEqual(repoCi({ id: "web", ci: { status: 401, says: "Not watched: GitHub refuses $GH_TOKEN (GitHub said 401: Bad credentials).", grant: "" } }), {
    label: "not watched", says: "Not watched: GitHub refuses $GH_TOKEN (GitHub said 401: Bad credentials).", grant: "",
  });
  const checks = repoCi({ id: "web", ci: { status: 403, says: "Not watched: its token may not read check runs here.", grant: "If you want that alert, give that token Checks: read on GitHub." } });
  assert.equal(checks.grant, "If you want that alert, give that token Checks: read on GitHub.");
});

// SKEIN-1478. Broken by: the repo's own cap read as the fleet's or the other way round; folders over
// the cap not said to be; an unlimited fleet share read as covering them.
test("a repo's CI build folders say what they hold, and its cap says whose it is", () => {
  const fmt = { fmtBytes: fmtGB, fmtMib: fmtGb };
  const of = (declared, more = {}, usual = 10240) => repoCiBuilds({ default_cap_mib: usual, output: { declared, cap_mib: usual, dirs: [], bytes: 0, exempt: false, ...more } }, fmt);
  const none = of({ dirs: [] });
  assert.deepEqual([none.dirs, none.cap, none.placeholder], ["", "", "10.0G"]);
  assert.equal(none.holds, "None set: a CI build counts against the box it is in.");
  assert.equal(none.capSays, "10.0G, from the fleet's Per-box disk share, in Settings → Fleet.");
  const dirs = [{ box: "web-ci", shown: "~/.cache/ci", bytes: 3 * 1024 ** 3 }];
  const own = of({ dirs: [".cache/ci", ".cache/b"], cap: "2g" }, { cap_mib: 2048, dirs, bytes: 3 * 1024 ** 3 });
  assert.equal(own.dirs, ".cache/ci\n.cache/b");
  assert.match(own.capSays, /^2\.0G, set here for this repo\./);
  assert.equal(own.holds, "They hold 3.0G now, which is over the size below: ~/.cache/ci in web-ci 3.0G.");
  assert.doesNotMatch(of({ dirs: [".cache/ci"] }, { dirs, bytes: 3 * 1024 ** 3, exempt: true }).holds, /over/);
  assert.match(of({ dirs: [".cache/ci"] }, { cap_mib: null, dirs }, null).capSays, /^No size is set/);
  assert.equal(repoCiBuilds(null, fmt), null);
  assert.equal(repoCiBuilds({}, fmt), null);
});
