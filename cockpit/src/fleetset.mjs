// Settings → Fleet (SKEIN-1729): what this sandbox has, what the next one is made with and
// the host line that makes it, and the settings every box shares, which the owner kept (the swap's
// Q3, 2026-12-11): per-box memory ceilings and applying them to running boxes, the default disk
// share, the two day counts, the browser store budget, skein in every agent's session, and Claude
// Code's telemetry plugin, which is a fleet setting with nowhere else to be turned on (SKEIN-1784).
//
// Leaf functions only, like every module here. The page part (`src/web/next/fleetset.js`) asks the
// routes and draws; what each row says, what saving one sends and what is said after is here.
//
// Every field is a key of `config::Config`, read from `GET /api/settings` and saved through
// `POST /api/settings`, which merges what it is sent onto what is stored. So a row's save sends its
// own key and nothing else (CONTRIBUTING rule 4): a field this page does not draw is never sent
// back, and two tabs saving two fields do not undo each other.

// Claude Code's built-in telemetry plugin in every box (`Config::anthropic_telemetry`, SKEIN-1784).
// The launcher reads it at each box start as `SKEIN_BOX_TELEMETRY` and writes it into the box's own
// `~/.claude/settings.json`; a running box keeps what it was born with, and the board's cover check
// names this setting as its Restart's reason (`BOX_RESTART_REASONS.telemetry`, boxview.mjs). Off,
// `"telemetry@builtin": false` is added only where the box's file names no value for it, and on,
// only skein's `false` is taken out, so a value somebody wrote there stays (`box-session.sh`).
export const FLEETSET_TELEMETRY_ROW = {
  key: "anthropic_telemetry", group: "agents", kind: "switch", label: "Claude Code's telemetry plugin",
  when: "From each box's next start. A running box keeps what it started with, and its Restart says why.",
  hint: "On, Claude Code may load its built-in telemetry plugin, which sends Anthropic the analytics other built-in plugins log. Off, skein turns that plugin off in every box. Either way Claude Code's own usage statistics still go to Anthropic, a box whose own Claude settings turn the plugin on keeps it on, and skein's own per-turn telemetry stays in the repo's store.",
};
export const FLEETSET_TELEMETRY_SAVED = "Saved. Each box picks this up at its next start; the ones running now keep what they started with until they are restarted.";
// The telemetry switch's after-save sentence when it changed, else "".
export function fleetTelemetrySaid(before, after) {
  return !!before !== !!after ? FLEETSET_TELEMETRY_SAVED : "";
}

