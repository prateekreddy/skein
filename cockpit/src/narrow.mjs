// A narrow window, about 820px (screen 16, SKEIN-1985): the rail folds to a 52px strip and the
// tab strip keeps to one row. Between 721px and 900px wide only; under that the full rail is a
// screen of its own (phone.css), and over it the rail is the full one.
//
// Leaf functions, like every module here: what a strip shows and which tabs fit, from numbers the
// page measures and readings it already has. The CPU and memory gauges are `fleetCpuGauge`'s and
// `fleetMemGauge`'s (fleet.mjs) and the dot is `railDot`'s (rail.mjs), all the caller's to pass, so
// the strip and the full rail cannot disagree about any of them.

// From what percentage a gauge is high: drawn hot, and shown without being asked for (rail.js).
export const GAUGE_HIGH = 80;

// The strip, top to bottom: the Inbox's count, Fleet, Memory (which rail.js draws), one dot per open
// box in the tabs' order, the machine's three gauges as whole percentages, and Settings. `state` is
// `{ count, finished, tabs, boxes, res, cpu, mem, tabDotOf }`: `count` is what needs you, `finished` the
// boxes finished and waiting for their next word, `tabs` the open boxes' names, `res` `/api/fleet/resources`, `cpu` `fleetCpuGauge(res)` and `mem`
// `fleetMemGauge(res)`, and `tabDotOf` rail.mjs's `tabDot` of a box, or of none. A gauge with no reading says "–" rather than 0%, which would be a reading.
export function railStrip(state) {
  const s = state || {};
  const boxes = Array.isArray(s.boxes) ? s.boxes : [];
  const dots = (Array.isArray(s.tabs) ? s.tabs : []).map(name => {
    const b = boxes.find(x => x && x.name === name);
    return { name, dot: s.tabDotOf(b) };
  });
  const r = s.res || {};
  const pct = (used, total) => (total > 0 ? Math.max(0, Math.min(100, (used * 100) / total)) : null);
  const gb = mib => ((Number(mib) || 0) / 1024).toFixed(1).replace(/\.0$/, "");
  const cpu = s.cpu && !s.cpu.none ? s.cpu.pct : null;
  const mem = s.mem && !s.mem.none ? s.mem.pct : null;
  const disk = pct(r.disk_used, r.disk_total);
  const gauge = (key, p, detail) => ({
    key,
    text: p === null ? "–" : `${Math.round(p)}%`,
    hot: p !== null && p >= GAUGE_HIGH,
    hint: `${key}: ${p === null ? "no reading" : detail}`,
  });
  return {
    count: Math.max(0, Number(s.count) || 0),
    finished: Math.max(0, Number(s.finished) || 0),
    dots,
    gauges: [
      gauge("CPU", cpu, s.cpu ? s.cpu.value : ""),
      gauge("Mem", mem, s.mem ? s.mem.value : ""),
      gauge("Disk", disk, `${gb(r.disk_used)}/${gb(r.disk_total)} GB`),
    ],
  };
}

// Which tabs a one-row strip shows: `widths` are the tabs' widths in order, `room` the width they
// may take, `more` the width of the "+N" that stands for the rest, and `on` the open tab's index or
// -1. Tabs are kept in order from the first while they fit; the open one is always shown, in place
// of the last that would otherwise fit. Returns `{ shown, more }`: the indexes shown, in order, and
// how many are not.
export function tabsThatFit(widths, room, more, on = -1) {
  const w = (Array.isArray(widths) ? widths : []).map(x => Math.max(0, Number(x) || 0));
  const sum = xs => xs.reduce((a, i) => a + w[i], 0);
  const all = w.map((_, i) => i);
  if (sum(all) <= room) return { shown: all, more: 0 };
  const limit = room - more;
  let shown = [];
  for (const i of all) {
    if (sum([...shown, i]) > limit) break;
    shown.push(i);
  }
  if (on >= 0 && on < w.length && !shown.includes(on)) {
    while (shown.length && sum([...shown, on]) > limit) shown.pop();
    shown = [...shown, on].sort((a, b) => a - b);
  }
  return { shown, more: w.length - shown.length };
}
