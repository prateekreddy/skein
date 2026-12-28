// A box's view (SKEIN-1593): its header line, its tabs and the paths its Files tab walks.
//
// Plan 1.7 and the agreed screen 2 (a box). Leaf functions only, like
// every module here: `groupOf`, `labelOf` and `railDot` are the caller's to pass, so the header and
// the rail read a state with one definition of it.

// The tabs, in the drawn order.
export const BOX_PANES = [
  { key: "agent", label: "Agent" },
  { key: "shell", label: "Shell" },
  { key: "files", label: "Files" },
  { key: "transcript", label: "Transcript" },
  { key: "rules", label: "Rules" },
];

// A remembered tab that is still a tab, else the Agent.
export function boxPane(saved) {
  return BOX_PANES.some(p => p.key === saved) ? saved : "agent";
}

// How long ago an RFC 3339 moment was, in the board's words; "" for no moment or a bad one.
function boxSince(iso, now) {
  const t = Date.parse(iso || "");
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.floor((now - t) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  if (s < 86400) return `${Math.floor(s / 3600)} h`;
  return `${Math.floor(s / 86400)} d`;
}

// What the board says of a box in one of the states the engine gives that the rail's groups do not
// say enough of (`starting`, `failed`, `compacting`, `not-reporting`, SKEIN-1629, and
// `agent-starting` and `not-started`, SKEIN-2005), or null for any other state. One definition,
// read by the box's header, the rail and the Fleet page alike, so the three never disagree, and
// none of them folds one of these into "stale" (which reads as a stopped box).
//
// `box` is an `/api/boxes` row: `state`, and for these states `failure` (why the last start failed),
// `start` (`{ step, doing, number, of, now?, what_to_do? }`: where a start is, or where a failed one
// stopped and what to do; null before the first step), `engine_seen` (when the box's engine last
// beat), `agent_started` (when an agent that has not reached its first hook started) and
// `headline` (what a box whose agent has not started waits on). `now` is milliseconds since the
// epoch. Each answer is
//   word    the state in words;           tone    its colour ("work" | "wait" | "attn" | "dim");
//   detail  the line under the header;    step    where the start is or stopped, "" when unknown;
//   todo    a failed start's what to do;  note    the rail's few words;
//   doing   the Fleet page's "Doing now"; group   where the Fleet page sorts it.
export function boxEngineState(box, now) {
  const state = (box && box.state) || "";
  const st = box && box.start && typeof box.start === "object" && box.start.number > 0 ? box.start : null;
  const at = st ? `step ${st.number} of ${st.of}` : "";
  if (state === "starting") {
    // `now` is what the step is doing this moment, in the script's own words (SKEIN-409): the
    // provisioning and fleet steps take minutes, and the step's name alone reads as a hang.
    const now = st && typeof st.now === "string" ? st.now.trim() : "";
    const step = st ? `Step ${st.number} of ${st.of}: ${st.doing || st.step}${now ? ` — ${now}` : ""}` : "";
    return {
      word: "starting", tone: "work", detail: "", step, todo: "",
      note: at || "starting", doing: step || "Starting", group: "working",
    };
  }
  if (state === "failed") {
    const why = String((box && box.failure) || "").trim();
    return {
      word: "failed to start", tone: "attn",
      detail: why || "skein kept no reason. Its Shell tab may say more.",
      step: st ? `Stopped at step ${st.number} of ${st.of}: ${st.doing || st.step}` : "",
      todo: String((st && st.what_to_do) || "").trim(),
      note: "failed", doing: why || "Failed to start", group: "error",
    };
  }
  if (state === "compacting") {
    return {
      word: "compacting", tone: "work",
      detail: "Its conversation is being summarised. It answers again when that is done.",
      step: "", todo: "", note: "compacting", doing: "", group: "working",
    };
  }
  if (state === "agent-starting") {
    // Its agent started under a minute ago and has not reached its first hook yet: a start, said
    // with how long it has taken so far when the row says when it began (`agent_started`).
    const took = boxSince(box && box.agent_started, now);
    const said = took ? `Its agent is starting: ${took} so far.` : "Its agent is starting.";
    return {
      word: "starting", tone: "work", detail: said, step: "", todo: "",
      note: took ? `starting ${took}` : "starting", doing: said, group: "working",
    };
  }
  if (state === "not-started") {
    // Its agent started and nothing has come from it since: held at a screen before its session.
    // The row's headline says which, when skein can tell, and the step (`board::not_started_line`).
    const said = String((box && box.headline) || "").trim()
      || "Its agent has not started. Open its terminal to see what it is showing.";
    return {
      word: "not started", tone: "wait", detail: said, step: "", todo: "",
      note: "not started", doing: said, group: "attn",
    };
  }
  if (state === "not-reporting") {
    const quiet = boxSince(box && box.engine_seen, now);
    return {
      word: "not reporting", tone: "dim",
      detail: quiet
        ? `Its agent last reported ${quiet} ago. The box is up, but skein cannot tell what it is doing.`
        : "Its agent has not reported. The box is up, but skein cannot tell what it is doing.",
      step: "", todo: "",
      note: quiet ? `quiet ${quiet}` : "not reporting",
      doing: quiet ? `Its agent last reported ${quiet} ago` : "Its agent has not reported",
      group: "idle",
    };
  }
  return null;
}

// The trust and sign-in prompts come before a box's engine loads, so no `blocked_kind` names them: a
// box held at one is `not-started`, which `boxEngineState` says (SKEIN-2005). What a box held by a
// dialog on its own screen is waiting for, by the row's `blocked_kind` (the engine's word): "needs
// you" alone does not say where it is answered. skein's plugin carries both dialogs out to the
// Inbox, which answers them as well as the terminal does (SKEIN-1592, SKEIN-1369); a box with no
// plugin has only its terminal, which the Inbox's "Open the box" says of the same row.
export const BOX_BLOCKED = {
  permission: "It is asking permission on its screen: answer it in its Agent tab or the Inbox.",
  question: "It is asking a question on its screen: answer it in its Agent tab or the Inbox.",
};

// The header's state: the dot, the word, its colour (`tone`), a line under it when the word alone
// does not say what to do, and for a start the step it is on or stopped at (`step`) and, for a
// failed one, what to do (`todo`). The engine's states are `boxEngineState`'s; every other state is
// the rail's word and dot.
//
// Some of those words say nothing of what to do, and the line under them does (SKEIN-752). A box
// that is not up (`stale`, `unknown`) gets that line beside Restart, from `boxNotUpWhy`, rather
// than here as well (SKEIN-2011). A box under an older cover started
// before something only its start picks up, which the row's `stale` keys name; Restart is the
// whole-box restart then (`boxRestartPlan`), and the board stops reading `older` once it has run.
// A box in `error` or `ended` says its row's headline, which carries the reason and the step, and
// one held by a dialog on its screen says which and that its Agent tab answers it (`BOX_BLOCKED`).
// `asked` is whether the Inbox holds something of it that needs you, said of a box that works on, and
// `held` what a used-up Claude limit keeps waiting for it (`limHeldSays`).
export function boxHeadState(box, now, { groupOf, labelOf, railDot, asked = false, held = "" }) {
  const state = (box && box.state) || "";
  const dot = railDot(state, groupOf);
  const e = boxEngineState(box, now);
  if (e) return { dot, word: e.word, tone: e.tone, detail: e.detail, step: e.step, todo: e.todo };
  const lines = [];
  // A box that is not up says so beside Restart, which reads `boxNotUpWhy` (the page's
  // `#boxrestartwhy`), and not here too.
  if (state === "error" || state === "ended") {
    // The row's headline is the reason and then the step (`board::outcome_line`, or the launch
    // record's or the usage limit's own line), so it is the line, said here as the Fleet page does.
    const said = String((box && box.headline) || "").trim();
    if (said) lines.push(said);
  } else if (box && Object.hasOwn(BOX_BLOCKED, box.blocked_kind || "")) {
    lines.push(BOX_BLOCKED[box.blocked_kind]);
  }
  if (held) lines.push(held);
  // A running box whose last start or relaunch brought it up and then failed, at provisioning or
  // after (SKEIN-1922): its state is its own, and the row's `failure` and `start` say what it is
  // without. Only the whole box's start runs that step, so Restart is that (`boxRestartPlan`).
  const unfinished = boxStartUnfinished(box);
  if (unfinished) lines.push(unfinished);
  if (box && box.cover === "older" && !["stale", "unknown"].includes(groupOf(state))) {
    lines.push(boxToolsOnly(box)
      ? `Its agent started before ${BOX_RESTART_REASONS.plugin}: Restart restarts the agent, which picks them up.`
      : `It started before ${boxStaleWords(box).join(" and before ")}, which only a restart of the whole box `
        + `picks up: Restart does that.`);
  }
  // SKEIN-2024: its broker switch is on and skein's broker is not running, so it went the direct
  // way with its own token. Said as itself, since a restart would take the direct way again; it
  // goes once the broker runs (`board::BoxView::gh_broker`).
  if (box && box.gh_broker === "not-running") {
    lines.push(`skein's GitHub broker is not running, so ${box.name || "this box"} is using its own token.`);
  }
  if (asked && groupOf(state) === "working") lines.push("It has asked you something: the Inbox has it.");
  const detail = lines.join(" ");
  return { dot, word: labelOf(state), tone: dot === "wait" || dot === "attn" ? "wait" : "", detail, step: "", todo: "" };
}

// What a box that is up says of a start that brought it up and then failed, or "" for any other
// box (SKEIN-1922). A box that is `failed`, `starting` or not running says its start its own way.
export function boxStartUnfinished(box) {
  const state = (box && box.state) || "";
  const why = String((box && box.failure) || "").trim();
  if (!why || ["failed", "starting", "stale", "unknown"].includes(state)) return "";
  const st = box.start && typeof box.start === "object" && box.start.number > 0 ? box.start : null;
  const where = st ? ` at step ${st.number} of ${st.of} (${st.doing || st.step})` : "";
  // What stopped it is the start's own lines, each on its own, and often ends with the way on.
  const gap = why.includes("\n") ? "\n" : " ";
  return `It is running, but its last start stopped${where}, so its hooks may not report what it `
    + `is doing:${gap}${why}${/[.!?]$/.test(why) ? "" : "."}`
    + (/Restart, on its page, tries again\.?$/.test(why) ? "" : `${gap}Restart restarts the whole box, which runs that step again.`);
}

// ---------- Files: the whole box, from its `/` ----------

// The breadcrumb for a path under the box's `/`: the root first, then each directory.
export function filesCrumbs(path) {
  const out = [{ label: "/", path: "" }];
  let at = "";
  for (const part of String(path || "").split("/").filter(Boolean)) {
    at = at ? `${at}/${part}` : part;
    out.push({ label: part, path: at });
  }
  return out;
}

// A child of a directory, as a path under `/`.
export function filesJoin(dir, name) {
  return dir ? `${dir}/${name}` : name;
}

// The directory a file is in.
export function filesDir(path) {
  const i = String(path || "").lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

// The places a whole-box listing names (`places` on `/files?scope=box`), as shortcuts: the
// checkout first, since it is where the work is, then HOME. A place the box did not name, or one
// that is the root itself, is left out, and one named twice is listed once.
export function filesPlaces(places) {
  const out = [];
  if (!places) return out;
  for (const [label, path] of [["Checkout", places.checkout], ["Home", places.home]]) {
    const p = String(path || "").replace(/^\/+|\/+$/g, "");
    if (p && !out.some(o => o.path === p)) out.push({ label, path: p });
  }
  return out;
}

// How a file is shown: an image inline, markdown rendered, anything else as text.
export function fileKind(path) {
  const ext = (String(path || "").split("/").pop().split(".").slice(1).pop() || "").toLowerCase();
  if (["png", "jpg", "jpeg", "gif", "webp"].includes(ext)) return "image";
  if (ext === "md" || ext === "markdown") return "markdown";
  return "text";
}

// A path relative to a markdown file's directory, resolved under `/` (`..` climbs, `.` stays). A
// link that climbs past the root stops at it.
export function filesResolve(base, href) {
  const out = [];
  for (const s of `${base ? `${base}/` : ""}${href}`.split("/")) {
    if (s === "" || s === ".") continue;
    if (s === "..") out.pop(); else out.push(s);
  }
  return out.join("/");
}

// The Rules tab's count: the number of rules once they have been read, nothing before.
export function rulesCount(read) {
  return read && Array.isArray(read.rules) ? String(read.rules.length) : "";
}

// ---------- Stop and Delete (plan 1.10, SKEIN-1596) ----------
//
// Inform and offer, never perform: Delete says what goes with the box before it asks for the
// box's name, offers the safe step (pushing first) as a control of its own, and the delete is
// still one typed name away for someone who knows their state.

// Whether a box is known to be up, so Stop and Restart have something to act on. A stopped box
// (`stale`), a start under way and a start that failed have nothing running, and of an `unknown` one
// skein cannot tell. A box that is up with its agent gone quiet (`not-reporting`) is running, though
// the rail's groups do not know that state.
export function boxIsUp(box, groupOf) {
  const state = (box && box.state) || "";
  return !!box && (state === "not-reporting" || (state !== "failed" && !["stale", "unknown"].includes(groupOf(state))));
}

// Whether Stop has something to stop: a box that is up, or one still starting, whose start it ends
// (SKEIN-2066).
export function boxCanStop(box, groupOf) {
  return boxIsUp(box, groupOf) || !!box && box.state === "starting";
}

// Why Stop or Restart (`verb`: "stop" | "restart") is held back on a box that is not up, and what
// works instead, or "" where it is offered (SKEIN-2011). A disabled button says why beside it: the
// header's Restart and the panel's Stop both read this, so the two never give different reasons.
// Opening the Agent or Shell tab is the step because the terminal route starts a box that has no
// session (`fleet::ensure_box_session`).
export function boxNotUpWhy(box, groupOf, verb) {
  if (!box || (verb === "stop" ? boxCanStop : boxIsUp)(box, groupOf)) return "";
  const state = box.state || "";
  const Verb = verb.charAt(0).toUpperCase() + verb.slice(1);
  if (state === "starting") return `It is still starting, so there is nothing to ${verb} yet. ${Verb} comes back once it is up.`;
  if (state === "failed") return `Its last start failed, so nothing is running to ${verb}. Opening its Agent or Shell tab starts it again.`;
  if (state === "stale") return `It is not running, so there is nothing to ${verb}. Opening its Agent or Shell tab starts it again, as it was left.`;
  return `skein cannot tell whether it is running, so ${Verb} is held back. Opening its Agent or Shell tab starts it, or reconnects to it if it is up after all.`;
}

// What Stop and Delete say while the other's press is in flight, which is why the other is held
// back (SKEIN-2011), or "" when neither is.
export function boxEndWait(name, busy) {
  if (busy === "stopping") return `Stopping ${name}. Delete waits until the stop is done.`;
  if (busy === "deleting") return `Deleting ${name}. Stop waits until the delete is done.`;
  return "";
}

// What Stop costs, which is nothing, said before it is pressed.
const BOX_STOP_SAYS = "Stop ends everything running in it and frees its compute. Its checkout, and everything in it, stays; starting it again carries on.";
const BOX_STOP_STARTING_SAYS = "It is still starting. Stop ends the start and leaves the box stopped, to start again or delete.";
export const boxStopSays = box => (box && box.state === "starting" ? BOX_STOP_STARTING_SAYS : BOX_STOP_SAYS);
// What is said once it has: `box` is its row as Stop was pressed.
export const boxStopped = box => (box && box.state === "starting"
  ? "Stopped. You can start it again, or delete it." : "Stopped. Its checkout is kept.");

// Whether a box's first start did not make it, so opening it creates it again: the start failed, or
// was stopped (`BoxView::unmade`).
export const boxNotMade = box => !!box && (box.state === "failed" || !!box.unmade);

// What pressing Stop on `box` asks first, in Restart's own form (`boxRestartPlan`), or null for a box
// with no turn to cut off, which stops at once (SKEIN-2085).
export function boxStopAsk(box, groupOf) {
  if (!box || !box.name || groupOf(box.state || "") !== "working") return null;
  return {
    question: `Stop ${box.name}?`,
    says: "Stop cuts off what the agent is doing right now, and ends everything running in the box. Its conversation "
      + "and the files it wrote stay, and starting the box again picks up where it left off.",
    button: "Stop box",
  };
}

const boxCount = (k, one, many) => `${k} ${k === 1 ? one : many}`;
const boxAnd = parts => (parts.length < 2 ? parts.join("") : `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}`);

// What deleting a box would lose, from `/api/boxes/<name>/unpushed` (`u`: `{known, commits,
// changes, stashes, from}` or `{known: false, why}`; null when the route itself did not answer).
// Each answer is
//   tone    "loss" | "none" | "unknown";   says    the sentence shown before the name is asked for;
//   from    where it was read, in words;   button  the delete button's label;
//   push    whether pushing first would keep anything (a reason to show the offer).
// Unknown is never folded into nothing to lose: a wrong zero in front of a delete is the one
// answer that cannot be taken back.
export function destroyLoss(name, u) {
  if (!u || u.known !== true) {
    const why = String((u && u.why) || "").trim().replace(/\.$/, "") || "it did not answer";
    return {
      tone: "unknown", push: true, from: "",
      says: `skein could not tell what deleting ${name} would lose: ${why}. Anything in it that no remote has goes with it.`,
      button: `Delete ${name} anyway`,
    };
  }
  if (u.from === "kept") {
    return { tone: "none", push: false, from: "",
      says: `${name} never started. The folder ${u.folder} is left as it is: skein has no record that it made it.`, button: `Delete ${name}` };
  }
  if (u.from === "nothing") {
    return { tone: "none", push: false, from: "",
      says: `${name} never started, so it holds nothing: deleting it loses no work.`, button: `Delete ${name}` };
  }
  const lost = [
    u.commits ? boxCount(u.commits, "commit no remote has", "commits no remote has") : "",
    u.changes ? boxCount(u.changes, "uncommitted change", "uncommitted changes") : "",
    u.stashes ? boxCount(u.stashes, "stash", "stashes") : "",
  ].filter(Boolean);
  const from = u.from === "checkout" ? "Read from its checkout, since it is stopped." : "Asked of the box itself.";
  if (!lost.length) {
    return {
      tone: "none", push: false, from,
      says: `Every commit in ${name} is on a remote, and nothing is uncommitted or stashed: deleting it loses only the box.`,
      button: `Delete ${name}`,
    };
  }
  const short = [
    u.commits ? boxCount(u.commits, "commit", "commits") : "",
    u.changes ? boxCount(u.changes, "uncommitted change", "uncommitted changes") : "",
    u.stashes ? boxCount(u.stashes, "stash", "stashes") : "",
  ].filter(Boolean);
  return {
    tone: "loss", push: true, from,
    says: `Deleting ${name} loses work no remote has: ${boxAnd(lost)}. It cannot be undone.`,
    button: `Delete and lose ${boxAnd(short)}`,
  };
}

// The folder that goes with a box whose create did not finish, in words, or "" for any other box
// (SKEIN-2180).
export function destroyFolder(u) {
  return u && u.folder && u.from !== "kept" ? `Its folder ${u.folder} is removed with it.` : "";
}

// Whether what was typed is the box's name: the delete is armed by that and nothing else. Spaces
// around it are forgiven, as the server forgives them (`sandbox::destroy_typed_name`).
export function destroyArmed(name, typed) {
  return !!name && String(typed || "").trim() === name;
}

// What the agent is asked, typed into its session and not sent, when the person takes the safe
// step: they read it and press Enter themselves.
export const DESTROY_PUSH_ASK = "Before this box is deleted: commit what is worth keeping, push every branch that has commits no remote has, and tell me what you pushed and what you left.";

// "Download" (SKEIN-1658), the safe step offered beside a box's Delete and beside each box
// in a repo's Remove: `POST /api/boxes/<name>/bundle` answers a git bundle of the branches with
// commits no remote has, which the browser saves. A one-off file at the moment of removal, not a
// backup, and removal never waits on it. Offered when the unpushed answer `u` counts a commit no
// remote has, or could not be read (the server then says why it cannot save either); not while
// it is still being asked, and not for uncommitted changes alone, which a bundle cannot carry.
export function saveOffered(u) {
  if (u === undefined) return false;
  return !u || u.known !== true || u.commits > 0;
}
export const SAVE_SAYS = "Download saves its branches that have commits no remote has as one file, with their history, to open with git clone <file>. Uncommitted changes and stashes are not in it.";
// The file's name and the branches it holds, from the answer's `X-Skein-File` and
// `X-Skein-Branches` (percent-encoded, comma-separated), with a name of the page's own when the
// header is missing.
export function savedFile(name, fileHeader, branchesHeader) {
  const file = String(fileHeader || "").trim() || `${name}.bundle`;
  const branches = String(branchesHeader || "").split(",").map(b => b.trim()).filter(Boolean).map(b => {
    try { return decodeURIComponent(b); } catch { return b; }
  });
  return { file, branches };
}
// What the page says once the browser has the file: where it went, what is in it, how to open it.
export function savedSays(file, branches) {
  const list = (branches || []).length
    ? ` It holds ${(branches.length === 1 ? "the branch " : "the branches ")}${boxAnd(branches)}.` : "";
  return `Saved ${file} where this browser keeps its downloads.${list} To open it: git clone ${file}`;
}

// What the page says after a delete the server accepted, or "" when there is nothing to say. A
// `warning` on the answer is something left for the person to do (a work-tracking token not
// revoked, a folder skein did not make), and the box's view is gone by then, so the
// sentence names the box and is drawn by the page, where it stays until closed (SKEIN-1651). A
// delete with no warning says nothing: the box leaving the rail is the answer.
export function destroyNotice(name, answer) {
  const warning = answer && typeof answer.warning === "string" ? answer.warning.trim() : "";
  return warning ? `${name} is deleted, but ${warning}` : "";
}

// ---------- Restart (SKEIN-1720) ----------
//
// **One Restart, and skein chooses** (SKEIN-1326, the owner's call). Restarting
// the agent alone leaves the box in the namespace it was born with (its mounts, its isolation, where
// `~/shared` points), and those are built only when the whole box starts. So a box whose row reads
// `cover: "older"` (started before a decision skein would now make differently; `stale` says which,
// `fleet::why_cover_is_stale`'s keys) is restarted whole, through `POST /api/boxes/<name>/restart`,
// which is `skein restart`'s own path. Every other box gets `POST …/restart-agent`, which leaves a
// dev server somebody left running alone, and which ends nothing in a box the server finds out of
// date, or with its last start unfinished: that press is then asked about as the whole box's
// (`boxRestartOlder`).
//
// Restart ends the agent's process mid-turn, so an agent-only restart asks first only when the box
// is working: an idle one has no turn to interrupt, and a question in front of the cheap case
// teaches people to click through the expensive one (SKEIN-1262). The whole-box one always asks,
// because it stops everything in the box, and says why it is the one on offer.

// What each `stale` key means to the person it happened to. A key with no words here reads as the
// last update, which is what every one of them is in the end.
// `skein doctor` says the same words for the same keys (`fleet::RESTART_REASONS`).
export const BOX_RESTART_REASONS = {
  launcher: "the last update",
  scope: "its GitHub access was changed",
  workshop: "its skein developer box setting was changed",
  exposure: "its repository was added or removed",
  mounts: "a new folder was shared with the fleet",
  store: "where its repository is kept was changed",
  moved: "skein's own folder was moved",
  cgroup: "the way a box's memory is limited was changed",
  "broker-address": "skein's GitHub broker moved",
  telemetry: "the telemetry setting was changed",
  "agent-cli": "a new agent CLI version was rolled out",
  "rust-toolchain": "a new Rust toolchain was rolled out",
  kit: "the box's setup scripts were updated",
  // SKEIN-2024: the GitHub broker route is the box's namespace, so the switch applies only once the
  // whole box starts again, and an agent-only restart leaves it on the route it had.
  "gh-broker": "its \"GitHub through the broker\" setting was changed",
  // Its agent's session runs them until it ends, so a restart of the agent alone is enough
  // (`boxToolsOnly`).
  plugin: "skein's tools for its agent were updated",
  // SKEIN-2012: a covered box born before skein's own home was walled off from it can read and
  // write it until it restarts.
  home: "a security fix that keeps skein's own files out of reach",
  // Not a `stale` key: a box at Claude Code's sign-in screen once the fleet holds a working login
  // (`loginRestarts`, cockpit/src/login.mjs). The launcher hands a box the fleet's login, and marks
  // its onboarding done, only as the box starts (`box-session.sh`), so the agent alone restarted
  // would open on the same screen (SKEIN-1760).
  login: "the fleet held a working Claude login",
  // Not a `stale` key either: a box whose repo's page offers its restart after that change
  // (`repoStillOld`, cockpit/src/repopage.mjs). The caches are mounted as the box starts.
  caches: "its repo's shared caches were changed",
};

// The one `stale` key a restart of the agent alone settles, when it is the only one there is.
const boxToolsOnly = box => (box.stale || []).length > 0 && box.stale.every(k => k === "plugin");
// The words of the reasons that only the whole box's start settles.
const boxStaleWords = box => {
  const said = (box.stale || []).filter(k => k !== "plugin").map(k => BOX_RESTART_REASONS[k]).filter(Boolean);
  return [...new Set(said.length ? said : [BOX_RESTART_REASONS.launcher])];
};

const boxAgentWord = id => ({ claude: "Claude" })[id] || "the agent";

// What pressing Restart on `box` (an `/api/boxes` row) does, or null for no box. Each answer is
//   can       whether there is anything running to restart (a stopped box, a start under way or a
//             failed one has none; starting a box is not a restart);
//   why       when it cannot, why, and what works instead (`boxNotUpWhy`); "" when it can;
//   whole     the whole box (true) or the agent alone;
//   ask       whether the page asks before sending;
//   path      the route under `/api/boxes/<name>/`;  body   what it is sent (null for none);
//   question, says, button   the confirmation's heading, what it costs, and the button that does it;
//   title     the Restart button's tooltip;
//   doing, done, failed      what the page says while it runs, after, and before a refusal's reason.
// `also` is what else only the box's start would pick up, as `BOX_RESTART_REASONS` keys, known to
// the caller rather than to the row: `login` for a box at the sign-in screen, `caches` for one its
// repo's page restarts. Any one of them makes
// it the whole-box restart, said with the row's own reasons.
export function boxRestartPlan(box, groupOf, also = []) {
  if (!box || !box.name) return null;
  const state = box.state || "";
  // `not-reporting` is a box that is up with an agent gone quiet, which a restart is for.
  const can = boxIsUp(box, groupOf);
  const why = boxNotUpWhy(box, groupOf, "restart");
  const name = box.name;
  const label = boxAgentWord(box.agent);
  const extra = (Array.isArray(also) ? also : []).map(k => BOX_RESTART_REASONS[k]).filter(Boolean);
  if (boxStartUnfinished(box)) {
    // Its kit is installed only as the whole box starts (SKEIN-1922), so the agent alone restarted
    // would come back as unfinished as it went.
    return {
      can, why, whole: true, ask: true, path: "restart", body: null,
      question: `Restart ${name}?`,
      says: `This box's last start did not finish, and restarting ${label} alone won't finish it. `
        + `Restarting the box stops everything running in it (${label}, its shell and anything left `
        + "running in the background) and starts it again. Its files and conversation stay.",
      button: "Restart box",
      title: `Restart the whole box: its last start did not finish, and restarting ${label} alone would not finish it`,
      doing: `Restarting ${name}…`, done: `${name} restarted.`, failed: `${name} not restarted`,
    };
  }
  const wholeOlder = box.cover === "older" && !boxToolsOnly(box);
  if (wholeOlder || extra.length) {
    const older = wholeOlder ? boxStaleWords(box) : [];
    const reasons = [...new Set([...older, ...extra])];
    const before = reasons.join(" and before ");
    return {
      can, why, whole: true, ask: true, path: "restart", body: null,
      question: `Restart ${name}?`,
      says: `This box started before ${before}, so restarting ${label} alone won't pick `
        + `${reasons.length > 1 ? "them" : "it"} up. Restarting the box stops everything running in it `
        + `(${label}, its shell and anything left running in the background) and starts it again. `
        + "Its files and conversation stay.",
      button: "Restart box",
      title: `Restart the whole box: it started before ${before}, so restarting ${label} alone would not pick that up`,
      doing: `Restarting ${name}…`, done: `${name} restarted.`, failed: `${name} not restarted`,
    };
  }
  return {
    can, why, whole: false, ask: groupOf(state) === "working", path: "restart-agent", body: { runtime: box.agent || "claude" },
    question: `Restart ${label} in ${name}?`,
    says: "Restart cuts off what the agent is doing right now. Its conversation and the files it wrote "
      + "stay, and it picks up where it left off.",
    button: "Restart",
    title: `Restart ${label}: it picks up its conversation where it left off`,
    doing: `Restarting ${label} in ${name}…`, done: `${label === "the agent" ? "The agent" : label} restarted in ${name}.`,
    failed: `${label === "the agent" ? "The agent" : label} not restarted in ${name}`,
  };
}

// The whole-box restart to ask about once `restart-agent` has answered that the box is out of date
// (SKEIN-2061) or that its last start did not finish (SKEIN-2063), or null for any other answer. The
// row the first plan was read from can be from before either; the server's `stale` is the same keys,
// and its `unfinished` the row's `failure`, read as it answered, and it ended nothing.
export function boxRestartOlder(box, answer, groupOf, also = []) {
  const stale = answer && !answer.ok && Array.isArray(answer.stale) ? answer.stale : [];
  const failure = answer && !answer.ok && typeof answer.unfinished === "string" ? answer.unfinished.trim() : "";
  if (!stale.length && !failure) return null;
  const plan = boxRestartPlan(box && { ...box, ...(failure ? { failure } : { cover: "older", stale }) }, groupOf, also);
  return plan && plan.can ? plan : null;
}