// The rows, in drawn order, by group. `kind` is "text" | "days" | "switch"; `blank` is what an
// empty field saves as, where the server's own default is not what blank means.
export const FLEETSET_ROWS = [
  // The two switches (docs/designs/jobs-on-another-machine.md, SKEIN-1739). This machine's only:
  // other machines' rows come with pairing.
  {
    key: "holds_repos", group: "machine", kind: "switch", label: "Holds repos and boxes",
    when: "Applies at once.",
    hint: "Off, nothing can be put on this machine: adding a repo, creating a box and importing a repo are refused. It cannot be turned off while the machine holds a repo.",
  },
  {
    key: "takes_jobs", group: "machine", kind: "switch", label: "Takes jobs from other machines",
    when: "Applies at once. Jobs already running finish.",
    hint: "On, a heavy job a paired machine sends may run here, after this machine's own. A paired machine sends one when an agent there asks for this machine and its repo's page there has \"Heavy jobs may run on other machines\" on.",
  },
  {
    key: "fleet_memory", group: "next", kind: "text", label: "Memory",
    placeholder: "26g",
    when: "When the sandbox is next made.",
    hint: "Box ceilings are shares of what the sandbox has, so this reaches them only once a sandbox is made at it.",
  },
  {
    key: "fleet_cpus", group: "next", kind: "text", label: "CPUs",
    placeholder: "every core",
    when: "When the sandbox is next made.",
    hint: "Blank, the sandbox takes every core of the host, which then answers slowly while the fleet compiles. One fewer than the host has leaves it one.",
  },
  {
    key: "fleet_disk", group: "next", kind: "text", label: "Disk",
    placeholder: "20g",
    when: "When the sandbox is next made.",
    hint: "One filesystem every box shares.",
  },
  {
    key: "fleet_one_disk", group: "next", kind: "switch", label: "Docker shares the fleet disk",
    when: "When the sandbox is next made.",
    hint: "On, Docker keeps its data beside the boxes and Disk sizes both. Off, Docker has a disk of its own, and a runaway docker build cannot fill the boxes'.",
  },
  {
    key: "box_memory_max", group: "boxes", kind: "text", label: "Per-box memory cap",
    placeholder: "70% of the boxes' share",
    when: "For a box's next start; Apply to running boxes changes the running ones now.",
    hint: "The most one box may use (memory.max). Past it, that box's process is killed, not another box's.",
  },
  {
    key: "box_memory_high", group: "boxes", kind: "text", label: "Per-box throttle",
    placeholder: "55% of the boxes' share",
    when: "For a box's next start; Apply to running boxes changes the running ones now.",
    hint: "Where the kernel slows a box down instead (memory.high). Keep it below the cap.",
  },
  {
    key: "box_disk_max", group: "boxes", kind: "text", label: "Per-box disk share",
    placeholder: "10g",
    when: "Applies at once.",
    hint: "How much of the shared disk a box may hold before it is asked to clear some. Measured, not enforced. A box can be given its own in its settings.",
  },
  {
    key: "stale_build_days", group: "boxes", kind: "days", label: "Offer old build output after",
    placeholder: "5",
    when: "From skein's next look at the disk.",
    hint: "Days a compiler artefact may go untouched before a full disk offers it. 0 turns this off.",
  },
  {
    key: "unused_tool_days", group: "boxes", kind: "days", label: "List unused tool versions after",
    placeholder: "30",
    when: "From skein's next look at the disk.",
    hint: "Days a tool version in a repo's tools area may go unrun before it is listed for removal. 0 turns this off.",
  },
  {
    key: "browser_store_budget", group: "browsers", kind: "text", label: "Browser store budget",
    placeholder: "6g", blank: "6g",
    when: "For the next browser request.",
    hint: "The most the fleet's shared Playwright browsers may take. Lowering it removes nothing.",
  },
  {
    key: "browser_fill_cap", group: "browsers", kind: "text", label: "Largest browser fetch",
    placeholder: "2g", blank: "2g",
    when: "For the next browser request.",
    hint: "The most one browser request may add: at least 512m, and no more than the budget.",
  },
  {
    key: "box_plugin", group: "agents", kind: "switch", label: "skein in every agent's session",
    when: "From each box's next session. A running agent keeps what it started with.",
    // The words the owner approved for this switch on SKEIN-1057, as the current page has them.
    hint: "Lets skein hold one command when a box is short of disk, memory or processes, and gives agents skein's own tools: their box's resources and largest processes, asking you a question, and requesting a package or a repo write. Off, agents get neither.",
  },
  FLEETSET_TELEMETRY_ROW,
];

export const FLEETSET_GROUPS = [
  { key: "machine", title: "This machine", sub: "" },
  { key: "next", title: "The next sandbox", sub: "What the sandbox is made with. The one running now keeps its size until it is made again." },
  { key: "boxes", title: "Every box", sub: "Shared by every box, unless a box has its own." },
  { key: "browsers", title: "Shared browsers", sub: "" },
  { key: "agents", title: "Agents", sub: "" },
];

// A switch whose server default is on: a payload without the key reads as on.
const FLEETSET_DEFAULT_ON = ["box_plugin", "holds_repos"];

// The rows with the stored values of `settings` (`GET /api/settings`). A day count of 0 is shown
// as 0, since it is the setting that turns the offer off, not a blank.
export function fleetSetRows(settings) {
  const s = settings || {};
  return FLEETSET_ROWS.map(r => {
    let value;
    if (r.kind === "switch") value = FLEETSET_DEFAULT_ON.includes(r.key) ? s[r.key] !== false : !!s[r.key];
    else if (r.kind === "days") value = s[r.key] == null ? "" : String(s[r.key]);
    else value = s[r.key] == null ? "" : String(s[r.key]);
    return { ...r, value };
  });
}

