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
// because the bundle is one global scope, where a short name such as `cores` or `gb` is easily
// declared twice.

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

// GB from MiB as the rail's gauge lines say it, Disk's too (rail.js `GIB`): one decimal, kept when it
// is `.0` so the figures in the column line up, and whole from 100 GB.
const flRailGb = mib => (mib >= 102400 ? String(Math.round(mib / 1024)) : (mib / 1024).toFixed(1));

// The rail's memory gauge from `/api/fleet/resources`, beside CPU and drawn the same way: `mem_used`
// against `mem_total`, which is `MemTotal - MemAvailable` (`FleetResources`), so file cache the
// kernel hands back on demand is not counted and a quiet machine does not read as full. The hint
// says that, and how much of it the boxes and Docker hold (each cgroup's anonymous memory), the
// rest being skein, the sandbox's own services and the kernel. `none` when there is no machine.
export function fleetMemGauge(r) {
  if (!r || !(r.mem_total > 0)) {
    return { pct: 0, value: "no reading", hint: "the fleet sandbox has not answered", none: true };
  }
  const used = Math.max(0, Number(r.mem_used) || 0);
  const parts = [
    r.boxes > 0 && `${fleetGb(r.boxes)} GB of it held by the boxes`,
    r.docker > 0 && `${fleetGb(r.docker)} GB by Docker`,
  ].filter(Boolean);
  return {
    pct: flPct(used, r.mem_total),
    value: `${flRailGb(used)}/${flRailGb(r.mem_total)} GB`,
    hint: `${fleetGb(used)} of ${fleetGb(r.mem_total)} GB of the fleet sandbox's memory in use. File cache the kernel can take back is not counted`
      + (parts.length ? `; ${parts.join(" and ")}, and the rest by skein, the sandbox's services and the kernel` : "")
      + (r.stale ? ". The sandbox is not answering, so this is its last reading" : ""),
    none: false,
  };
}

