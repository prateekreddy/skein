// The Fleet page (SKEIN-1594) and the rail's CPU gauge (SKEIN-1588), as data: what each row and line
// says, worked out here so node can test it, and drawn by `src/web/next/fleet.js` and `rail.js`.
//
// **Three routes, no store of its own.** Every box is `/api/boxes`; what each one uses now is
// `/api/fleet/load` (`fleet::box_loads`: CPU over half a second, anonymous memory, disk against the
// box's share); the machine is `/api/fleet/resources`; the heavy jobs are `/api/fleet/jobs`, what
// the queue's last tick wrote (`jobs::fleet_view`): running, then waiting in the order they go,
// then `finished`, what ended in the last hour.
//
// **A figure nobody measured is blank, never zero.** A stopped box has no cgroup, a box the load
// reading missed has no row there, and both draw an empty cell: zero would say "measured, idle".
//
// The drawn screen is ~/shared/skein-notes/product-review/ux/sketch-source/fleet.mjs. Its machines
// list has nothing to read yet, since there is one machine, so it is not drawn rather than drawn
// from nothing. A finished job's pass or fail is its exit status (`fleetEnd`).
//
// Leaf functions only (cockpit/build.mjs concatenates this file into the page's one script):
// `groupOf` and `labelOf` are the caller's to pass. Every name here starts with `fleet` or `fl`,
// because the bundle is one global scope and `jobs.mjs` already declares `cores` and `gb`.

const flNum = x => typeof x === "number" && Number.isFinite(x);

// GB from MiB: one decimal under 100, whole above, and no trailing `.0`.
export function fleetGb(mib) {
  const g = (Number(mib) || 0) / 1024;
  const s = g >= 100 ? String(Math.round(g)) : g.toFixed(1);
  return s.endsWith(".0") ? s.slice(0, -2) : s;
}

const flPct = (n, d) => (d > 0 ? Math.max(0, Math.min(100, (n * 100) / d)) : 0);

// The rail's CPU gauge from `/api/fleet/resources`: the cores in use now, against the machine's
// (`FleetResources::cpu_busy`, the very reading the heavy-job queue admits on). `none` when there is
// nothing to draw: no machine, or no recent reading. Never the load average, which counted tasks
// waiting for a core and decayed over a minute, so the gauge disagreed with the queue.
export function fleetCpuGauge(r) {
  if (!r || !(r.cpus > 0)) {
    return { pct: 0, value: "no reading", hint: "the fleet sandbox has not answered", none: true };
  }
  if (!flNum(r.cpu_busy)) {
    return {
      pct: 0, value: "no reading", none: true,
      hint: `skein has not read the machine's CPU in the last 10 seconds (${r.cpus} cores)`,
    };
  }
  const busy = Math.max(0, r.cpu_busy);
  return {
    pct: flPct(busy, r.cpus),
    value: `${busy.toFixed(1)}/${r.cpus} cores`,
    hint: `${busy.toFixed(1)} of ${r.cpus} cores in use over the last 2 seconds — the reading the heavy-job queue starts jobs on`,
    none: false,
  };
}

// The page's subtitle: how many boxes and repos, and what the sandbox has.
export function fleetSummary(boxes, res) {
  const list = Array.isArray(boxes) ? boxes : [];
  const repos = new Set(list.map(b => b.repo).filter(Boolean)).size;
  const parts = [
    `${list.length} box${list.length === 1 ? "" : "es"}`,
    `${repos} repo${repos === 1 ? "" : "s"}`,
  ];
  const r = res || {};
  const has = [
    r.cpus > 0 && `${r.cpus} cores`,
    r.mem_total > 0 && `${fleetGb(r.mem_total)} GB`,
    r.disk_total > 0 && `${fleetGb(r.disk_total)} GB disk`,
  ].filter(Boolean);
  if (has.length) parts.push(`sandbox of ${has.join(", ")}`);
  return parts.join(" · ");
}

// Which order the groups go in when the page is sorted by state: what needs you first, then work,
// then what is quiet, then stopped.
const FLEET_STATE_ORDER = ["error", "attn", "waiting", "working", "done", "ended", "idle", "stale"];

// The colour each group's state word is drawn in.
const FLEET_TONES = { attn: "wait", error: "attn", waiting: "wait", working: "work", stale: "stop" };