// What saving row `key` with `raw` (the field's text, or a switch's boolean) sends to
// `POST /api/settings`, as `{ body }`, or `{ error }` in words when it cannot be sent. One key.
export function fleetSetWrite(key, raw) {
  const r = FLEETSET_ROWS.find(x => x.key === key);
  if (!r) return { error: "This is not a fleet setting." };
  if (r.kind === "switch") return { body: { [key]: !!raw } };
  const text = String(raw == null ? "" : raw).trim();
  if (r.kind === "days") {
    if (text === "") return { body: { [key]: 0 } };
    if (!/^\d+$/.test(text)) return { error: "A whole number of days, or 0 to turn it off." };
    return { body: { [key]: parseInt(text, 10) } };
  }
  return { body: { [key]: text === "" && r.blank ? r.blank : text } };
}

// What is said under a row once it saved: `before` and `after` are the stored values either side.
// The box plugin's own sentence is said only when it changed, as on the current page (SKEIN-1057).
export const FLEETSET_PLUGIN_SAVED = "Saved. Boxes pick this up at their next session; the ones running now keep what they started with.";
export function fleetSetSaid(key, before, after) {
  if (key === "box_plugin" && (before !== false) !== (after !== false)) return FLEETSET_PLUGIN_SAVED;
  if (key === "anthropic_telemetry" && fleetTelemetrySaid(before, after)) return fleetTelemetrySaid(before, after);
  if (before === after) return "Saved. Nothing changed.";
  return "Saved.";
}

// What the shared browser store holds now, from `GET /api/fleet/browsers` (`StoreView`: `bytes`,
// `budget`, `fill_cap`, `entries`, `limits_problem`), or "" before it answers. `fmt` formats bytes.
export function fleetBrowserUse(v, fmt) {
  if (!v || typeof v.bytes !== "number") return "";
  const n = Array.isArray(v.entries) ? v.entries.length : 0;
  let said = `The store holds ${fmt(v.bytes)} of ${fmt(v.budget)} now, in ${n} browser${n === 1 ? "" : "s"}.`;
  if (v.bytes + (v.fill_cap || 0) > v.budget) said += " New browser requests wait until there is room for one more fetch.";
  if (v.limits_problem) said += ` ${v.limits_problem}`;
  return said;
}

// What "Apply to running boxes" says, from `POST /api/fleet/limits` (`{ failed: [box] }`).
export function fleetLimitsApplied(res) {
  const failed = (res && Array.isArray(res.failed) ? res.failed : []).filter(x => typeof x === "string");
  if (!failed.length) return { said: "Applied to every running box.", tone: "ok" };
  return {
    said: `Applied. ${failed.join(", ")} ${failed.length === 1 ? "has" : "have"} no memory group and ${failed.length === 1 ? "was" : "were"} left as ${failed.length === 1 ? "it is" : "they are"}.`,
    tone: "warn",
  };
}

// What the create line is sized by, said beside it (SKEIN-688). The line renders the size this
// installation is configured for, which is this page's "The next sandbox" rows, so somebody who came
// to make the sandbox bigger and copies it as it is gets the same size back. `skein resize` says the
// same in its own words (`cmd_resize`); the route's refusal cannot, because it does not know which
// page it is shown on.
export const FLEETSET_HOST_SIZE = "This line creates the sandbox at the size in Settings → Fleet. Change the size there first, or edit the size flags in the line before you run it.";
// An Incus fleet's line resizes the running container rather than creating one (`incus` in the
// plan, true when the fleet is an Incus container).
export const FLEETSET_HOST_SIZE_INCUS = "The incus config set line sets the running container to the size in Settings → Fleet. Change the size there first, or edit limits.cpu and limits.memory in the line before you run it.";

