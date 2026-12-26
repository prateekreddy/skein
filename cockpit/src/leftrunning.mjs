// What still runs and belongs to no box (SKEIN-2126): containers no box owns, and a deleted box's
// processes. `/api/health` carries it as `unowned` (src/fleet/unowned.rs), each thing with what is
// so and the commands a person can run about it. Skein runs none of them. Pure: the page part
// (src/web/next/leftrunning.js) draws what this says on the Fleet page.

// What to draw: `{ note, said: [{ text, offers: [{ lead, command, warn }] }] }`, or `null` when
// nothing was found or no look has been made yet. A Docker that did not answer is one of the things
// said. `every` is the seconds between two looks, or 0 when not known.
export function leftRunning(unowned, every) {
  if (!Array.isArray(unowned) || !unowned.length) return null;
  const said = unowned.map(s => ({
    text: String((s && s.text) || ""),
    offers: ((s && s.offers) || []).map(o => ({
      lead: String(o.lead || ""),
      command: String(o.command || ""),
      warn: o.destructive ? "destroys something — copy it and run it yourself" : "",
    })),
  }));
  const mins = Math.round((Number(every) || 0) / 60);
  const note = [
    said.some(s => s.offers.length)
      && "Skein stops and deletes none of this. Run a command below on the host, unless it says to run it elsewhere.",
    mins > 0 && `What has ended goes from here by itself. Skein looks for more every ${mins === 1 ? "minute" : `${mins} minutes`}.`,
  ].filter(Boolean).join(" ");
  return { note, said };
}

// Whether the loop that looks has ended a pass since the one `seen` names: `{ ended, every }` when
// there is something new to read, or `null`. `list` is the stream's `reconcilers`.
export function leftRunningPass(list, seen) {
  const loop = (Array.isArray(list) ? list : []).find(r => r && r.name === "unowned");
  if (!loop || !loop.last_ended || loop.last_ended === seen) return null;
  return { ended: loop.last_ended, every: loop.every_secs };
}