// One row per box, from `/api/boxes` joined with `/api/fleet/load` by name, in `by` order
// ("state" or "repo"; ties by name). `res` is `/api/fleet/resources`, the denominators for memory
// and for a disk with no share of its own. Each usage cell is `{ text, pct, hint }`, or null when
// nothing measured it. `engineState` is boxview.mjs's `boxEngineState`, the caller's to pass: a
// starting, failed or quiet box is said as what it is (`label`, `doing`, and `hint`, the step a start
// is on or stopped at and what to do), sorted with what it means, and measured, since it is up.
// `now` ages a quiet box's engine, in milliseconds since the epoch.
export function fleetRows(boxes, loads, res, { groupOf, labelOf, engineState, now = 0, by = "state" } = {}) {
  const r = res || {};
  const byName = new Map((Array.isArray(loads) ? loads : []).map(l => [l.name, l]));
  const memOf = r.workload_max > 0 ? r.workload_max : r.mem_total;
  const rows = (Array.isArray(boxes) ? boxes : []).map(b => {
    const e = engineState ? engineState(b, now) : null;
    const g = e ? e.group : groupOf(b.state);
    const l = byName.get(b.name);
    const stopped = g === "stale" || !l;
    const cpu = l && flNum(l.cores) ? {
      text: l.cores.toFixed(1),
      pct: flPct(l.cores, r.cpus),
      hint: `${l.cores.toFixed(1)} cores in use over the last half second${r.cpus ? `, of the machine's ${r.cpus}` : ""}`,
    } : null;
    const memMib = l && flNum(l.mem_anon) ? l.mem_anon / 1048576 : null;
    const mem = memMib == null ? null : {
      text: `${fleetGb(memMib)} GB`,
      pct: flPct(memMib, memOf),
      hint: `${fleetGb(memMib)} GB held` + (flNum(l.mem_cache) && l.mem_cache > 0 ? `, and ${fleetGb(l.mem_cache / 1048576)} GB of file cache the kernel can take back` : "")
        + (memOf ? ` · the bar is against the ${fleetGb(memOf)} GB every box shares` : ""),
    };
    const share = l && l.disk_limit_mb > 0 ? l.disk_limit_mb : 0;
    const disk = l && l.disk_mb > 0 ? {
      text: share ? `${fleetGb(l.disk_mb)} / ${fleetGb(share)} GB` : `${fleetGb(l.disk_mb)} GB`,
      pct: flPct(l.disk_mb, share || r.disk_total),
      hint: share ? `${fleetGb(l.disk_mb)} GB of this box's ${fleetGb(share)} GB share` : `${fleetGb(l.disk_mb)} GB on the disk every box shares`,
    } : null;
    return {
      name: b.name,
      repo: b.repo || "",
      where: [b.repo, b.branch].filter(Boolean).join(" · "),
      group: g,
      label: e ? e.word : g === "stale" ? "stopped" : labelOf(b.state),
      tone: e ? ({ dim: "stop" }[e.tone] || e.tone) : FLEET_TONES[g] || "",
      doing: (e && e.doing) || b.task || b.headline || "",
      hint: e ? [e.step, e.todo].filter(Boolean).join(". ") : "",
      cpu: stopped ? null : cpu,
      mem: stopped ? null : mem,
      disk,
      age: b.age || "",
    };
  });
  const rank = g => { const i = FLEET_STATE_ORDER.indexOf(g); return i < 0 ? FLEET_STATE_ORDER.length : i; };
  const name = (a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
  rows.sort(by === "repo"
    ? (a, b) => (a.repo < b.repo ? -1 : a.repo > b.repo ? 1 : 0) || name(a, b)
    : (a, b) => rank(a.group) - rank(b.group) || name(a, b));
  return rows;
}

// A span of seconds, short: `40s`, `3 min`, `2 h 5 min`.
export function fleetSpan(secs) {
  const s = Math.max(0, Math.round(Number(secs) || 0));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.round(s / 60)} min`;
  const h = Math.floor(s / 3600), m = Math.round((s % 3600) / 60);
  return m ? `${h} h ${m} min` : `${h} h`;
}

const flOrdinal = n => {
  const t = n % 100, d = n % 10;
  return `${n}${t >= 11 && t <= 13 ? "th" : d === 1 ? "st" : d === 2 ? "nd" : d === 3 ? "rd" : "th"}`;
};
const flCores = n => (n === 1 ? "1 core" : `${n | 0} cores`);

// What a finished job's state means to the owner. A job that ran to the end carries the status its
// command exited with (`exit`, SKEIN-1633), so it passed or failed; one whose wrapper did not say
// only "ended".
const FLEET_ENDS = { done: "Ended", stopped: "Stopped by you", cancelled: "Cancelled", gone: "Gone" };

// How a finished job ended, in words, and its colour: `pass`, `fail` or "".
export function fleetEnd(j) {
  if (j && j.state === "done" && Number.isInteger(j.exit)) {
    return j.exit === 0 ? { word: "Passed", tone: "pass" } : { word: `Failed (exit ${j.exit})`, tone: "fail" };
  }
  return { word: FLEET_ENDS[j && j.state] || String((j && j.state) || "Ended"), tone: "" };
}

// The heavy-jobs column from `/api/fleet/jobs`: `{ head, running, waiting, finished, stale }`, each
// line `{ key, box, id, cmd, command, where, line, first, ago }`. `first` is the waiting job's
// place ("1st"), drawn in the colour of waiting; `ago` is a finished job's "14 min ago". A finished
// line also has `end`, how it ended ("Passed", "Failed (exit 2)"), its `tone`, and `rest`, the line
// after it, so the page can colour the one word.
export function fleetJobs(view) {
  const v = view && typeof view === "object" ? view : {};
  const jobs = Array.isArray(v.jobs) ? v.jobs : [];
  const line = j => ({
    key: `${j.box}/${j.id}`,
    box: j.box,
    id: j.id,
    cmd: j.short || String(j.command || "").split(" ").slice(0, 2).join(" ") || j.id,
    command: j.command || "",
    where: [j.box, j.repo].filter(Boolean).join(" · "),
  });
  const running = jobs.filter(j => j.state === "granted").map(j => {
    const parts = [];
    const granted = j.granted_cores || j.cores;
    parts.push(`${flCores(granted)} granted` + (flNum(j.using) ? `, ${j.using.toFixed(1)} used` : ""));
    if (flNum(j.idle_secs)) parts.push(`idle ${fleetSpan(j.idle_secs)}, its cores lent`);
    if (j.mem_mib > 0) parts.push(`${j.mem_measured ? "" : "~"}${fleetGb(j.mem_mib)} GB`);
    parts.push(fleetSpan(j.secs));
    if (flNum(j.expect_secs) && j.expect_secs > j.secs) parts.push(`usually ends in about ${fleetSpan(j.expect_secs - j.secs)}`);
    return { ...line(j), line: parts.join(" · "), first: "", ago: "" };
  });
  const waiting = jobs.filter(j => j.state !== "granted").map(j => {
    const parts = [];
    if (j.reason) parts.push(j.reason);
    else parts.push(j.min && j.min < j.cores ? `needs ${j.min}–${j.cores} cores` : `needs ${flCores(j.cores)}`);
    if (flNum(j.start_secs)) {
      // The rough start is when one running job is expected to end (`jobs::rough_start`), so the
      // job whose usual end it is holds the cores this one waits for, and is named.
      const holder = jobs.find(h => h.state === "granted" && flNum(h.expect_secs)
        && Math.max(0, h.expect_secs - (h.secs | 0)) === j.start_secs);
      const when = j.start_secs < 60 ? "within a minute" : `in about ${fleetSpan(j.start_secs)}`;
      parts.push(holder ? `starts when ${holder.box}'s ${holder.short || holder.id} ends, ${when}` : `starts ${when}`);
    }
    parts.push(`waiting ${fleetSpan(j.secs)}`);
    return { ...line(j), line: parts.join(" · "), first: j.position ? flOrdinal(j.position) : "", ago: "" };
  });
  const finished = (Array.isArray(v.finished) ? v.finished : []).map(j => {
    const end = fleetEnd(j);
    const parts = [];
    const u = j.used && typeof j.used === "object" ? j.used : null;
    parts.push(`${flCores(j.granted_cores || j.cores)} asked` + (u && flNum(u.avg_cores) ? `, ${u.avg_cores.toFixed(1)} used` : ""));
    if (u && u.peak_mem_mib > 0) parts.push(`${fleetGb(u.peak_mem_mib)} GB`);
    parts.push(fleetSpan(j.secs));
    return {
      ...line(j), end: end.word, tone: end.tone, rest: parts.join(" · "), line: [end.word, ...parts].join(" · "), first: "",
      ago: flNum(j.ended_secs) ? `${fleetSpan(j.ended_secs)} ago` : "",
    };
  });
  const head = v.cores > 0 ? `${v.granted | 0} of ${v.cores} cores granted` + (v.lent | 0 ? `, ${v.lent | 0} lent` : "") : "";
  return { head, running, waiting, finished, stale: v.running === false };
}