// The host line, from `GET /api/fleet/plan`: `lifecycle_refusal` is the rebuild route's refusal,
// which carries the `sbx` lines to run on the host, shown as it is so what somebody is told to type
// and what skein would have run cannot drift; `size` is what that line is sized by, said only when
// there is a line, in an Incus fleet's words when the plan says it is one. Each is "" when the
// plan has none.
export function fleetHostLine(plan) {
  const p = plan || {};
  const line = typeof p.lifecycle_refusal === "string" ? p.lifecycle_refusal : "";
  const said = p.incus === true ? FLEETSET_HOST_SIZE_INCUS : FLEETSET_HOST_SIZE;
  return {
    line,
    size: line ? said : "",
  };
}

// The line under "This machine", from `GET /api/machine/status` (`machine::Status`): the name the
// take-over page calls it by, or "" before it answers.
export function fleetMachineSub(status) {
  const name = status && typeof status.machine === "string" ? status.machine.trim() : "";
  return name ? `${name}. Paired machines are listed below.` : "";
}

// What a refused save says, from the status and body `POST /api/settings` answered: the server's
// sentence, and for Holds repos and boxes turned off over held repos (a 409 carrying
// `{ error, repos }`), the repos, so the page can offer each one's page to move or remove it.
export function fleetSaveRefused(status, text) {
  const raw = String(text == null ? "" : text).trim();
  if (status === 409) {
    try {
      const v = JSON.parse(raw);
      const repos = Array.isArray(v.repos) ? v.repos.filter(x => typeof x === "string") : [];
      if (typeof v.error === "string" && v.error) return { said: `Not saved: ${v.error}`, repos };
    } catch { /* not the switch's answer: said as it came */ }
  }
  return { said: `Not saved: ${raw || `the server answered ${status}`}`, repos: [] };
}

// One paired machine's line, from `GET /api/machine/peers` (`machine::pair::Peer`, SKEIN-1740): its
// name, where this machine reaches it, and the day it paired. A machine that joined this one is
// known by name until it says where it is reached, which it does by making a code of its own.
export function fleetPeerLine(peer, fmtDay) {
  const p = peer || {};
  const name = typeof p.name === "string" && p.name ? p.name : "a machine";
  const where = typeof p.address === "string" && p.address
    ? p.address
    : "its address is not known here yet";
  const day = Number.isFinite(p.paired_at) && fmtDay ? `, paired ${fmtDay(p.paired_at)}` : "";
  return `${name} · ${where}${day}`;
}

// What the page shows once `POST /api/machine/pair/offer` answers: the code, until when it is
// good, what to type on the other machine, and a warning when this machine answers no other
// machine yet, which is the one reason a right code would still not pair.
export function fleetPairOffered(answer, fmtTime) {
  const a = answer || {};
  const code = typeof a.code === "string" ? a.code : "";
  const until = Number.isFinite(a.expires_at) && fmtTime ? fmtTime(a.expires_at) : "";
  const address = typeof a.address === "string" ? a.address : "";
  return {
    code,
    line: `Good for one pairing${until ? `, until ${until}` : ""}. On the other machine, open Fleet, `
      + `Add a machine, Pair with another machine, and type ${address || "this machine's address"} and this code.`,
    warn: a.answering_at
      ? ""
      : "This machine is not answering other machines yet, so the other one cannot reach it with this code.",
  };
}

// What a refused pairing says, from the status and body either pairing route answered (`{ error }`).
export function fleetPairRefused(status, text) {
  const raw = String(text == null ? "" : text).trim();
  try {
    const v = JSON.parse(raw);
    if (v && typeof v.error === "string" && v.error) return `Not paired: ${v.error}`;
  } catch { /* said as it came */ }
  return `Not paired: ${raw || `the server answered ${status}`}`;
}

// What Forget on a paired machine's line says before it acts (SKEIN-1767, SKEIN-1777). The cost
// first: this machine's record and pair secret for it go, and working together again is a new
// pairing at both machines. Then the other side's half: it is told when it can be reached, and
// forgets this one too; when it cannot, the pairing goes here all the same.
export function fleetForgetLines(peer) {
  const p = peer || {};
  const name = typeof p.name === "string" && p.name ? p.name : "the other machine";
  return {
    ask: `Forget ${name}?`,
    cost: `This machine deletes its record of ${name} and the secret they share. To work with ${name} again, pair again with a new code, at both machines.`,
    other: `${name} is told, and forgets this machine too. If it cannot be reached now, it is forgotten here all the same.`,
    go: `Forget ${name}`,
  };
}

