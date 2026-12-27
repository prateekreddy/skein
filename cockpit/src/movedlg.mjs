// The "Move to another machine" dialog's words (`docs/designs/move-a-repo.md`, screen 13, build
// item 6): where it can go, what goes with its size, the warning when work is in flight, the five
// steps and how far they are, and the passphrase a file is sealed with. Leaf functions only, like
// every module here; the dialog is src/web/next/repo-move.js.

// Each paired machine as the To list draws it, from `GET /api/machine/peers`'s rows (`heard` is
// what this machine last heard from it). A machine that holds no repos, did not answer when last
// asked, or runs another protocol is listed but cannot be picked, and says why. `ago` is
// fleetset.mjs's `fleetAgo`.
//   -> [{ id, name, ok, says }]
export function moveTargets(peers, protocol, ago) {
  return (Array.isArray(peers) ? peers : []).map(p => {
    const name = p.name || p.fleet_id;
    const heard = p.heard || {};
    const st = heard.status;
    const row = { id: p.fleet_id, name, ok: false, says: "" };
    if (heard.missed) {
      row.says = `Not reachable from here: ${heard.missed}${st && heard.ago != null ? ` · seen ${ago(heard.ago)} ago` : ""}`;
      return row;
    }
    if (!st) {
      row.says = "Not heard from yet.";
      return row;
    }
    if (protocol != null && st.protocol !== protocol) {
      row.says = "Runs a different skein. Update both machines to move a repo between them.";
      return row;
    }
    if (!st.holds_repos) {
      row.says = "Takes jobs only. Turn on Holds repos and boxes there to move a repo to it.";
      return row;
    }
    const seen = heard.ago == null ? "" : ` · seen ${ago(heard.ago)} ago`;
    row.ok = true;
    row.says = `${st.cores || 0} cores${st.arch ? ` · ${st.arch}` : ""}${seen}`;
    return row;
  });
}

// The agents of repo `id` mid-turn and its heavy jobs running, from the box list and
// `GET /api/fleet/jobs`, and the warning they make (owner's answer 3: waiting is the first choice).
// `says` is "" when nothing is in flight.
//   -> { agents: [name], jobs: n, says }
export function moveInFlight(boxes, jobs, id, groupOf) {
  const agents = (Array.isArray(boxes) ? boxes : [])
    .filter(b => b && b.repo === id && groupOf(b.state) === "working")
    .map(b => b.name);
  const list = jobs && Array.isArray(jobs.jobs) ? jobs.jobs : [];
  const held = list.filter(j => j && j.repo === id && j.state === "granted");
  const running = held.length;
  const parts = [];
  if (agents.length) parts.push(`${agents.length} agent${agents.length === 1 ? " is" : "s are"} mid-turn (${agents.join(", ")})`);
  if (running) parts.push(`${running} heavy job${running === 1 ? " is" : "s are"} running (${[...new Set(held.map(j => j.box))].join(", ")})`);
  const says = parts.length
    ? `${parts.join(" and ")}. They are stopped at step 1. Wait for them, or move now and lose the turn in progress.`
    : "";
  return { agents, jobs: running, says };
}

// What goes, as ticks with sizes, from `GET /api/repos/<id>/move-plan`; the caches only when
// ticked. `total` is what will be written.
//   -> { rows: [{ key, label, size, fixed, on, says }], total, free, tight }
export function moveGoes(plan, caches) {
  if (!plan) return { rows: [], total: "", free: "", tight: false };
  const n = plan.boxes.length;
  const rows = [
    { key: "boxes", label: n ? `${n} box${n === 1 ? "" : "es"} with their work` : "No boxes", size: plan.boxes_total.size, fixed: true, on: true,
      says: n ? `${plan.boxes.map(b => `${b.key} (${b.size})`).join(", ")}: checkouts, branches, unpushed commits, uncommitted files, conversations.` : "" },
    { key: "shared", label: "The shared folder", size: plan.shared.size, fixed: true, on: true, says: "With the repo's mirror and store." },
    { key: "memories", label: "Memories and rules", size: plan.memories.size, fixed: true, on: true, says: "" },
    { key: "settings", label: "The repo's settings", size: "", fixed: true, on: true, says: "" },
    { key: "caches", label: "Download caches", size: plan.caches.size, fixed: false, on: !!caches, says: "They rebuild by themselves; leaving them out is faster." },
  ];
  const total = caches ? plan.total_with_caches : plan.total;
  const free = plan.free ? plan.free.size : "";
  // A move by file writes the bundle and then its sealed copy beside it.
  const tight = !!plan.free && plan.free.bytes < total.bytes * 2;
  return { rows, total: total.size, free, tight };
}

// The five steps on the right, each ticked as it is done, for a move to `to` (a machine's name,
// or "" for a file) at `stage` (`GET /api/repos/<id>/move-progress`'s, or "" before it starts).
// Steps 3 and 4 of a move by file happen on the other machine, after its import, and say so. A
// move to a machine packs and sends at step 2, is checked there at 3 (`check`, once the whole
// stream has gone) and started there at 4 (`start`, once its code is back here).
//   -> [{ text, done, now, there }]
export function moveSteps(to, stage, size) {
  const at = { "": 0, stop: 1, pack: 2, seal: 2, send: 2, check: 3, start: 4, done: 6, failed: 0, cancelled: 0 }[stage || ""] || 0;
  const file = !to;
  const steps = [
    { text: "Stop its boxes here" },
    { text: file ? `Write the file, sealed with your passphrase${size ? ` (about ${size})` : ""}` : `Copy to ${to}${size ? ` (about ${size})` : ""}` },
    { text: file ? "Check the copy there: on the other machine, Settings, Import a repo from a file" : `Check the copy on ${to}`, there: file },
    { text: file ? "Start its boxes there, once this page records the code its import ends with" : `Start its boxes on ${to}`, there: file },
    { text: "Keep the copy here, switched off" },
  ];
  return steps.map((s, i) => {
    const n = i + 1;
    // By file, this machine's part ends with the file written: steps 1, 2 and 5.
    const done = file ? (stage === "done" ? !s.there : n < at) : n < at;
    return { text: s.text, done, now: !done && n === at && !s.there, there: !!s.there };
  });
}

// Why the passphrase typed twice will not do, or "" when it will (owner's answer 2: a file is
// always sealed, and the same passphrase is typed in the other cockpit).
export function movePassProblem(first, second) {
  if (!first) return "Type a passphrase. You type it again on the other machine to open the file.";
  if (first.length < 8) return "Use at least 8 characters: the file holds conversations and .env files.";
  if (first !== second) return "The two passphrases differ.";
  return "";
}
