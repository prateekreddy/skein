// Settings → Other machines (SKEIN-2087): what "Let my other machines reach this skein" says, the
// line another machine pastes, and which way each pair of machines can reach the other. Pure, like
// every module here: `src/web/next/machines.js` asks the routes and draws. What a paired machine's
// own line says, and a forget, are in fleetset.mjs.

const LETIN_NAME = "Let my other machines reach this skein";

const str = v => (typeof v === "string" ? v : "");
const list = v => (Array.isArray(v) ? v : []);

// The switch's answer, `GET` or `POST /api/machine/let-in` (`machine::letin::State`), with nothing
// assumed on when it did not answer.
export function letInOf(answer) {
  const a = answer && typeof answer === "object" ? answer : {};
  return {
    known: typeof a.on === "boolean",
    on: a.on === true,
    open: a.on === true && a.open === true,
    problem: str(a.problem),
    command: str(a.command),
    undo: str(a.undo),
    addresses: list(a.addresses).filter(r => r && str(r.address)).map(r => ({ address: r.address, label: str(r.label) })),
    address: str(a.address),
    stops: list(a.stops).filter(s => typeof s === "string" && s),
  };
}

// The sentence under the switch: `{ said, tone }`.
export function letInSaid(letin) {
  const l = letin || {};
  if (!l.known) return { said: "skein could not read whether this is on.", tone: "bad" };
  if (!l.on) return { said: "Off: the port is closed, and no other machine reaches this skein. It can still reach machines that let it in.", tone: "" };
  if (l.problem) return { said: l.problem, tone: "bad" };
  if (l.command) return { said: "On in here. This computer has to pass the port in too, and skein cannot do that from inside. Run this once in a terminal on this computer:", tone: "" };
  return { said: "On: the port is open. Only a machine you pair with a line from here is answered.", tone: "ok" };
}

// What is said beside the command for the computer around the fleet: `after` under the command, and
// `undo` once the switch is off, or null where there is none. skein cannot see from inside whether
// either was run.
export function letInUndo(letin) {
  const l = letin || {};
  if (!l.undo) return null;
  return {
    after: "skein cannot see from in here whether it worked. The other machine says so when you paste the line there.",
    said: "Nothing of skein's answers on the port now. If you ran the command that passed it in, this takes that back:",
    command: l.undo,
  };
}

// The line made by `POST /api/machine/pair/offer`: `{ line, address, said }`, or null when there is
// none or its time is over at `now` (seconds).
export function letInLine(offered, now, fmtTime) {
  const o = offered || {};
  if (!str(o.line) || (Number.isFinite(o.expires_at) && now >= o.expires_at)) return null;
  const until = Number.isFinite(o.expires_at) && fmtTime ? `, until ${fmtTime(o.expires_at)}` : "";
  return {
    line: o.line,
    address: str(o.address),
    said: `Works once${until}. On the other machine, open Settings, Other machines, and paste it there. Anyone who has it before then can pair, so send it only to yourself.`,
  };
}

// What a join sends: the pasted line, and the SSH destination when the person gave one.
export function letInJoin(line, ssh) {
  const body = { line: str(line).trim() };
  const by = str(ssh).trim();
  if (by) body.address = by;
  return body;
}

// The machine that paired since `before` was read, from two readings of the peers, or null.
export function newPeer(before, after) {
  const had = new Set(list(before).map(p => p && p.fleet_id));
  return list(after).find(p => p && p.fleet_id && !had.has(p.fleet_id)) || null;
}

// Which way a pair of machines can reach each other, and what to do for the way that does not work:
// `{ line, fix }`. `heard.answered_ago` is how long ago it answered this machine, which is this
// machine reaching it; `heard.asked_ago` how long ago it asked this one, which is it reaching here.
// Its status says whether its own switch is on (`lets_in`), where it is reached (`reached_at`) and
// whether it takes jobs; `takesHere` is whether this machine does. A way that works carries jobs only
// to a machine that takes them, so jobs are said only then.
export function peerWays(peer, letin, freshFor = 30, takesHere = true) {
  const p = peer || {};
  const l = letin || {};
  const h = p.heard || {};
  const s = h.status || {};
  const name = str(p.name) || "the other machine";
  const lately = v => Number.isFinite(v) && v <= freshFor;
  const out = lately(h.answered_ago);
  const back = lately(h.asked_ago);
  const ssh = str(p.address).startsWith("ssh://");
  const network = "Put both on one network, such as Tailscale";
  // What keeps it from reaching this one.
  const inFix = !l.on
    ? `For the other way, turn on "${LETIN_NAME}" above.`
    : !l.open
      ? "For the other way, this machine's port has to open first: see above."
      : l.addresses && l.addresses.length
        ? `For the other way, ${name} has to reach one of this machine's addresses (${l.addresses.map(r => r.address).join(", ")}). ${network}.`
        : `For the other way, ${name} has to reach this computer's port. ${l.command ? "Check that the command above was run, and that both are on one network" : network}.`;
  // What keeps this one from reaching it.
  const outFix = s.lets_in === false
    ? `For the other way, turn on "${LETIN_NAME}" on ${name}.`
    : ssh
      ? `For the other way, open the SSH tunnel to ${name}.`
      : list(s.reached_at).length
        ? `For the other way, this machine has to reach one of ${name}'s addresses (${s.reached_at.join(", ")}). ${network}, or forget it and pair again through SSH.`
        : `For the other way, this machine has to reach ${name}. ${network}, or forget it and pair again through SSH.`;
  const there = s.takes_jobs !== false;
  const takes = [
    out && !there ? `For jobs to run on ${name}, turn on "Takes jobs from other machines" there.` : "",
    back && !takesHere ? `For jobs from ${name} to run here, turn on "Takes jobs from other machines" below.` : "",
  ];
  const fix = way => [...takes, way].filter(Boolean).join(" ");
  if (out && back) return { line: there && takesHere ? "Each reaches the other: jobs can go both ways." : "Each reaches the other.", fix: fix("") };
  if (out) return { line: `One way works: this machine reaches ${name}${there ? ", so jobs can go there" : ""}.`, fix: fix(inFix) };
  if (back) return { line: `One way works: ${name} reaches this machine${takesHere ? ", so its jobs can come here" : ""}.`, fix: fix(outFix) };
  if (!Number.isFinite(h.at)) return { line: "", fix: "" };
  return { line: "Neither reaches the other now, so no jobs go between them.", fix: `Check that ${name} is awake, that "${LETIN_NAME}" is on on at least one of the two, and that both are on one network.` };
}