// What is said once `DELETE /api/machine/peers/:fleet_id` forgot a machine, from its answer's
// `told` (`machine::pair::Told`: `{ told, why }`): whether the other machine was told, and when it
// was not, what happens to its record of this one. Then what it had here that could not be removed
// (`visiting_kept`, its visiting boxes), each with why.
export function fleetForgetDone(peer, answer) {
  const kept = fleetForgetKept(answer);
  return fleetForgetTold(peer, answer) + (kept.length ? ` Not everything it had here was removed: ${kept.join("; ")}.` : "");
}
export function fleetForgetKept(answer) {
  const kept = answer && answer.visiting_kept;
  return (Array.isArray(kept) ? kept : []).filter(k => typeof k === "string" && k.trim()).map(k => k.trim().replace(/\.$/, ""));
}
function fleetForgetTold(peer, answer) {
  const p = peer || {};
  const name = typeof p.name === "string" && p.name ? p.name : "the other machine";
  const t = (answer && answer.told) || {};
  const why = typeof t.why === "string" && t.why ? t.why.trim().replace(/\.$/, "") : "";
  switch (t.told) {
    case "yes": return `Forgot ${name}, and told it: it no longer lists this machine.`;
    case "already": return `Forgot ${name}. It had already forgotten this machine.`;
    case "no_address": return `Forgot ${name}. It was not told, because this machine does not know where it is reached; it finds out the next time it looks for this one, and forgets this one then.`;
    default: return `Forgot ${name}, but it could not be told${why ? ` (${why})` : ""}. It still lists this machine until it next reaches this one, or until you forget this one in its own Fleet page.`;
  }
}

// The peers answer, `GET /api/machine/peers`: `{ peers, peers_unread, forgotten_by, fresh_for,
// protocol }`. Anything else reads as no peers and no notes. `unread` is the server's `{ says, fix }`
// while it cannot read the pairings, with `peers` null, and null otherwise.
export function fleetPeersOf(answer) {
  const a = answer && typeof answer === "object" && !Array.isArray(answer) ? answer : {};
  return {
    peers: Array.isArray(a.peers) ? a.peers : [],
    unread: a.peers_unread || null,
    forgottenBy: Array.isArray(a.forgotten_by) ? a.forgotten_by : [],
    freshFor: Number.isFinite(a.fresh_for) ? a.fresh_for : 30,
    protocol: Number.isFinite(a.protocol) ? a.protocol : null,
  };
}

// How long ago, in the words the row uses: "12 s", "3 min", "2 h".
function fleetAgo(secs) {
  if (secs < 60) return `${secs} s`;
  if (secs < 3600) return `${Math.floor(secs / 60)} min`;
  return `${Math.floor(secs / 3600)} h`;
}

// A paired machine's status with its age (SKEIN-1741), from its row's `heard` (`machine::look::Heard`
// with `ago` worked out by the server): `{ line, why, fresh }`. Seen within `freshFor` seconds, its
// status: architecture, cores and those free, and its switches. Heard from before but not since,
// "not heard from since" the time it last was, never "dead": skein cannot tell a sleeping machine
// from a lost one. A machine on another protocol is said to run a different skein, and its status
// is not drawn. `why` is why the last look did not reach it, when one did not.
export function fleetPeerHeard(peer, fmtTime, freshFor = 30, protocol = null) {
  const p = peer || {};
  const h = p.heard || {};
  const s = h.status || null;
  const name = typeof p.name === "string" && p.name ? p.name : "It";
  const why = typeof h.missed === "string" ? h.missed : "";
  const known = typeof p.address === "string" && p.address;
  if (!Number.isFinite(h.at) || !s) {
    return {
      line: known ? "Not heard from yet." : "Not heard from yet: this machine does not know where it is reached, so it is heard from when it asks this one.",
      why, fresh: false,
    };
  }
  const ago = Number.isFinite(h.ago) ? h.ago : Infinity;
  if (ago > freshFor || why) {
    return { line: `Not heard from since ${fmtTime ? fmtTime(h.at) : "its last answer"}.`, why, fresh: false };
  }
  if (protocol != null && s.protocol !== protocol) {
    return { line: `Seen ${fleetAgo(ago)} ago. ${name} runs a different skein from this one, so nothing more is shown of it until both run the same.`, why: "", fresh: true };
  }
  const free = Number.isFinite(s.cores_free) ? `, ${s.cores_free} free` : ", free cores not known";
  const parts = [`Seen ${fleetAgo(ago)} ago`, s.arch || "architecture not said", `${s.cores} cores${free}`,
    s.takes_jobs ? "takes jobs" : "takes no jobs"];
  if (s.holds_repos === false) parts.push("holds no repos");
  return { line: parts.join(" · ") + ".", why: "", fresh: true };
}

