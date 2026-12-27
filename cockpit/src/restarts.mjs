// "Restart them all" (SKEIN-1428): what the page says before it is pressed, from
// `GET /api/restarts/old`, and while the run goes, from `GET /api/restarts`
// (`state::notice::Shown`). Every sentence about it is here; src/web/next/restarts.js draws them.

export const RST_WORDS = {
  all: "Restart them all",
  reading: "Reading what each box has running…",
  keep: "Not now",
  now: "Restart now",
  cancel: "Cancel",
  failed: why => `Not done: ${why}`,
  none: "None of them is on the old build any more.",
  deaf: "It runs a plugin from before restarts were announced, so it may not hear the notice.",
};

const rstBoxes = n => `${n} ${n === 1 ? "box" : "boxes"}`;

// What is asked before anything restarts, from the boxes on the old build:
//   -> { text, go, names, rows: [{ name, says, warn }] }, or null when there are none.
// `go` is the confirming button's label; the rows with work running come first.
export function restartsAsk(boxes) {
  const all = (Array.isArray(boxes) ? boxes : []).filter(b => b && typeof b.name === "string");
  if (!all.length) return null;
  const working = b => !!(b.work || []).length;
  const busy = all.filter(working).length, idle = all.length - busy;
  const parts = [];
  if (idle) parts.push(`${idle} ${idle === 1 ? "is idle and restarts" : "are idle and restart"} at once`);
  if (busy) parts.push(`${busy} ${busy === 1 ? "has work running and gets" : "have work running and get"} 2 minutes' notice, or less once idle`);
  const rows = [...all].sort((a, b) => working(b) - working(a) || a.name.localeCompare(b.name)).map(b => ({
    name: b.name,
    says: working(b) ? b.work.join(", ") : "idle",
    // An idle box has nothing to save, so it need not hear.
    warn: working(b) && !b.hears ? RST_WORDS.deaf : "",
  }));
  return {
    text: `This restarts ${rstBoxes(all.length)}: ${parts.join(", and ")}. Files and conversations are kept. A few restart at a time.`,
    go: `Restart ${rstBoxes(all.length)}`,
    names: all.map(b => b.name),
    rows,
  };
}

// Seconds as "1:40".
export function restartsClock(secs) {
  const s = Math.max(0, Math.floor(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

// The run in words, `ago` seconds after the server gave it, or null when there is none:
//   -> { standing, text, bad, waits } — `bad` when a box did not come back, `waits` while a press of
// "Restart now" or "Cancel" would change something.
export function restartsSaid(run, ago) {
  if (!run || !Array.isArray(run.boxes)) return null;
  const by = state => run.boxes.filter(b => b.state === state);
  const names = list => list.map(b => b.name).join(", ");
  const done = by("restarted"), going = by("restarting"), failed = by("failed"), stopped = by("stopped"), waiting = by("waiting");
  const timed = waiting.filter(b => typeof b.left === "number").sort((a, b) => a.left - b.left);
  const next = waiting.filter(b => typeof b.left !== "number");
  const out = [];
  if (run.standing) out.push(`Restarting ${rstBoxes(run.boxes.length)}.`);
  if (run.cancelled) {
    const n = done.length;
    out.push(n ? `Cancelled. ${rstBoxes(n)} had already restarted.` : "Cancelled. No box had restarted.");
  } else if (!run.standing) {
    // Beside a failure the count is left out when it is none: a box can be up with only its agent
    // not reopened, and its own line says which.
    if (done.length) out.push(`Restarted ${rstBoxes(done.length)}.`);
    else if (!failed.length) out.push("No box was restarted.");
  } else if (done.length) {
    const idle = done.every(b => !b.worked);
    out.push(done.length === 1 ? (idle ? "1 was idle and is done." : "1 is done.") : `${done.length} ${idle ? "were idle and are done" : "are done"}.`);
  }
  if (going.length) out.push(`${names(going)} ${going.length === 1 ? "is" : "are"} restarting now.`);
  if (next.length) out.push(`${names(next)} ${next.length === 1 ? "is" : "are"} next.`);
  if (timed.length) {
    // The boxes told together count down together, so their time is said once.
    const alike = new Map();
    for (const b of timed) {
      const left = b.left - (ago || 0);
      const more = b.more ? ` (asked for ${b.more.minutes} more ${b.more.minutes === 1 ? "minute" : "minutes"}: "${b.more.why}")` : "";
      const when = `${left > 0 ? `in ${restartsClock(left)}` : "next"}${more}`;
      alike.set(when, [...(alike.get(when) || []), b.name]);
    }
    const each = [...alike].map(([when, of]) => `${of.length > 1 ? `${of.slice(0, -1).join(", ")} and ${of.at(-1)}` : of[0]} ${when}`);
    out.push(`${timed.length} ${timed.length === 1 ? "has" : "have"} work running: ${each.join(", ")}.`);
  }
  for (const b of failed) out.push(`${b.name} did not restart fully: ${String(b.why || "no reason given").replace(/\.$/, "")}.`);
  if (stopped.length) out.push(`${names(stopped)} ${stopped.length === 1 ? "was" : "were"} stopped meanwhile.`);
  return { standing: !!run.standing, text: out.join(" "), bad: failed.length > 0, waits: !!run.standing && waiting.length > 0 };
}
