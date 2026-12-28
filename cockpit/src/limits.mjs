// The rail's two Claude gauges, the 5-hour and the weekly limit (SKEIN-1631), as data: what each
// says, worked out here so node can test it, and drawn by `src/web/next/rail.js`.
//
// **The reading is the event stream's `gauges` `limits`, or `/api/fleet/claude-limits`**: each
// window's figure for the window now running, the highest any box's status-line file holds
// (`src/fleet/claude_limits.rs`, SKEIN-1984), in Claude Code's own names — `five_hour` and
// `seven_day`, each a `used_percentage` and a `resets_at` in epoch seconds — and with the
// `from_box` and `read_at` of that window's own reading, since the two can come from different
// boxes. A window is null when no box holds a figure for it that has not reset; the whole reading
// is null (204 from the route) when neither window has one.
//
// The drawn rail is ~/shared/skein-notes/product-review/ux/sketch-source/lib.mjs: "42% · 17:20"
// for the 5-hour window, which resets today, and "61% · Fri" for the week, which resets on a day.
//
// **A figure nobody read is "not read", never zero**, and a window that has reset since the
// reading (the server drops it at its next read, but the page's clock can pass the reset first)
// says "reset" rather than the old percentage: the old figure is the one thing it is certainly not
// any more.
//
// Leaf functions only (cockpit/build.mjs concatenates this file into the page's one script), and
// every name starts with `lim`, because the bundle is one global scope.

const LIM_DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LIM_WINDOWS = {
  five_hour: { name: "5-hour", key: "5 h" },
  seven_day: { name: "weekly", key: "Week" },
};

const limTwo = n => String(n).padStart(2, "0");

// When a window resets, as the rail says it: the time when it is within a day, the weekday after.
// In the reader's own time zone, which is the clock they will compare it with.
export function limWhen(resetsAt, nowSecs) {
  return resetsAt - nowSecs < 86400 ? limClock(resetsAt) : LIM_DAYS[new Date(resetsAt * 1000).getDay()];
}

// The time of day a window resets at.
export function limClock(resetsAt) {
  const d = new Date(resetsAt * 1000);
  return `${limTwo(d.getHours())}:${limTwo(d.getMinutes())}`;
}

// The moment a window resets, in full: its time, and its day when that is a day away or more.
export function limAt(resetsAt, nowSecs) {
  return `${limClock(resetsAt)}${resetsAt - nowSecs >= 86400 ? ` on ${limWhen(resetsAt, nowSecs)}` : ""}`;
}

// How long ago, as a person says it.
export function limAgo(secs) {
  const s = Math.max(0, Math.round(secs));
  if (s < 90) return "just now";
  if (s < 5400) return `${Math.round(s / 60)} min ago`;
  if (s < 129600) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} days ago`;
}

// How old a reading may be before its age is said beside the figure. A box's status line redraws
// while its agent runs, so one older than this is of a time when none ran, not of now.
const LIM_FRESH_SECS = 15 * 60;

// One gauge: `which` is "five_hour" or "seven_day", `r` the route's answer or null.
// `age` is how long ago the figure was read, once that is long enough to mislead, else "".
export function limGauge(r, which, nowSecs) {
  const w = LIM_WINDOWS[which];
  const win = r ? r[which] : null;
  if (!win || typeof win.used_percentage !== "number" || typeof win.resets_at !== "number") {
    return {
      key: w.key, pct: 0, value: "not read", age: "", none: true,
      hint: `No box has shown Claude's ${w.name} limit for the window now running. It is read from a box's status line while its agent runs.`,
    };
  }
  const from = `read from ${win.from_box}'s status line ${limAgo(nowSecs - win.read_at)}`;
  if (win.resets_at <= nowSecs) {
    return {
      key: w.key, pct: 0, value: "reset", age: "", none: true,
      hint: `The ${w.name} limit reset at ${limClock(win.resets_at)}, after the last reading (${from}).`,
    };
  }
  const used = Math.round(win.used_percentage);
  return {
    key: w.key,
    pct: Math.max(0, Math.min(100, win.used_percentage)),
    value: `${used}% · ${limWhen(win.resets_at, nowSecs)}`,
    age: nowSecs - win.read_at > LIM_FRESH_SECS ? limAgo(nowSecs - win.read_at) : "",
    hint: `${used}% of the ${w.name} limit used; it resets at ${limAt(win.resets_at, nowSecs)} (${from}).`,
    none: false,
  };
}

// When a used-up Claude limit resets, as `limAt` says it: the later one when both are used up, and
// "" when neither is. `r` is the gauges' reading.
export function limUsedUpTill(r, nowSecs) {
  const spent = Object.keys(LIM_WINDOWS).filter(w => limGauge(r, w, nowSecs).pct >= 100).map(w => r[w].resets_at);
  return spent.length ? limAt(Math.max(...spent), nowSecs) : "";
}

// What waits for a box while a used-up limit holds it, and until when (SKEIN-2191), or "" when
// nothing does: "2 messages wait until 14:20: yours, and one from api-auth." `held` is the row's
// `held_mail` (`signals::HeldMail`), which the box's own plugin counted; a box that does not say has
// none. The owner's own can be taken before the reset (`tried`), since the limit may be gone by then,
// so that is said too. The page escapes it.
export function limHeldSays(held, nowSecs) {
  if (!held) return "";
  const secs = t => (t ? Date.parse(t) / 1000 : NaN);
  const until = secs(held.until), tried = secs(held.tried);
  if (until <= nowSecs) return "";
  const from = (n, who) => (n ? [`${n === 1 ? "one" : n} from ${who}`] : []);
  const boxes = held.boxes || [];
  const count = held.yours + held.skein + held.others + boxes.reduce((sum, b) => sum + b.n, 0);
  if (!count) return "";
  const whose = [
    ...(held.yours ? [held.yours === 1 || held.yours === count ? "yours" : `${held.yours} of yours`] : []),
    ...boxes.flatMap(b => from(b.n, b.name)),
    ...from(held.others, held.others === 1 ? "another box" : "other boxes"),
    ...from(held.skein, "skein"),
  ];
  const list = whose.length > 1 ? `${whose.slice(0, -1).join(", ")}, and ${whose[whose.length - 1]}` : whose[0];
  const when = until ? limAt(until, nowSecs) : "your Claude limit resets";
  const early = tried > nowSecs && limAt(tried, nowSecs) !== when
    ? ` The box tries yours at ${limAt(tried, nowSecs)}, in case the limit is gone by then.` : "";
  return `${count === 1 ? "1 message waits" : `${count} messages wait`} until ${when}: ${list}.${early}`;
}