// A machine that forgot this one (SKEIN-1777, `machine::pair::ForgottenBy`), in place of its row.
export function fleetForgottenByLine(note, fmtDay, fmtTime) {
  const n = note || {};
  const name = typeof n.name === "string" && n.name ? n.name : "A machine";
  const when = Number.isFinite(n.at) && fmtDay && fmtTime ? ` on ${fmtDay(n.at)} at ${fmtTime(n.at)}` : "";
  return `${name} forgot this machine${when}, so this machine forgot it too. To work with it again, pair again with a new code, at both machines.`;
}

// What a refused forget says, from the status and body `DELETE /api/machine/peers/:fleet_id`
// answered (`{ error }`).
export function fleetForgetRefused(status, text) {
  const raw = String(text == null ? "" : text).trim();
  try {
    const v = JSON.parse(raw);
    if (v && typeof v.error === "string" && v.error) return `Not forgotten: ${v.error}`;
  } catch { /* said as it came */ }
  return `Not forgotten: ${raw || `the server answered ${status}`}`;
}

// ---------- A machine reached through SSH (SKEIN-1752) ----------
//
// The tunnel's line for the person, from a `tunnel` object a route answered with
// (`machine::tunnel::prompt_json`: `command`, `why`, `if_declined`, `warden_said`), or null when
// there is none. The command is shown exactly as it came, so what the person copies and what the
// warden would have run cannot drift.
export function fleetTunnelPrompt(t) {
  if (!t || typeof t.command !== "string" || !t.command) return null;
  const str = v => (typeof v === "string" ? v : "");
  return {
    command: t.command,
    why: str(t.why),
    ifDeclined: str(t.if_declined),
    wardenSaid: str(t.warden_said),
  };
}

// The tunnel a join asked for first, from the status and body `POST /api/machine/pair/join`
// answered: a 409 carrying `tunnel` means the other machine is reached through SSH and its tunnel
// is not open, and the page shows the line and waits for it. Anything else is not that, and null.
export function fleetJoinTunnel(status, text) {
  if (status !== 409) return null;
  try {
    const v = JSON.parse(String(text == null ? "" : text));
    return fleetTunnelPrompt(v && v.tunnel);
  } catch { return null; }
}

// What the join says above the tunnel's line, when the other machine is reached through SSH and
// its tunnel is not open: `{ said, tone }`. An offer, not a fault (SKEIN-452), so not in red.
export function fleetJoinTunnelSaid() {
  return { said: "The other machine is reached through SSH, and the tunnel to it is not open. Run this in a terminal on this Mac:", tone: "" };
}

