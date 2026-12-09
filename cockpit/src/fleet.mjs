// The rail's CPU gauge (SKEIN-1588), as data: what it says, worked out here so node can test it,
// and drawn by `src/web/next/rail.js`.
//
// Leaf functions only (cockpit/build.mjs concatenates this file into the page's one script). Every
// name here starts with `fleet` or `fl`, because the bundle is one global scope and `jobs.mjs`
// already declares `cores` and `gb`.

const flNum = x => typeof x === "number" && Number.isFinite(x);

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