// The memory bar across the Fleet page, under the cores bar: `null` with no machine, else
// `{ text, detail, segments }`. `loads` is `/api/fleet/load` (`BoxLoad`, bytes), `res`
// `/api/fleet/resources` (MiB). Segments, each `{ key, box, kind, mib, pct, hue, label, tip }`:
//
// * `box`: one per box measured, its anonymous memory (`BoxLoad::mem_anon`, what runs out, not its
//   file cache), in its colour, largest first;
// * `boxes`: the boxes together (`FleetResources::boxes`), drawn only before any box is measured;
// * `docker`: what Docker's containers hold, which no box's limit reaches;
// * `other`: the rest of what is in use, skein itself, the sandbox's services and the kernel;
// * `free`: what is left.
//
// `pct` is against the machine, or against the parts' sum when the readings, taken at different
// moments, add up past it.
export function fleetMemBar(res, loads) {
  const r = flObj(res);
  const total = r.mem_total > 0 ? r.mem_total : 0;
  if (!total) return null;
  const used = Math.max(0, Number(r.mem_used) || 0);
  const measured = flList(loads).filter(l => l && l.name && flNum(l.mem_anon) && l.mem_anon > 0)
    .map(l => ({ name: l.name, mib: l.mem_anon / 1048576, cache: flNum(l.mem_cache) ? l.mem_cache / 1048576 : 0 }))
    .sort((a, b) => b.mib - a.mib || (a.name < b.name ? -1 : 1));
  const segs = measured.map(b => ({
    key: `box:${b.name}`, box: b.name, kind: "box", mib: b.mib, hue: fleetBoxHue(b.name), label: `${b.name} · ${fleetGb(b.mib)} GB`,
    tip: `${b.name} holds ${fleetGb(b.mib)} GB` + (b.cache > 0 ? `, and ${fleetGb(b.cache)} GB of file cache the kernel can take back, not drawn` : ""),
  }));
  if (!segs.length && r.boxes > 0) {
    segs.push({ key: "boxes", box: "", kind: "boxes", mib: r.boxes, hue: null, label: `boxes · ${fleetGb(r.boxes)} GB`,
      tip: `the boxes hold ${fleetGb(r.boxes)} GB together; each box's share is drawn once the boxes are measured` });
  }
  const inBoxes = segs.reduce((a, s) => a + s.mib, 0);
  const docker = r.docker > 0 ? r.docker : 0;
  if (docker) segs.push({ key: "docker", box: "", kind: "docker", mib: docker, hue: null, label: `Docker · ${fleetGb(docker)} GB`,
    tip: `Docker's containers hold ${fleetGb(docker)} GB, which no box's limit reaches` });
  const other = Math.max(0, used - inBoxes - docker);
  if (other > 0) segs.push({ key: "other", box: "", kind: "other", mib: other, hue: null, label: "",
    tip: `${fleetGb(other)} GB held by skein, the sandbox's own services and the kernel` });
  const free = Math.max(0, total - Math.max(used, inBoxes + docker));
  if (free > 0) segs.push({ key: "free", box: "", kind: "free", mib: free, hue: null, label: "",
    tip: `${fleetGb(free)} of ${fleetGb(total)} GB free, counting file cache the kernel can take back as free` });
  const scale = Math.max(total, segs.reduce((a, s) => a + s.mib, 0));
  for (const s of segs) s.pct = (s.mib * 100) / scale;
  const n = measured.length;
  const detail = [
    n ? `${fleetGb(inBoxes)} GB held by ${n} box${n === 1 ? "" : "es"}` : r.boxes > 0 ? `${fleetGb(r.boxes)} GB held by the boxes` : "",
    docker ? `${fleetGb(docker)} GB by Docker` : "",
    r.workload_max > 0 ? `the boxes and Docker are meant to stay under ${fleetGb(r.workload_max)} GB together` : "",
  ].filter(Boolean).join(" · ");
  return { text: `${fleetGb(used)} of ${fleetGb(total)} GB in use`, detail, segments: segs };
}