// What became of the tunnel to a machine just forgotten, from the forget answer's `tunnel`
// (`{ ended, said }` or `{ ended: false, prompt, address, local_port }`, SKEIN-1794): a sentence,
// and the line for the person when something still answers through it. Null for a machine not
// reached through SSH. The line is offered, not demanded: an ssh left running carries nothing to
// a machine that is forgotten (`Act::Untunnel`'s cost of no), so it is not said as a fault
// (SKEIN-452). `watch` is where the page looks to see it end (SKEIN-1515): the server judged
// "ended" by looking through the tunnel, and the page judges the person's ending the same way.
export function fleetForgetTunnel(answer) {
  const t = answer && answer.tunnel;
  if (!t || typeof t !== "object") return null;
  const said = typeof t.said === "string" ? t.said.trim().replace(/\.$/, "") : "";
  const prompt = fleetTunnelPrompt(t.prompt);
  if (prompt) {
    const watch = typeof t.address === "string" && t.address && Number.isInteger(t.local_port)
      ? { address: t.address, local_port: t.local_port } : null;
    return {
      said: watch
        ? "Its ssh is still running on this Mac. To end it, run this in a terminal here; this page notices when it has ended:"
        : "Its ssh is still running on this Mac. To end it, run this in a terminal here:",
      prompt, tone: "", watch,
    };
  }
  if (t.ended === true) return { said: said ? `Its tunnel is closed: ${said}.` : "Its tunnel is closed.", prompt: null, tone: "ok" };
  if (t.ended === false) return { said: said ? `Its tunnel stays open: ${said}.` : "Its tunnel stays open.", prompt: null, tone: "ok" };
  return { said: `Whether its tunnel was closed is not known${said ? `: ${said}` : ""}.`, prompt: null, tone: "bad" };
}

// What the page says while it waits for a forgotten machine's ssh to end, from
// `POST /api/machine/tunnel/up` (`{ up, held, said }`): `done`, with the sentence that replaces the
// line, once nothing holds the tunnel's near end. `up: false` is not enough: an ssh still running
// can fail to reach the machine and still hold the port. Anything but `held: false` keeps the line.
export function fleetForgetTunnelWatched(res) {
  const r = res || {};
  if (r.held === false) return { done: true, said: "Its ssh has ended: nothing holds the tunnel's port on this Mac any more.", tone: "ok" };
  return { done: false };
}

// What the page says while it waits for a tunnel it asked the person to open, from
// `POST /api/machine/tunnel/up` (`{ up, said }`): `done` once it answers.
export function fleetTunnelWaiting(res) {
  const r = res || {};
  if (r.up === true) return { done: true, said: "The tunnel is up. Pairing…" };
  return { done: false, said: "Waiting for the tunnel: run the line above in a terminal on this Mac and leave it running. This page notices when it is up." };
}

// One SSH peer's tunnel line, from a row of `GET /api/machine/tunnels`
// (`{ fleet_id, name, address, up, said, tunnel }`): what it says, its tone, and the prompt to
// offer when it is down.
export function fleetTunnelRow(row) {
  const r = row || {};
  const name = typeof r.name === "string" && r.name ? r.name : "a machine";
  const through = typeof r.address === "string" && r.address ? ` (${r.address})` : "";
  if (r.up === true) return { text: `${name}: the SSH tunnel${through} is up.`, tone: "ok", prompt: null };
  return {
    text: `${name}: the SSH tunnel${through} is not up, so this machine cannot reach ${name}. Open it with the warden, or run the line below in a terminal on this Mac.`,
    // Not a fault (SKEIN-452): a tunnel nobody opened is what declining the line leaves, and the
    // line's own "If you don't" says nothing else changes. Said plainly, in the page's dim voice.
    tone: "",
    prompt: fleetTunnelPrompt(r.tunnel),
  };
}

// What `POST /api/machine/tunnels/:fleet_id` answered, as the page says it: up, a line for the
// person (the warden could not or would not), or the server's sentence.
export function fleetTunnelOpened(status, text) {
  const raw = String(text == null ? "" : text).trim();
  let v = null;
  try { v = JSON.parse(raw); } catch { /* said as it came */ }
  if (status === 200 && v && v.up === true) return { said: "The tunnel is up.", tone: "ok", prompt: null };
  if (status === 200 && v && v.tunnel) {
    const prompt = fleetTunnelPrompt(v.tunnel);
    const warden = prompt && prompt.wardenSaid ? ` The warden said: ${prompt.wardenSaid}` : "";
    // The warden declining, or not being there, hands the line over; it is not a failure.
    return { said: `The warden did not open it, so it is yours to run.${warden}`, tone: "", prompt };
  }
  const why = v && typeof v.error === "string" && v.error ? v.error : (raw || `the server answered ${status}`);
  return { said: `Not opened: ${why}`, tone: "bad", prompt: null };
}