// The page's subtitle: how many boxes and repos, and what the sandbox has.
export function fleetSummary(boxes, res, boxesRead) {
  const list = Array.isArray(boxes) ? boxes : [];
  const repos = new Set(list.map(b => b.repo).filter(Boolean)).size;
  const parts = boxesRead ? [
    `${list.length} box${list.length === 1 ? "" : "es"}`,
    `${repos} repo${repos === 1 ? "" : "s"}`,
  ] : [];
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
// then what is quiet, then what skein cannot tell about, then stopped.
const FLEET_STATE_ORDER = ["error", "attn", "waiting", "working", "ended", "idle", "unknown", "stale"];

// The colour each group's state word is drawn in.
const FLEET_TONES = { attn: "wait", error: "attn", waiting: "wait", working: "work", stale: "stop" };

// A running Claude box whose current session started without skein's mod (`engine_health`
// "absent", `signals::mod_load`, SKEIN-1381): whether Claude Code loads it is the account's to
// decide, and nothing else says it did not. Said on the row's hint line, where a start's step is,
// and only there: the box is not at fault, and its state and dot stay what the hooks and the
// screen say.
const FLEET_MOD_NOT_LOADED = "Mod not loaded: Claude Code started this session without skein's mod, "
  + "so the row is read from its hooks and the mod's features are off in it.";

// A box whose agent `claude --continue` could not reopen, so the session running is the new one
// skein started in its place (`resume_failed`, the exit status, SKEIN-1892). Said on the hint line
// after whatever else is there, and only there: the new session's state is its own.
const fleetResumeFailed = code => `New conversation: claude --continue exited ${code}, so the earlier `
  + "one was not reopened and anything it scheduled did not come back.";

// A box whose session started outside the signal wall without anyone choosing that (`signals`,
// "unscoped <why>", SKEIN-1901). Said on the hint line, as a restart that failed to resume is: the
// box works, and its state is its own. `no-skein` is the launcher's word for a fleet with no skein
// where every box looks for it; anything else is the kernel's reason, in the helper's words. The
// workshop box (`signals` "workshop") is outside the wall by design and gets no line. A running box
// whose launcher did not say (`signals` "unrecorded", SKEIN-1915) is not known to be behind the wall
// and says so, as `skein doctor`'s `signals` line does, rather than reading as a box behind it.
function fleetUnscoped(signals) {
  if (signals === "unrecorded") {
    return "Not known to be behind the signal wall: this box started before skein recorded which side "
      + "of the wall a box is on. Its next start puts it behind it.";
  }
  const m = /^unscoped(?: (.*))?$/.exec(typeof signals === "string" ? signals.trim() : "");
  if (!m) return "";
  const why = (m[1] || "").trim();
  const head = "Outside the signal wall: anything in this box can stop or kill skein and every other box.";
  if (why === "no-skein") {
    return `${head} There was no skein in the fleet's .skein folder when it started; install skein again, then restart this box.`;
  }
  if (!why) return head;
  return `${head} ${why[0].toUpperCase()}${why.slice(1)}${/[.!?]$/.test(why) ? "" : "."}`;
}

// A running box whose last start or relaunch brought it up and then stopped, at provisioning or
// after (SKEIN-1922, SKEIN-1923): the row's `failure` and `start` say so, on a box whose state is
// still its own. The box header's line (boxview.mjs's `boxStartUnfinished`) carries the reason;
// the row says where it stopped and what runs that step again, and only for the box that line is
// for. Only the whole box's start provisions, so restarting its agent would not.
function fleetStartUnfinished(b) {
  const state = (b && b.state) || "";
  if (!String((b && b.failure) || "").trim() || ["failed", "starting", "stale", "unknown"].includes(state)) return "";
  const st = b.start && typeof b.start === "object" && b.start.number > 0 ? b.start : null;
  const where = st ? ` at step ${st.number} of ${st.of} (${st.doing || st.step})` : "";
  return `Unfinished start: its last start stopped${where}, so its hooks may not report what it is doing. `
    + "Restart the whole box to run that step again.";
}

// A box's heavy jobs running with no turn of its agent on (`unattended_job`, SKEIN-1523: one the
// agent started in the background and stopped watching, or one still running after its turn ended).
// `{ short, since, count }`: the command of the one granted first, in two words, when it was granted
// (RFC 3339, aged here so the row does not change on every tick), and how many run. `now` is in
// milliseconds since the epoch. "" when there is none.
export function fleetUnattended(job, now) {
  if (!job || typeof job !== "object" || !(job.count > 0)) return "";
  const since = Date.parse(job.since || "");
  const time = Number.isFinite(since) && now >= since ? `, for ${fleetSpan((now - since) / 1000)}` : "";
  const what = `${job.short || "a command"}${time}`;
  return job.count === 1
    ? `A heavy job is still running though its agent's turn has ended: ${what}.`
    : `${job.count} heavy jobs are still running though its agent's turn has ended; the longest-running is ${what}.`;
}

// The same line while skein cannot read the heavy-job queue (`jobs_unread`): whether one runs is not
// known, which is not the same as none. Why, and what to do, is said once, above the Heavy jobs.
export const FLEET_JOBS_UNREAD = "Skein cannot read the queue of heavy jobs, so it cannot say whether this box is running one. Heavy jobs, above, says what to do.";

// One row per box, from `/api/boxes` joined with `/api/fleet/load` by name, in `by` order
// ("state" or "repo"; ties by name). `res` is `/api/fleet/resources`, the denominators for memory
// and for a disk with no share of its own. Each usage cell is `{ text, pct, hint }`, or null when
// nothing measured it. `engineState` is boxview.mjs's `boxEngineState`, the caller's to pass: a
// starting, failed or quiet box is said as what it is (`label`, `doing`, and `hint`, the step a start
// is on or stopped at and what to do), sorted with what it means, and measured, since it is up.
// A box `engineState` says nothing of has `FLEET_MOD_NOT_LOADED` as its hint where its mod did not load,
// and a running box whose last start did not finish has `fleetStartUnfinished` after that, any box
// whose resume failed `fleetResumeFailed` after the rest of its hint, and one outside the signal
// wall `fleetUnscoped` after that, and one whose heavy jobs run with no turn on `fleetUnattended` last,
// or `FLEET_JOBS_UNREAD` while the queue they are in cannot be read, unless the box is stopped.
// `stamp` is ago.mjs's `localStamp`, for when a box's disk was measured (`disk_at`).
// `now` ages a quiet box's engine and those jobs, in milliseconds since the epoch.
export function fleetRows(boxes, loads, res, { groupOf, labelOf, engineState, stamp, now = 0, by = "state" } = {}) {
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
      hint: (share ? `${fleetGb(l.disk_mb)} GB of this box's ${fleetGb(share)} GB share` : `${fleetGb(l.disk_mb)} GB on the disk every box shares`)
        + (stamp && b.disk_at ? ` · measured at ${stamp(b.disk_at, true)}` : ""),
    } : null;
    return {
      name: b.name,
      repo: b.repo || "",
      where: [b.repo, b.branch].filter(Boolean).join(" · "),
      group: g,
      label: e ? e.word : labelOf(b.state),
      tone: e ? ({ dim: "stop" }[e.tone] || e.tone) : FLEET_TONES[g] || "",
      // A stopped box says who stopped it (SKEIN-2008), ahead of the task it was on before.
      doing: (e && e.doing) || (stopped && b.stopped) || b.task || b.headline || "",
      hint: [
        e ? [e.step, e.todo].filter(Boolean).join(". ") : b.engine_health === "absent" ? FLEET_MOD_NOT_LOADED : "",
        fleetStartUnfinished(b),
        Number.isInteger(b.resume_failed) ? fleetResumeFailed(b.resume_failed) : "",
        fleetUnscoped(b.signals),
        fleetUnattended(b.unattended_job, now),
        b.jobs_unread && !stopped ? FLEET_JOBS_UNREAD : "",
      ].filter(Boolean).map((t, i, all) => (i < all.length - 1 && !/[.!?]$/.test(t) ? `${t}.` : t)).join(" "),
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

// The loops skein runs by itself, from the stream's `reconcilers` (or `/api/reconcilers`, each a
// `reconcile::Status`; SKEIN-1523): one line each, `{ name, keeps, said, tone, ago }`. `said` is
// "ok", or the failure in the reconciler's own words with how many passes in a row failed; `ago`
// is how long since its last pass ended, at `now` (ms). A reconciler that has not finished a pass
// says so rather than look like one that passed. `why` is said as is for a loop that runs by itself
// rather than on the registry's clock, and is "" for the others.
export function fleetReconcilers(list, now) {
  if (!Array.isArray(list)) return [];
  return list.filter(r => r && typeof r.name === "string").map(r => {
    const ended = Date.parse(r.last_ended || "");
    const ago = Number.isFinite(ended) ? `${fleetSpan(Math.max(0, now - ended) / 1000)} ago` : "";
    let said, tone;
    if (r.last === "failed") {
      const times = r.failures > 1 ? ` (${r.failures} times in a row)` : "";
      said = `failed${times}: ${r.error || "it gave no reason"}`;
      tone = "fail";
    } else if (r.last === "ok") {
      said = "ok";
      tone = "pass";
    } else {
      said = r.running ? "running its first pass" : "not run yet";
      tone = "";
    }
    return { name: r.name, keeps: String(r.keeps || ""), said, tone, ago, why: String(r.why || "") };
  });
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

// The heavy jobs, from `/api/fleet/jobs` (`jobs::FleetView`), as four views of one list (SKEIN-1996):
// the cores bar across the top of the page (`fleetCoresBar`), the queue under it (`fleetQueue`),
// each box's own jobs on its row (`fleetBoxJobs`), and the rail's count (`fleetRailCount`). What
// ended in the last hour is `fleetFinished`. A running job is `granted`; one sent to another machine
// is `sent` (SKEIN-1744) and holds no cores here; every other row of `jobs` waits, in the order the
// queue will start them.

const flObj = x => (x && typeof x === "object" ? x : {});
const flList = x => (Array.isArray(x) ? x : []);
const flRunning = j => j.state === "granted";
const flWaiting = j => j.state !== "granted" && j.state !== "sent";
// A job's command in two words, as the queue shortened it.
const flShort = j => j.short || String(j.command || "").split(" ").slice(0, 2).join(" ") || j.id;
// Whose a job is: another machine's job, run here in its visiting box (SKEIN-1744), as skein
// recorded it, rather than the visiting box's own name.
const flWhere = j => j.from || [j.box, j.repo].filter(Boolean).join(" · ");
const flGranted = j => j.granted_cores || j.cores || 0;

// The hues a box's colour is drawn from: spread round the wheel, without the red that means
// "needs you" on this page.
const FLEET_HUES = [212, 158, 272, 38, 188, 318, 96, 246, 58, 132, 292, 14];

// A box's colour on the cores bar and its row, as a hue in degrees: the same for the same name
// whatever else is running, so a box keeps its colour from one reading to the next. Two boxes may
// share one when there are more boxes than hues, or by chance.
export function fleetBoxHue(name) {
  let h = 2166136261;
  for (const c of String(name || "")) h = Math.imul(h ^ c.codePointAt(0), 16777619) >>> 0;
  return FLEET_HUES[h % FLEET_HUES.length];
}

// A guess at a span, said as `skein-job` says it while a job waits (`roughly` in
// src/plugin/bin/skein-job): `under a minute`, `about 5m`, `about 1h20m`.
export function fleetRoughly(secs) {
  const m = Math.round((Number(secs) || 0) / 60);
  if (m < 1) return "under a minute";
  if (m < 60) return `about ${m}m`;
  return `about ${Math.floor(m / 60)}h${String(m % 60).padStart(2, "0")}m`;
}

// The cores bar: `null` when nothing says how many cores the machine has, else
// `{ cores, text, detail, segments }`. `cores` is the queue's (`FleetView::cores`), or the
// machine's from `/api/fleet/resources` before the queue has said. Each segment is
// `{ key, box, kind, cores, pct, hue, label, tip }`, in the order drawn:
//
// * `job`: a running job, as wide as its grant, in its box's colour;
// * `idle`: a running job measured idle, whose cores the queue lends to waiting jobs
//   (`FleetJob::idle_secs`);
// * `spare`: cores a job uses past its grant, drawn after it. The queue caps a job at its grant
//   while another job runs or waits (`cgroup::cap`), so this is a job alone using what nobody
//   else wants;
// * `free`: what is left, one segment.
//
// `pct` is against the bar, which is the machine's cores, or more when grants past the machine's
// count (an idle job's cores lent and taken back) say so. `text` is the scale: the cores in use on
// the whole machine (`FleetView::busy`, what the queue starts jobs on), or the cores granted when
// there is no reading yet. `detail` says how many are granted and to how many jobs.
export function fleetCoresBar(view, res) {
  const v = flObj(view);
  const r = flObj(res);
  const cores = v.cores > 0 ? v.cores : r.cpus > 0 ? r.cpus : 0;
  if (!cores) return null;
  const segs = [];
  let granted = 0, idle = 0, spare = 0, count = 0;
  for (const j of flList(v.jobs).filter(flRunning)) {
    const n = flGranted(j);
    if (!(n > 0)) continue;
    count++;
    granted += n;
    const cmd = flShort(j);
    const isIdle = flNum(j.idle_secs);
    if (isIdle) idle += n;
    const hue = fleetBoxHue(j.box);
    const facts = [
      `${flCores(n)} granted` + (flNum(j.using) ? `, ${j.using.toFixed(1)} used` : ""),
      isIdle ? `idle ${fleetSpan(j.idle_secs)}, so its cores are lent to waiting jobs` : "",
      `running ${fleetSpan(j.secs)}`,
    ].filter(Boolean);
    segs.push({
      key: `${j.box}/${j.id}`, box: j.box, kind: isIdle ? "idle" : "job", cores: n, hue,
      label: `${j.box} · ${cmd}`, tip: `${flWhere(j)}: ${j.command || cmd} · ${facts.join(" · ")}`,
    });
    const over = flNum(j.using) ? Math.floor((j.using - n) * 10) / 10 : 0;
    if (over >= 0.1) {
      spare += over;
      segs.push({
        key: `${j.box}/${j.id}+`, box: j.box, kind: "spare", cores: over, hue, label: "",
        tip: `${j.box}'s ${cmd} is using ${over.toFixed(1)} more cores than its grant: spare cores, lent while no other job runs or waits`,
      });
    }
  }
  const free = Math.max(0, cores - granted - spare);
  if (free > 0) segs.push({ key: "free", box: "", kind: "free", cores: free, hue: null, label: "", tip: `${+free.toFixed(1)} of ${cores} cores not granted to any job` });
  const scale = Math.max(cores, granted + spare);
  for (const s of segs) s.pct = (s.cores * 100) / scale;
  const busy = flNum(v.busy) ? Math.max(0, v.busy) : null;
  const text = busy != null ? `${busy.toFixed(1)} of ${cores} cores in use` : `${granted} of ${cores} cores granted`;
  const detail = !count ? "no heavy job is running"
    : [
      `${granted} granted to ${count} job${count === 1 ? "" : "s"}`,
      idle ? `${idle} of them lent by idle jobs` : "",
      spare ? `${+spare.toFixed(1)} spare in use` : "",
    ].filter(Boolean).join(", ");
  return { cores, text, detail, segments: segs };
}

// The queue under the bar, from the first job to start to the last: `{ lines, stale }`. Each line is
// `{ key, box, id, n, cmd, command, where, head, why, when, line, front, hue }`: `head` is whose it
// is, what it runs, what it wants and how long it has waited; `why` is the queue's own reason
// (`FleetJob::reason`), after "moved to the front by you" when the owner did; `when` is roughly when
// it starts, said as `skein-job` says it (`fleetRoughly`), naming the running job whose usual end it
// waits for. `front` says whether Start first would do anything: not for a job already moved
// there and still first. `stale` is the queue not running (`running: false`).
export function fleetQueue(view) {
  const v = flObj(view);
  const jobs = flList(v.jobs);
  const lines = jobs.filter(flWaiting).map((j, i) => {
    const n = Number.isInteger(j.position) && j.position > 0 ? j.position : i + 1;
    const cmd = flShort(j);
    const wants = j.min && j.min < j.cores ? `wants ${j.min}–${j.cores} cores` : `wants ${flCores(j.cores)}`;
    const head = [j.from || j.box, cmd, wants, `waiting ${fleetSpan(j.secs)}`].join(" · ");
    const why = [j.fronted ? "moved to the front by you" : "", j.reason || ""].filter(Boolean).join(" · ");
    let when = "";
    if (flNum(j.start_secs)) {
      // The rough start is when one running job is expected to end (`jobs::rough_start`), so the
      // job whose usual end it is holds the cores this one waits for, and is named.
      const holder = jobs.find(h => flRunning(h) && flNum(h.expect_secs)
        && Math.max(0, h.expect_secs - (h.secs | 0)) === j.start_secs);
      when = `likely to start in ${fleetRoughly(j.start_secs)}` + (holder ? `, when ${holder.box}'s ${flShort(holder)} ends` : "");
    }
    return {
      key: `${j.box}/${j.id}`, box: j.box, id: j.id, n, cmd, command: j.command || "", where: flWhere(j),
      head, why, when, line: [head, why, when].filter(Boolean).join(" · "),
      front: j.state === "waiting" && !(j.fronted && n === 1), hue: fleetBoxHue(j.box),
    };
  });
  return { lines, stale: v.running === false };
}

// Each box's heavy jobs for its row in the box table: `{ <box>: [line…] }`, running ones first,
// then those waiting in the order they go. A line is `{ key, box, id, kind, cmd, command, text,
// hue }`, `kind` "running", "sent" (running on another machine, which holds no cores here) or
// "waiting". A running line says its cores, how long it has run, and when it usually ends; a waiting
// one its place in the queue, what it wants and how long it has waited.
export function fleetBoxJobs(view) {
  const jobs = flList(flObj(view).jobs);
  const out = {};
  const add = (j, kind, parts) => {
    (out[j.box] = out[j.box] || []).push({
      key: `${j.box}/${j.id}`, box: j.box, id: j.id, kind, cmd: flShort(j), command: j.command || "",
      text: parts.filter(Boolean).join(" · "), hue: fleetBoxHue(j.box),
    });
  };
  for (const j of jobs.filter(flRunning)) {
    const n = flGranted(j);
    add(j, "running", [
      `${flCores(n)}` + (flNum(j.using) ? `, ${j.using.toFixed(1)} used` : ""),
      flNum(j.idle_secs) ? `idle ${fleetSpan(j.idle_secs)}, its cores lent` : "",
      j.mem_mib > 0 ? `${j.mem_measured ? "" : "~"}${fleetGb(j.mem_mib)} GB` : "",
      `running ${fleetSpan(j.secs)}`,
      flNum(j.expect_secs) && j.expect_secs > j.secs ? `usually ends in about ${fleetSpan(j.expect_secs - j.secs)}` : "",
    ]);
  }
  for (const j of jobs.filter(j => j.state === "sent")) {
    add(j, "sent", [
      `running on ${j.on || "another machine"}`,
      !flNum(j.quiet_secs) ? ""
        : j.refused ? `it has refused to say how the job is for ${fleetSpan(j.quiet_secs)}: ${j.refused}`
        : `no answer from it for ${fleetSpan(j.quiet_secs)}`,
      fleetSpan(j.secs),
    ]);
  }
  for (const [i, j] of jobs.filter(flWaiting).entries()) {
    const n = Number.isInteger(j.position) && j.position > 0 ? j.position : i + 1;
    add(j, "waiting", [
      `${flOrdinal(n)} in the queue`,
      j.min && j.min < j.cores ? `wants ${j.min}–${j.cores} cores` : `wants ${flCores(j.cores)}`,
      `waiting ${fleetSpan(j.secs)}`,
    ]);
  }
  return out;
}

// The rail's note beside Fleet: "3 running · 2 waiting", either half alone when the other is none,
// and "" when nothing runs or waits. A job sent to another machine counts as running.
export function fleetRailCount(view) {
  const jobs = flList(flObj(view).jobs);
  const running = jobs.filter(j => !flWaiting(j)).length;
  const waiting = jobs.length - running;
  return [running ? `${running} running` : "", waiting ? `${waiting} waiting` : ""].filter(Boolean).join(" · ");
}

// What ended in the last hour, the most recent first, each `{ key, box, id, cmd, command, where,
// end, tone, rest, line, ago }`: `end` is how it ended ("Passed", "Failed (exit 2)"), `tone` its
// colour, `rest` the line after it, so the page can colour the one word, and `ago` "14 min ago".
export function fleetFinished(view) {
  return flList(flObj(view).finished).map(j => {
    const end = fleetEnd(j);
    const parts = [];
    const u = j.used && typeof j.used === "object" ? j.used : null;
    parts.push(`${flCores(flGranted(j))} asked` + (u && flNum(u.avg_cores) ? `, ${u.avg_cores.toFixed(1)} used` : ""));
    if (u && u.peak_mem_mib > 0) parts.push(`${fleetGb(u.peak_mem_mib)} GB`);
    parts.push(fleetSpan(j.secs));
    return {
      key: `${j.box}/${j.id}`, box: j.box, id: j.id, cmd: flShort(j), command: j.command || "", where: flWhere(j),
      end: end.word, tone: end.tone, rest: parts.join(" · "), line: [end.word, ...parts].join(" · "),
      ago: flNum(j.ended_secs) ? `${fleetSpan(j.ended_secs)} ago` : "",
    };
  });
}

// What the sandbox's pulse says, from `/api/fleet/jobs` (`sandbox`, `answered`; SKEIN-1613):
// `null` while there is nothing to say, else `{ tone, title, text, todo }`. `tone` is "attn" while
// the sandbox is not answering and "" for what happened and is over. A stall still going outranks
// a pause that ended; one pause is said as itself, several in the hour are counted, because a
// sandbox paused again and again is running slowly rather than asleep.
export function fleetSandbox(view) {
  const v = view && typeof view === "object" ? view : {};
  const s = v.sandbox && typeof v.sandbox === "object" ? v.sandbox : {};
  const recent = Array.isArray(s.recent) ? s.recent.filter(h => h && flNum(h.secs)) : [];
  if (flNum(s.stalled_secs)) {
    return {
      tone: "attn",
      title: "The sandbox is not answering",
      text: `skein looks at the sandbox every 2 seconds to start and end heavy jobs, and its last look has not come back for ${fleetSpan(s.stalled_secs)}. `
        + "Until it does, no job starts or ends, and what this page shows may be out of date.",
      todo: `If it lasts more than a few minutes, check on your computer that the sandbox is still running${typeof v.status === "string" && v.status ? ` (${v.status})` : ""}.`,
    };
  }
  if (v.answered === false) {
    return {
      tone: "attn",
      title: "The sandbox did not answer",
      text: "skein could not read the heavy jobs from the sandbox within 2 seconds, so this page may be out of date. It asks again in a few seconds.",
      todo: "",
    };
  }
  const pauses = recent.filter(h => h.kind === "paused");
  const stalls = recent.filter(h => h.kind === "stalled");
  if (pauses.length > 1) {
    const total = pauses.reduce((n, h) => n + h.secs, 0);
    return {
      tone: "",
      title: `The sandbox was paused ${pauses.length} times in the last hour`,
      text: `${fleetSpan(total)} in all, most recently for ${fleetSpan(pauses[0].secs)}, ${fleetSpan(pauses[0].ago_secs)} ago. `
        + "Nothing in it ran while it was paused, so boxes and jobs took that much longer.",
      todo: "If your computer was not asleep, it may be short of memory or saving energy; either can pause the sandbox.",
    };
  }
  if (pauses.length === 1) {
    const h = pauses[0];
    return {
      tone: "",
      title: `The sandbox was paused for ${fleetSpan(h.secs)}, ${fleetSpan(h.ago_secs)} ago`,
      text: "Nothing in it ran meanwhile; boxes and jobs carried on where they were when it came back.",
      todo: "Usually this is your computer sleeping. If it was not, it may be short of memory or saving energy.",
    };
  }
  if (stalls.length) {
    const h = stalls[0];
    return {
      tone: "",
      title: `The sandbox did not answer for ${fleetSpan(h.secs)}, ${fleetSpan(h.ago_secs)} ago`,
      text: "No job started or ended meanwhile. It answers again now.",
      todo: "",
    };
  }
  return null;
}
